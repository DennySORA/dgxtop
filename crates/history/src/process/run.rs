//! One GPU process as a run (D-76): what it was, what it used, and while it
//! runs what following it needs.

use std::sync::Arc;

use dgxtop_collectors::probe::derive_probed;
use dgxtop_compression::{Grain, Track};
use dgxtop_core::action::Signal;
use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::BootId;
use dgxtop_core::num::{ToF64Lossy, sum_present};
use dgxtop_core::process_history::{
    EndCause, GpuFigure, RUN_METRICS, RunDetails, RunEnd, RunFigures, RunInfo, RunMetric,
};
use dgxtop_core::process_model::RunRow;
use dgxtop_core::process_probe::{
    ProbeLiveness, ProbeReading, ProbeState, ProbeTarget, ProbedValues,
};
use dgxtop_core::process_table::ProcessRow;
use dgxtop_core::recorded::StoredRun;

use super::ending::{CAUSE_WINDOW_NS, EndEvidence, GpuFaults, end_cause};
use super::table::TableContext;
use crate::blocks::Blocks;
use crate::clock::Now;
use crate::pen::Pen;

/// A run the tables stop listing ends after this long even when no probe
/// answers.
const MISSING_GRACE_NS: u64 = 10 * NANOS_PER_SECOND;
/// What a table says stands for the time since the one before it, for so
/// many intervals at most.
const MAX_INTERVALS: i64 = 3;

/// What a table said a run uses.
type Figures = [Option<f64>; RUN_METRICS];

#[derive(Debug)]
pub(super) struct Run {
    /// What its records are known by.
    number: u32,
    /// Shared with the models that list it.
    row: Arc<RunRow>,
    /// While it runs.
    live: Option<Box<Live>>,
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
    /// What the last table said, and when it was read (UTC).
    last: Option<(i64, Figures)>,
    pens: [Pen; RUN_METRICS],
}

impl Run {
    /// The run of a process first listed at `at` (UTC).
    pub(super) fn started(
        number: u32,
        row: &ProcessRow,
        context: &TableContext,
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
            number,
            row: Arc::new(RunRow {
                info,
                whole: RunFigures::default(),
            }),
            live: Some(Box::default()),
            revision: 0,
        }
    }

    /// A run the file kept. One that had not ended resumes until a table or
    /// the probe shows whether it still runs, or ended with its boot.
    pub(super) fn restored(stored: StoredRun, boot_id: &BootId, now: Now) -> Self {
        let StoredRun {
            number,
            mut info,
            whole,
        } = stored;
        let resumes = info.is_live() && info.key.boot_id == *boot_id;
        let ended_with_its_boot = info.is_live() && !resumes;
        if ended_with_its_boot {
            info.end = Some(RunEnd {
                utc_ns: info.last_seen_utc_ns,
                cause: EndCause::HostRestarted,
            });
        }
        let live = resumes.then(|| Live {
            missing_since: Some(now.boot_ns),
            restored: true,
            ..Live::default()
        });
        Self {
            number,
            row: Arc::new(RunRow { info, whole }),
            live: live.map(Box::new),
            revision: u64::from(ended_with_its_boot),
        }
    }

    /// As the file keeps it.
    pub(super) fn stored(&self) -> StoredRun {
        StoredRun {
            number: self.number,
            info: self.row.info.clone(),
            whole: self.row.whole,
        }
    }

    pub(super) const fn row(&self) -> &Arc<RunRow> {
        &self.row
    }

    pub(super) fn info(&self) -> &RunInfo {
        &self.row.info
    }

    /// The record of what it used of `metric`.
    pub(super) fn track(&self, metric: RunMetric) -> Track {
        track_of(self.number, metric)
    }

    pub(super) const fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Takes what a table read at `at` (UTC), `interval_ns` after the one
    /// before, says of it. A run listed again after its end never ended.
    pub(super) fn sample(
        &mut self,
        row: &ProcessRow,
        context: &TableContext,
        (at, interval_ns): (i64, i64),
        blocks: &mut Blocks,
    ) {
        let (number, live) = (self.number, self.live.get_or_insert_default());
        live.missing_since = None;
        live.restored = false;
        let run = Arc::make_mut(&mut self.row);
        run.info.end = None;
        run.info.last_seen_utc_ns = at;
        describe(&mut run.info, row, context);
        let figures = figures_of(row, &run.info.gpus, context, &live.probe.values);
        let before = live.last.replace((at, figures));
        // Listed the first time, it used that since it started.
        let since = before.map_or_else(
            || run.info.started_utc_ns.max(at - interval_ns),
            |(before, _)| before.max(at - MAX_INTERVALS * interval_ns),
        );
        let held_s = (at - since).max(1).to_f64_lossy() / NANOS_PER_SECOND.to_f64_lossy();
        for metric in RunMetric::ALL {
            let place = metric.index();
            let now = figures[place];
            if let Some(now) = now.filter(|now| now.is_finite()) {
                run.whole.of_mut(metric).hold(held_s, now, now);
            }
            // A mean is of the time since the table before. A level is what
            // it was then: it held until now.
            let held = before.filter(|_| metric.is_of_a_moment());
            if let Some(level) = held.map_or(now, |(_, figures)| figures[place]) {
                let (track, grain) = (track_of(number, metric), Grain::of(metric.unit()));
                live.pens[place].draw((since, at), level, |second, mean| {
                    blocks.write(track, grain, second, mean);
                });
            }
        }
    }

    /// The tables no longer list it: it ends when that lasts. Whether it
    /// did.
    pub(super) fn miss(&mut self, faults: &mut GpuFaults, now: Now) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        let since = *live.missing_since.get_or_insert(now.boot_ns);
        let is_over = now.boot_ns.saturating_sub(since) >= MISSING_GRACE_NS;
        if is_over {
            self.end(EndEvidence::default(), faults, now);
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
        (oom_rose, faults): (bool, &mut GpuFaults),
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
        self.end(evidence, faults, now);
        true
    }

    /// dgxtop sent it `signal`: if it ends within a minute, that is why.
    pub(super) const fn note_signal(&mut self, signal: Signal, now: Now) {
        if let Some(live) = &mut self.live {
            live.signal = Some((signal, now.boot_ns));
        }
    }

    /// It ended, as `evidence` and what is known of it and its GPUs say.
    fn end(&mut self, evidence: EndEvidence, faults: &mut GpuFaults, now: Now) {
        let Some(live) = self.live.take() else {
            return;
        };
        let signal = live
            .signal
            .filter(|(_, sent)| now.boot_ns.saturating_sub(*sent) <= CAUSE_WINDOW_NS);
        let info = &mut Arc::make_mut(&mut self.row).info;
        let cause = end_cause(EndEvidence {
            signal: signal.map(|(signal, _)| signal),
            while_away: live.restored,
            gpu_error: faults.recent(&info.gpus, now.boot_ns),
            ..evidence
        });
        if let EndCause::GpuError(code) = cause {
            faults.explained(code, &info.gpus);
        }
        info.end = Some(RunEnd {
            utc_ns: if live.restored {
                info.last_seen_utc_ns
            } else {
                now.utc_ns
            },
            cause,
        });
    }
}

fn track_of(number: u32, metric: RunMetric) -> Track {
    let part = u8::try_from(metric.index()).unwrap_or(u8::MAX);
    Track { number, part }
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
fn figures_of(
    row: &ProcessRow,
    gpus: &[String],
    context: &TableContext,
    probed: &ProbedValues,
) -> Figures {
    let bytes = |bytes: Option<u64>| bytes.map(ToF64Lossy::to_f64_lossy);
    let utilization = row.gpus.iter().map(|link| link.utilization_percent);
    let memory = row.gpus.iter().map(|link| bytes(link.memory_bytes));
    let descendants = row.descendants;
    let mut figures = [None; RUN_METRICS];
    for (metric, value) in [
        (RunMetric::Cpu, row.cpu_percent),
        (RunMetric::Memory, bytes(row.rss_bytes)),
        (RunMetric::GpuUtilization, sum_present(utilization)),
        (RunMetric::GpuMemory, sum_present(memory)),
        (RunMetric::DiskRead, probed.disk[0]),
        (RunMetric::DiskWrite, probed.disk[1]),
        (RunMetric::HostNetworkReceive, context.host_network[0]),
        (RunMetric::HostNetworkTransmit, context.host_network[1]),
        (RunMetric::Threads, probed.threads),
        (
            RunMetric::Children,
            descendants.map(|children| children.processes.to_f64_lossy()),
        ),
        (
            RunMetric::ChildrenCpu,
            descendants.and_then(|children| children.cpu_percent),
        ),
        (
            RunMetric::ChildrenMemory,
            bytes(descendants.and_then(|children| children.rss_bytes)),
        ),
        (RunMetric::Swap, probed.swap),
        (RunMetric::OpenFiles, probed.open_files),
    ] {
        figures[metric.index()] = value;
    }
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
                figures[metric.index()] = value;
            }
        }
    }
    figures
}
