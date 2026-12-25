//! One GPU process as a run (D-76): what it was, what it used, and while it
//! runs what following it needs.

use std::sync::Arc;

use dgxtop_collectors::probe::derive_probed;
use dgxtop_compression::BarSeries;
use dgxtop_core::action::Signal;
use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::BootId;
use dgxtop_core::num::{ToF64Lossy, sum_present};
use dgxtop_core::process_history::{
    EndCause, GpuFigure, RunBucket, RunDetails, RunEnd, RunInfo, RunMetric, StoredRun,
};
use dgxtop_core::process_model::RunRow;
use dgxtop_core::process_probe::{
    ProbeLiveness, ProbeReading, ProbeState, ProbeTarget, ProbedValues,
};
use dgxtop_core::process_table::ProcessRow;

use super::ending::{EndEvidence, SIGNAL_WINDOW_NS, end_cause};
use super::table::TableContext;
use crate::clock::Now;

/// A run the tables stop listing ends after this long even when no probe
/// answers.
const MISSING_GRACE_NS: u64 = 10 * NANOS_PER_SECOND;

#[derive(Debug)]
pub(super) struct Run {
    /// Shared with the models that list it.
    row: Arc<RunRow>,
    bars: BarSeries<RunBucket>,
    /// While it runs.
    live: Option<Live>,
    /// The book's revision that last changed what is listed or kept of it;
    /// 0 while that is what the file held.
    pub(super) revision: u64,
}

/// What following a run needs.
#[derive(Debug, Default)]
struct Live {
    /// What the last probe reading gave, and what the next one's rates
    /// count from.
    probe: ProbeState,
    text_read: bool,
    /// Since when the tables no longer list it (boot clock).
    missing_since: Option<u64>,
    /// Read from the file and not listed since: if it is gone, it ended
    /// while dgxtop was off.
    restored: bool,
    /// The signal dgxtop sent it last, and when (boot clock).
    signal: Option<(Signal, u64)>,
}

impl Run {
    /// The run of a process first listed at `at` (UTC).
    pub(super) fn started(
        row: &ProcessRow,
        context: &TableContext,
        shift_ns: i64,
        (now, at): (Now, i64),
    ) -> Self {
        let info = RunInfo {
            key: row.key.clone(),
            name: row.name.clone(),
            command: String::new(),
            cwd: String::new(),
            uid: None,
            gpus: Vec::new(),
            details: RunDetails::default(),
            started_utc_ns: started_boot_ns(row.key.start_time_ticks, context.clk_tck)
                .map_or(at, |started| now.utc_of(started.min(now.boot_ns))),
            last_seen_utc_ns: at,
            end: None,
        };
        Self {
            row: Arc::new(RunRow {
                info,
                whole: RunBucket::new(0),
            }),
            bars: BarSeries::new(shift_ns),
            live: Some(Live::default()),
            revision: 0,
        }
    }

    /// A run the file kept. One that had not ended resumes until a table or
    /// the probe shows whether it still runs, or ended with its boot. What
    /// lies ahead of the clock is left out: it would keep new samples from
    /// their time.
    pub(super) fn restored(stored: StoredRun, boot_id: &BootId, shift_ns: i64, now: Now) -> Self {
        let StoredRun { mut info, buckets } = stored;
        let resumes = info.is_live() && info.key.boot_id == *boot_id;
        let ended_with_its_boot = info.is_live() && !resumes;
        if ended_with_its_boot {
            info.end = Some(RunEnd {
                utc_ns: info.last_seen_utc_ns,
                cause: EndCause::HostRestarted,
            });
        }
        let past = buckets
            .into_iter()
            .filter(|(_, bucket)| bucket.start_utc_ns <= now.utc_ns);
        let bars = BarSeries::restored(shift_ns, past);
        Self {
            row: Arc::new(RunRow {
                info,
                whole: bars.whole(),
            }),
            bars,
            live: resumes.then(|| Live {
                missing_since: Some(now.boot_ns),
                restored: true,
                ..Live::default()
            }),
            revision: u64::from(ended_with_its_boot),
        }
    }

    pub(super) const fn row(&self) -> &Arc<RunRow> {
        &self.row
    }

    pub(super) fn info(&self) -> &RunInfo {
        &self.row.info
    }

    pub(super) const fn bars(&self) -> &BarSeries<RunBucket> {
        &self.bars
    }

    pub(super) const fn bars_mut(&mut self) -> &mut BarSeries<RunBucket> {
        &mut self.bars
    }

    pub(super) const fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Takes what a table read at `at` (UTC) says of it. A run listed again
    /// after its end never ended.
    pub(super) fn sample(&mut self, row: &ProcessRow, context: &TableContext, at: i64) {
        let live = self.live.get_or_insert_default();
        live.missing_since = None;
        live.restored = false;
        let run = Arc::make_mut(&mut self.row);
        run.info.end = None;
        run.info.last_seen_utc_ns = at;
        describe(&mut run.info, row, context);
        let sample = sample_of(row, &run.info.gpus, context, &live.probe.values);
        if !sample.is_empty() {
            run.whole.merge(&sample);
            self.bars.add(at, |bucket| bucket.merge(&sample));
        }
    }

    /// The tables no longer list it: it ends when that lasts. Whether it
    /// did.
    pub(super) fn miss(&mut self, now: Now) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        let since = *live.missing_since.get_or_insert(now.boot_ns);
        let is_over = now.boot_ns.saturating_sub(since) >= MISSING_GRACE_NS;
        if is_over {
            self.end(EndEvidence::default(), now);
        }
        is_over
    }

    /// What to probe of it while it runs.
    pub(super) fn probe_target(&self) -> Option<ProbeTarget> {
        self.live.as_ref().map(|live| ProbeTarget {
            key: self.row.info.key.clone(),
            with_text: !live.text_read,
        })
    }

    /// Takes a probe reading made at `read_ns` (boot clock): the values of
    /// the next samples, its texts once, and its end (the probe read the
    /// process itself: gone is gone, also on a busy host whose tables are
    /// cut short). Whether what is listed or kept of it changed.
    pub(super) fn take_reading(
        &mut self,
        reading: &ProbeReading,
        read_ns: u64,
        oom_rose: bool,
        now: Now,
    ) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        let status = match reading.liveness {
            ProbeLiveness::Running => {
                live.probe = derive_probed(&live.probe, reading, read_ns);
                let reads_text = !std::mem::replace(&mut live.text_read, true);
                if reads_text {
                    take_text(&mut Arc::make_mut(&mut self.row).info, reading);
                }
                return reads_text;
            }
            ProbeLiveness::Zombie(status) => status,
            ProbeLiveness::Gone => None,
        };
        let evidence = EndEvidence {
            status,
            oom_rose,
            ..EndEvidence::default()
        };
        self.end(evidence, now);
        true
    }

    /// dgxtop sent it `signal`: if it ends within a minute, that is why.
    pub(super) const fn note_signal(&mut self, signal: Signal, now: Now) {
        if let Some(live) = &mut self.live {
            live.signal = Some((signal, now.boot_ns));
        }
    }

    /// Lets go what lies after `utc_ns`: the clock was set back to it.
    pub(super) fn forget_after(&mut self, utc_ns: i64) {
        self.bars.forget_after(utc_ns);
    }

    /// It ended, as `evidence` and what is known of it say.
    fn end(&mut self, evidence: EndEvidence, now: Now) {
        let Some(live) = self.live.take() else {
            return;
        };
        let signal = live
            .signal
            .filter(|(_, sent)| now.boot_ns.saturating_sub(*sent) <= SIGNAL_WINDOW_NS);
        let info = &mut Arc::make_mut(&mut self.row).info;
        info.end = Some(RunEnd {
            utc_ns: if live.restored {
                info.last_seen_utc_ns
            } else {
                now.utc_ns
            },
            cause: end_cause(EndEvidence {
                signal: signal.map(|(signal, _)| signal),
                while_away: live.restored,
                ..evidence
            }),
        });
    }
}

/// When a process started, on the boot clock; `None` where the host does
/// not say how long a tick is.
fn started_boot_ns(ticks: u64, clk_tck: Option<u64>) -> Option<u64> {
    let ns = u128::from(ticks) * u128::from(NANOS_PER_SECOND);
    let ns = ns.checked_div(u128::from(clk_tck?))?;
    Some(u64::try_from(ns).unwrap_or(u64::MAX))
}

/// Takes what `row` says of the run itself: its name, its command line until
/// the probe reads the whole of it, its user, and the GPUs in the order it
/// first used them, so each keeps its place (D-120).
fn describe(info: &mut RunInfo, row: &ProcessRow, context: &TableContext) {
    if !row.name.is_empty() && row.name != "?" && info.name != row.name {
        info.name.clone_from(&row.name);
    }
    if info.command.is_empty() {
        info.command.clone_from(&row.command);
    }
    info.uid = info.uid.or(row.uid);
    let used = row.gpus.iter().map(|link| &link.gpu);
    for gpu in used.filter_map(|gpu| context.gpus.get(gpu)) {
        if !info.gpus.contains(&gpu.label) {
            info.gpus.push(gpu.label.clone());
        }
    }
}

/// Takes the texts the probe read, once.
fn take_text(info: &mut RunInfo, reading: &ProbeReading) {
    if let Some(command) = &reading.command {
        info.command.clone_from(command);
    }
    if let Some(cwd) = &reading.cwd {
        info.cwd.clone_from(cwd);
    }
    if let Some(details) = &reading.details {
        info.details.clone_from(details);
    }
}

/// What `row` says the run uses now, with what the probe read of it last;
/// `gpus` are the run's, which give each GPU's figures their place.
fn sample_of(
    row: &ProcessRow,
    gpus: &[String],
    context: &TableContext,
    probed: &ProbedValues,
) -> RunBucket {
    let mut sample = RunBucket::new(0);
    let bytes = |bytes: Option<u64>| bytes.map(ToF64Lossy::to_f64_lossy);
    sample.add(RunMetric::Cpu, row.cpu_percent);
    sample.add(RunMetric::Memory, bytes(row.rss_bytes));
    let utilization = row.gpus.iter().map(|link| link.utilization_percent);
    sample.add(RunMetric::GpuUtilization, sum_present(utilization));
    let memory = row.gpus.iter().map(|link| bytes(link.memory_bytes));
    sample.add(RunMetric::GpuMemory, sum_present(memory));
    sample.add(RunMetric::DiskRead, probed.disk[0]);
    sample.add(RunMetric::DiskWrite, probed.disk[1]);
    sample.add(RunMetric::HostNetworkReceive, context.host_network[0]);
    sample.add(RunMetric::HostNetworkTransmit, context.host_network[1]);
    sample.add(RunMetric::Threads, probed.threads);
    if let Some(descendants) = row.descendants {
        let processes = descendants.processes.to_f64_lossy();
        sample.add(RunMetric::Children, Some(processes));
        sample.add(RunMetric::ChildrenCpu, descendants.cpu_percent);
        sample.add(RunMetric::ChildrenMemory, bytes(descendants.rss_bytes));
    }
    sample.add(RunMetric::Swap, probed.swap);
    sample.add(RunMetric::OpenFiles, probed.open_files);
    for link in &row.gpus {
        let Some(gpu) = context.gpus.get(&link.gpu) else {
            continue;
        };
        let Some(slot) = gpus.iter().position(|label| *label == gpu.label) else {
            continue;
        };
        for (figure, value) in [
            (GpuFigure::Utilization, link.utilization_percent),
            (GpuFigure::Memory, bytes(link.memory_bytes)),
            (GpuFigure::Device, gpu.utilization),
        ] {
            if let Some(metric) = RunMetric::of_gpu(slot, figure) {
                sample.add(metric, value);
            }
        }
    }
    sample
}
