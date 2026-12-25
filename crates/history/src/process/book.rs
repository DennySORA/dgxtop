//! The runs, and the rules of when one starts, ends and gives way (D-76,
//! D-77).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dgxtop_core::action::Signal;
use dgxtop_core::canonical::{CatalogSnapshot, ImmutableSnapshot, ProcessTable};
use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::{BootId, ProcessKey};
use dgxtop_core::process_history::{MAX_LISTED_RUNS, MAX_LIVE_RUNS, StoredRun};
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail, RunRequest, RunRow};
use dgxtop_core::process_probe::{ProbeReading, ProbeReport, ProbeState, ProbeTarget};
use dgxtop_core::view::DiskHistory;

use super::memory::MemoryRecord;
use super::run::Run;
use super::table::TableContext;
use crate::clock::{ClockWatch, Now};
use crate::keeper::Lacking;

/// Buckets of all runs together, 424 bytes each: only hundreds of runs of
/// many hours reach it.
const MAX_BUCKETS: usize = 150_000;
/// A run that lasted this long is worth a word when it ends.
const LONG_RUN_NS: u64 = 5 * 60 * NANOS_PER_SECOND;
const MAX_FINISHED: usize = 8;

/// What the process history holds in memory.
#[derive(Debug)]
pub(super) struct Book {
    boot_id: BootId,
    /// The local clock's offset from UTC, which the bars follow.
    shift_ns: i64,
    started_utc_ns: i64,
    runs: BTreeMap<ProcessKey, Run>,
    pub(super) memory: MemoryRecord,
    /// The table taken last: its cycle and read time.
    table: Option<(u64, u64)>,
    clock: ClockWatch,
    /// The kernel's count of OOM kills at the last probe.
    oom_kills: Option<u64>,
    /// Its file is not read yet: the runs start on top of what it holds.
    opening: bool,
    disk: DiskHistory,
    /// Moves with every change of what is listed or kept.
    revision: u64,
    /// As of the last change, once someone asked.
    model: Option<Arc<ProcessHistoryModel>>,
}

impl Book {
    pub(super) fn new(boot_id: BootId, shift_ns: i64, kept_on_disk: bool, now: Now) -> Self {
        Self {
            boot_id,
            shift_ns,
            started_utc_ns: now.utc_ns,
            runs: BTreeMap::new(),
            memory: MemoryRecord::new(shift_ns),
            table: None,
            clock: ClockWatch::new(),
            oom_kills: None,
            opening: kept_on_disk,
            disk: if kept_on_disk {
                DiskHistory::On
            } else {
                DiskHistory::Off
            },
            revision: 0,
            model: None,
        }
    }

    pub(super) fn detail(&self, request: &RunRequest) -> Option<RunDetail> {
        let run = self.runs.get(&request.key)?;
        Some(RunDetail {
            run: Arc::clone(run.row()),
            bars: run.bars().chart(request.bar, request.columns),
        })
    }

    pub(super) fn note_signal(&mut self, key: &ProcessKey, signal: Signal, now: Now) {
        if let Some(run) = self.runs.get_mut(key) {
            run.note_signal(signal, now);
        }
    }

    pub(super) fn keys(&self) -> BTreeSet<ProcessKey> {
        self.runs.keys().cloned().collect()
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn set_disk(&mut self, disk: DiskHistory) {
        self.disk = disk;
        self.change();
    }

    fn change(&mut self) {
        self.revision += 1;
        self.model = None;
    }

    /// Starts following runs on top of what the file held; the table of the
    /// last commit counts again, now for the runs too.
    pub(super) fn open(&mut self, stored: Vec<StoredRun>, now: Now) {
        self.change();
        for stored in stored {
            let had_ended = !stored.info.is_live();
            let mut run = Run::restored(stored, &self.boot_id, self.shift_ns, now);
            if !run.is_live() && !had_ended {
                run.revision = self.revision;
            }
            self.runs.insert(run.info().key.clone(), run);
        }
        self.make_room();
        self.opening = false;
        self.table = None;
    }

    /// Takes the process table of `snapshot`; `false` when it was taken.
    pub(super) fn record(
        &mut self,
        snapshot: &ImmutableSnapshot,
        catalog: &CatalogSnapshot,
        period_ms: u64,
        now: Now,
    ) -> bool {
        let table = &snapshot.process_table;
        let identity = (table.cycle_id, table.read_finished_boot_ns);
        if table.read_finished_boot_ns == 0 || self.table.replace(identity) == Some(identity) {
            return false;
        }
        self.change();
        if self.clock.was_set_back(now) {
            self.memory.forget_after(now.utc_ns);
            for run in self.runs.values_mut().filter(|run| run.is_live()) {
                run.forget_after(now.utc_ns);
            }
        }
        self.memory.record(table, period_ms, now);
        if !self.opening {
            self.follow(table, &TableContext::of(snapshot, catalog), now);
        }
        true
    }

    /// Adds a sample to each run the table lists, starts one for each GPU
    /// process not followed yet, and ends the ones it lost.
    fn follow(&mut self, table: &ProcessTable, context: &TableContext, now: Now) {
        let at = now.utc_of(table.read_finished_boot_ns);
        let mut live: Vec<i32> = self
            .runs
            .iter()
            .filter(|(_, run)| run.is_live())
            .map(|(key, _)| key.pid.get())
            .collect();
        let known = self.runs.len();
        for row in &table.rows {
            let pid = row.key.pid.get();
            if row.gpu.is_empty() && !live.contains(&pid) {
                continue;
            }
            if !self.runs.contains_key(&row.key) {
                if row.gpu.is_empty() || live.len() >= MAX_LIVE_RUNS {
                    continue;
                }
                live.push(pid);
                let run = Run::started(row, context, self.shift_ns, (now, at));
                self.runs.insert(row.key.clone(), run);
            }
            if let Some(run) = self.runs.get_mut(&row.key) {
                run.sample(row, context, at);
                run.revision = self.revision;
            }
        }
        // A cut table says nothing of the processes it left out.
        if !table.truncated {
            for run in self.runs.values_mut() {
                let is_listed = run.info().last_seen_utc_ns == at;
                if !is_listed && run.miss(now) {
                    run.revision = self.revision;
                }
            }
        }
        if self.runs.len() > known {
            self.make_room();
        }
    }

    /// The ended runs last seen longest ago give way, past the runs listed
    /// or the buckets held at most.
    fn make_room(&mut self) {
        let buckets_of = |run: &Run| run.bars().bucket_count();
        let mut buckets: usize = self.runs.values().map(buckets_of).sum();
        while self.runs.len() > MAX_LISTED_RUNS || buckets > MAX_BUCKETS {
            let oldest = self
                .runs
                .iter()
                .filter(|(_, run)| !run.is_live())
                .min_by_key(|(_, run)| run.info().last_seen_utc_ns)
                .map(|(key, _)| key.clone());
            let Some(run) = oldest.and_then(|key| self.runs.remove(&key)) else {
                break;
            };
            buckets = buckets.saturating_sub(buckets_of(&run));
        }
    }

    /// Every run that still runs, as far as the tables say.
    pub(super) fn probe_targets(&self) -> Vec<ProbeTarget> {
        self.runs.values().filter_map(Run::probe_target).collect()
    }

    /// Takes what the probe read.
    pub(super) fn take_probe(
        &mut self,
        report: &ProbeReport,
        derive: impl Fn(&ProbeState, &ProbeReading, u64) -> ProbeState,
        now: Now,
    ) {
        let oom_rose = matches!(
            (self.oom_kills, report.oom_kills),
            (Some(before), Some(after)) if after > before
        );
        self.oom_kills = report.oom_kills.or(self.oom_kills);
        let revision = self.revision + 1;
        let mut changed = false;
        for reading in &report.readings {
            let derived = |last: &ProbeState| derive(last, reading, report.read_boot_ns);
            if let Some(run) = self.runs.get_mut(&reading.key)
                && run.take_reading(reading, derived, oom_rose, now)
            {
                run.revision = revision;
                changed = true;
            }
        }
        if changed {
            self.change();
        }
    }

    /// Lets the ended runs among `keys` go (D-108). One still running stays:
    /// the next table would follow it again at once.
    pub(super) fn delete(&mut self, keys: &[ProcessKey]) {
        let held = self.runs.len();
        for key in keys {
            if self.runs.get(key).is_some_and(|run| !run.is_live()) {
                self.runs.remove(key);
            }
        }
        if self.runs.len() < held {
            self.change();
        }
    }

    /// The runs the file lacks bars of or whose record changed after
    /// `revision`.
    pub(super) fn lacking(&mut self, lacking: Lacking, revision: u64) -> Vec<StoredRun> {
        self.runs
            .values_mut()
            .filter_map(|run| {
                let buckets = lacking.of(run.bars_mut());
                (run.revision > revision || !buckets.is_empty()).then(|| StoredRun {
                    info: run.info().clone(),
                    buckets,
                })
            })
            .collect()
    }

    pub(super) fn model(&mut self) -> Arc<ProcessHistoryModel> {
        let kept = self.model.take();
        let model = kept.unwrap_or_else(|| Arc::new(self.build_model()));
        self.model = Some(Arc::clone(&model));
        model
    }

    fn build_model(&self) -> ProcessHistoryModel {
        let mut runs: Vec<Arc<RunRow>> = self
            .runs
            .values()
            .map(|run| Arc::clone(run.row()))
            .collect();
        // Runs started at one time stay in key order.
        runs.sort_by_key(|run| Reverse((run.info.is_live(), run.info.started_utc_ns)));
        let mut finished: Vec<Arc<RunRow>> = runs
            .iter()
            .filter(|run| {
                let ended_now = |end: i64| end >= self.started_utc_ns;
                run.info.end.is_some_and(|end| ended_now(end.utc_ns))
                    && run.info.runtime_ns() >= LONG_RUN_NS
            })
            .cloned()
            .collect();
        finished.sort_by_key(|run| run.info.end.map(|end| end.utc_ns));
        finished.drain(..finished.len().saturating_sub(MAX_FINISHED));
        ProcessHistoryModel {
            runs,
            kept_on_disk: self.disk == DiskHistory::On,
            finished,
            tracked: self.memory.tracked(),
            other_gpu_bytes: self.memory.other().to_vec(),
        }
    }
}
