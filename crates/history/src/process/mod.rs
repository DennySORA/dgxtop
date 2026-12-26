//! The runs: each GPU process followed from its start to its end (D-76), and
//! what each holds of the GPUs' memory (D-64).

mod ending;
mod memory;
mod run;
mod table;
#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dgxtop_core::action::Signal;
use dgxtop_core::bars::{Bar, BarSize, SPARE_BARS, Window};
use dgxtop_core::clock::{NANOS_PER_SECOND, ms_to_ns};
use dgxtop_core::identity::{BootId, ProcessKey};
use dgxtop_core::process_history::{GpuFigure, MAX_LISTED_RUNS, MAX_LIVE_RUNS, RunInfo, RunMetric};
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail, RunRequest, RunRow};
use dgxtop_core::process_probe::{ProbeReport, ProbeTarget};
use dgxtop_core::process_table::ProcessTable;
use dgxtop_core::recorded::StoredRun;
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::view::HistoryPart;

use self::ending::GpuFaults;
use self::memory::MemoryRecord;
use self::run::Run;
use self::table::TableContext;
use crate::blocks::Blocks;
use crate::clock::Now;

pub(crate) use self::memory::preferred_color;

/// A run that lasted this long is worth a word when it ends.
const LONG_RUN_NS: u64 = 5 * 60 * NANOS_PER_SECOND;
const MAX_FINISHED: usize = 8;
/// Shorter runs are tries and tools. A loop that starts one each second
/// pushes out others like it, not the jobs.
const SHORT_RUN_NS: u64 = 60 * NANOS_PER_SECOND;
/// So many short ones are kept in any case.
const MAX_SHORT_RUNS: usize = MAX_LISTED_RUNS / 4;

#[derive(Debug)]
pub(crate) struct Runs {
    boot_id: BootId,
    started_utc_ns: i64,
    by_key: BTreeMap<ProcessKey, Run>,
    memory: MemoryRecord,
    /// When the processes of the table taken last were read (boot clock); 0
    /// before the first.
    read_ns: u64,
    /// The kernel's count of OOM kills at the last probe.
    oom_kills: Option<u64>,
    gpu_faults: GpuFaults,
    /// Those the file is to forget.
    gone: Vec<ProcessKey>,
    /// Moves with every change of what is listed or kept.
    revision: u64,
    /// As of the last change, once someone asked.
    model: Option<Arc<ProcessHistoryModel>>,
}

impl Runs {
    pub(crate) fn new(boot_id: BootId, now: Now) -> Self {
        Self {
            boot_id,
            started_utc_ns: now.utc_ns,
            by_key: BTreeMap::new(),
            memory: MemoryRecord::default(),
            read_ns: 0,
            oom_kills: None,
            gpu_faults: GpuFaults::default(),
            gone: Vec::new(),
            revision: 0,
            model: None,
        }
    }

    /// Follows on the ones the file held. The table taken last counts again,
    /// now for the runs too.
    pub(crate) fn restore(&mut self, stored: Vec<StoredRun>, now: Now) {
        let stored = stored.into_iter();
        let runs = stored.map(|stored| Run::restored(stored, &self.boot_id, now));
        self.by_key = runs.map(|run| (run.info().key.clone(), run)).collect();
        self.read_ns = 0;
        self.make_room();
        self.change();
    }

    fn change(&mut self) {
        self.revision += 1;
        self.model = None;
    }

    /// Something beside the runs that their model tells has changed.
    pub(crate) fn outdate_model(&mut self) {
        self.model = None;
    }

    /// Takes the process table of `snapshot`; whether its processes were
    /// read since the last one. The GPUs' lists they are joined with may
    /// arrive after them: what each process holds follows those at once,
    /// while a run takes one sample of each reading of the processes. The
    /// runs are followed once the file was read.
    pub(crate) fn record(
        &mut self,
        snapshot: &Snapshot,
        now: Now,
        blocks: Option<&mut Blocks>,
    ) -> bool {
        let table = &snapshot.processes;
        let is_new = table.read_ns != self.read_ns;
        if table.read_ns == 0 || !(is_new || self.memory.is_behind(table)) {
            return false;
        }
        self.read_ns = table.read_ns;
        self.gpu_faults.follow(snapshot, now.boot_ns);
        self.change();
        self.memory.record(table);
        if is_new && let Some(blocks) = blocks {
            self.follow(snapshot, now, blocks);
        }
        is_new
    }

    /// Adds a sample to each run the table lists, starts one for each GPU
    /// process not followed yet, and ends the ones it lost.
    fn follow(&mut self, snapshot: &Snapshot, now: Now, blocks: &mut Blocks) {
        let table: &ProcessTable = &snapshot.processes;
        let context = TableContext::of(snapshot, now.boot_ns);
        let at = now.utc_of(table.read_ns);
        let interval_ns = i64::try_from(ms_to_ns(snapshot.interval_ms.into()));
        let read = (at, interval_ns.unwrap_or(i64::MAX));
        let live = self.by_key.values().filter(|run| run.is_live());
        let mut live: Vec<i32> = live.map(|run| run.info().key.pid.get()).collect();
        let known = self.by_key.len();
        for row in &table.rows {
            let pid = row.key.pid.get();
            if row.gpus.is_empty() && !live.contains(&pid) {
                continue;
            }
            if !self.by_key.contains_key(&row.key) {
                if row.gpus.is_empty() || live.len() >= MAX_LIVE_RUNS {
                    continue;
                }
                live.push(pid);
                let run = Run::started(blocks.new_number(), row, &context, (now, at));
                self.by_key.insert(row.key.clone(), run);
            }
            if let Some(run) = self.by_key.get_mut(&row.key) {
                run.sample(row, &context, read, blocks);
                run.revision = self.revision;
            }
        }
        // A cut table says nothing of the processes it left out.
        if !table.truncated {
            for run in self.by_key.values_mut() {
                let is_listed = run.info().last_seen_utc_ns == at;
                if !is_listed && run.miss(&mut self.gpu_faults, now) {
                    run.revision = self.revision;
                }
            }
        }
        if self.by_key.len() > known {
            self.make_room();
        }
    }

    /// Past the runs listed at most, the ended ones last seen longest ago
    /// give way, the short ones first.
    fn make_room(&mut self) {
        while self.by_key.len() > MAX_LISTED_RUNS {
            let ended = || {
                self.by_key
                    .values()
                    .map(Run::info)
                    .filter(|run| !run.is_live())
            };
            let is_short = |run: &&RunInfo| run.runtime_ns() < SHORT_RUN_NS;
            let last_seen = |run: &&RunInfo| run.last_seen_utc_ns;
            let oldest = if ended().filter(is_short).count() > MAX_SHORT_RUNS {
                ended().filter(is_short).min_by_key(last_seen)
            } else {
                ended().min_by_key(last_seen)
            };
            let Some(key) = oldest.map(|run| run.key.clone()) else {
                break;
            };
            self.remove(&key);
        }
    }

    fn remove(&mut self, key: &ProcessKey) {
        if self.by_key.remove(key).is_some() {
            self.gone.push(key.clone());
        }
    }

    /// Every run that still runs, as far as the tables say.
    pub(crate) fn probe_targets(&self) -> Vec<ProbeTarget> {
        self.by_key.values().filter_map(Run::probe_target).collect()
    }

    /// Takes what the probe read.
    pub(crate) fn take_probe(&mut self, report: &ProbeReport, now: Now) {
        let oom_rose = matches!(
            (self.oom_kills, report.oom_kills),
            (Some(before), Some(after)) if after > before
        );
        self.oom_kills = report.oom_kills.or(self.oom_kills);
        let faults = &mut self.gpu_faults;
        let revision = self.revision + 1;
        let mut changed = false;
        for reading in &report.readings {
            if let Some(run) = self.by_key.get_mut(&reading.key)
                && run.take_reading(reading, report.read_boot_ns, (oom_rose, faults), now)
            {
                run.revision = revision;
                changed = true;
            }
        }
        if changed {
            self.change();
        }
    }

    pub(crate) fn note_signal(&mut self, key: &ProcessKey, signal: Signal, now: Now) {
        if let Some(run) = self.by_key.get_mut(key) {
            run.note_signal(signal, now);
        }
    }

    /// Lets the ended runs among `keys` go (D-108). One still running stays:
    /// the next table would follow it again at once.
    pub(crate) fn delete(&mut self, keys: &[ProcessKey]) {
        let held = self.by_key.len();
        for key in keys {
            if self.by_key.get(key).is_some_and(|run| !run.is_live()) {
                self.remove(key);
            }
        }
        if self.by_key.len() < held {
            self.change();
        }
    }

    /// The runs that changed after `revision`, without one all of them; the
    /// revision now; and those the file is to forget.
    pub(crate) fn unsaved(
        &mut self,
        revision: Option<u64>,
    ) -> (Vec<StoredRun>, u64, Vec<ProcessKey>) {
        let runs = self.by_key.values();
        let changed = runs.filter(|run| Some(run.revision) > revision);
        let changed = changed.map(Run::stored).collect();
        (changed, self.revision, std::mem::take(&mut self.gone))
    }

    /// The file still holds the ones that are `gone`.
    pub(crate) fn not_saved(&mut self, gone: Vec<ProcessKey>) {
        self.gone.extend(gone);
    }

    /// The run `request` names, over bars of a clock `shift_s` ahead of UTC.
    pub(crate) fn detail(
        &self,
        request: &RunRequest,
        blocks: &mut Blocks,
        shift_s: i64,
    ) -> Option<RunDetail> {
        let run = self.by_key.get(&request.key)?;
        let info = run.info();
        let second_of = |utc_ns: i64| utc_ns.div_euclid(NANOS_PER_SECOND.cast_signed());
        let started_s = second_of(info.started_utc_ns);
        let latest_s = match info.end {
            Some(_) => second_of(info.last_seen_utc_ns),
            None => request.latest_s.max(started_s),
        };
        let bar = match request.stretch.bar {
            BarSize::Auto => BarSize::covering(latest_s - started_s + 1, request.count),
            fixed => fixed,
        };
        let step_s = bar.step_s().unwrap_or(1);
        let until_s = request.stretch.until_s.unwrap_or(latest_s);
        let count = request.count + SPARE_BARS;
        let window = Window::ending_at(until_s, step_s, count, shift_s);
        let told = |metric: &RunMetric| !run.row().whole.of(*metric).is_empty();
        let charts = RunMetric::ALL.into_iter().filter(told);
        let mut bars_of = |metric| {
            let mut bars = blocks.bars(run.track(metric), &window);
            for (place, bar) in bars.iter_mut().enumerate() {
                // The minute that it began or ended in was not all its own.
                let is_before = window.bar_start_s(place + 1) <= started_s;
                if is_before || latest_s < window.bar_start_s(place) {
                    *bar = Bar::default();
                }
            }
            bars
        };
        Some(RunDetail {
            run: Arc::clone(run.row()),
            bar,
            window,
            lived: (started_s, latest_s),
            charts: charts.map(|metric| (metric, bars_of(metric))).collect(),
        })
    }

    /// What the run `key` held on the GPU labelled `gpu`; nothing in the bars
    /// it told nothing of.
    pub(crate) fn held_by(
        &self,
        key: &ProcessKey,
        gpu: &str,
        window: &Window,
        blocks: &mut Blocks,
    ) -> Vec<Bar> {
        let metric = |run: &&Run| {
            let slot = run.info().gpus.iter().position(|its| its == gpu)?;
            RunMetric::of_gpu(slot, GpuFigure::Memory)
        };
        let track = self.by_key.get(key).and_then(|run| {
            let metric = metric(&run)?;
            Some(run.track(metric))
        });
        track.map_or_else(
            || vec![Bar::default(); window.count],
            |track| blocks.bars(track, window),
        )
    }

    /// The parts of a chart of what the GPUs labelled `gpus` held together,
    /// which was told for the time that `total` holds: one for each color, a
    /// mean for each bar, a time a process was not listed as 0. Processes of
    /// one color, such as a job that was started again, make one part.
    pub(crate) fn memory_parts(
        &self,
        gpus: &BTreeSet<String>,
        total: &[Bar],
        window: &Window,
        blocks: &mut Blocks,
    ) -> Vec<HistoryPart> {
        let mut sums: BTreeMap<u8, Vec<f64>> = BTreeMap::new();
        for run in self.by_key.values() {
            let info = run.info();
            let is_over = info.last_seen_utc_ns < ns(window.start_s);
            if is_over || info.started_utc_ns >= ns(window.end_s()) {
                continue;
            }
            for (slot, _) in info
                .gpus
                .iter()
                .enumerate()
                .filter(|(_, gpu)| gpus.contains(*gpu))
            {
                let Some(metric) = RunMetric::of_gpu(slot, GpuFigure::Memory) else {
                    continue;
                };
                let color = match self.memory.color_of(&info.key) {
                    Some(color) => color,
                    // It counts among the others while every color is taken.
                    None if info.is_live() => continue,
                    None => preferred_color(&info.name),
                };
                let sums = sums.entry(color).or_insert_with(|| vec![0.0; total.len()]);
                for (sum, bar) in sums.iter_mut().zip(blocks.bars(run.track(metric), window)) {
                    *sum += bar.sum;
                }
            }
        }
        sums.retain(|_, sums| sums.iter().any(|sum| *sum > 0.0));
        let parts = sums.into_iter().map(|(slot, sums)| HistoryPart {
            slot,
            means: sums
                .into_iter()
                .zip(total)
                .map(|(sum, bar)| (!bar.is_empty()).then(|| sum / bar.held_s))
                .collect(),
        });
        parts.collect()
    }

    /// `kept_on_disk`: the file holds them.
    pub(crate) fn model(&mut self, kept_on_disk: bool) -> Arc<ProcessHistoryModel> {
        let kept = self.model.take();
        let model = kept.unwrap_or_else(|| Arc::new(self.build_model(kept_on_disk)));
        self.model = Some(Arc::clone(&model));
        model
    }

    fn build_model(&self, kept_on_disk: bool) -> ProcessHistoryModel {
        let runs = self.by_key.values().map(|run| Arc::clone(run.row()));
        let mut runs: Vec<Arc<RunRow>> = runs.collect();
        // Runs started at one time stay in key order.
        runs.sort_by_key(|run| Reverse((run.info.is_live(), run.info.started_utc_ns)));
        let ended_now = |run: &Arc<RunRow>| {
            let end = run.info.end;
            end.is_some_and(|end| end.utc_ns >= self.started_utc_ns)
                && run.info.runtime_ns() >= LONG_RUN_NS
        };
        let mut finished: Vec<Arc<RunRow>> =
            runs.iter().filter(|run| ended_now(run)).cloned().collect();
        finished.sort_by_key(|run| run.info.end.map(|end| end.utc_ns));
        finished.drain(..finished.len().saturating_sub(MAX_FINISHED));
        ProcessHistoryModel {
            runs,
            kept_on_disk,
            finished,
            tracked: self.memory.tracked(),
            other_gpu_bytes: self.memory.other().to_vec(),
        }
    }
}

const fn ns(utc_s: i64) -> i64 {
    utc_s.saturating_mul(NANOS_PER_SECOND.cast_signed())
}
