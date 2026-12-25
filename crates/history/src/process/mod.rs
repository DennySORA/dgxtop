//! The history of the GPU processes (D-76, D-77): each followed as a run
//! ([`run`]) by the rules of the [`book`], and what each held on each GPU
//! ([`memory`], D-64).
//!
//! [`ProcessHistory`] takes each committed process table with what a sample
//! needs beside it ([`table`]), and what a probe of the followed processes
//! read. The Manager reads the runs, their charts and the processes' parts
//! of the memory charts through `ProcessHistoryPort`;
//! [`ProcessHistory::keep`] keeps the runs in a file.

mod book;
mod ending;
mod memory;
mod run;
mod table;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::fmt;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dgxtop_core::action::Signal;
use dgxtop_core::canonical::{CatalogSnapshot, ImmutableSnapshot};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::ports::{Logger, ProcessHistoryPort, ProcessHistoryStore};
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail, RunRequest};
use dgxtop_core::process_probe::{ProbeReading, ProbeReport, ProbeState, ProbeTarget};
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::{DiskHistory, HistoryPart};

use self::book::Book;
use crate::clock::Now;
use crate::keeper::{Keeper, Kept, Lacking, newest_minute};

/// The one Process History: cheap to clone, shared by the thread that
/// commits and draws, the probe's and the one that keeps the file.
#[derive(Clone)]
pub struct ProcessHistory {
    clock: Arc<dyn TimeProvider>,
    book: Arc<Mutex<Book>>,
}

impl fmt::Debug for ProcessHistory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessHistory")
            .finish_non_exhaustive()
    }
}

impl ProcessHistory {
    /// `kept_on_disk`: [`Self::keep`] reads the file first, and the runs
    /// are followed when it has.
    #[must_use]
    pub fn new(clock: Arc<dyn TimeProvider>, utc_offset_s: i32, kept_on_disk: bool) -> Self {
        let shift_ns = i64::from(utc_offset_s).saturating_mul(1_000_000_000);
        let now = Now::of(&*clock);
        let book = Book::new(clock.boot_id(), shift_ns, kept_on_disk, now);
        Self {
            clock,
            book: Arc::new(Mutex::new(book)),
        }
    }

    /// The followed processes, to probe them.
    #[must_use]
    pub fn probe_targets(&self) -> Vec<ProbeTarget> {
        self.book().probe_targets()
    }

    /// Takes what a probe of them read; `derive` makes the values of a
    /// reading and of what the last one of its process left (D-79), given
    /// when it was read (boot clock).
    pub fn take_probe(
        &self,
        report: &ProbeReport,
        derive: impl Fn(&ProbeState, &ProbeReading, u64) -> ProbeState,
    ) {
        let mut book = self.book();
        book.take_probe(report, derive, Now::of(&*self.clock));
    }

    /// Keeps the runs in `store` until `stop` says so or its sender is gone.
    pub fn keep(
        &self,
        store: Box<dyn ProcessHistoryStore>,
        logger: Arc<dyn Logger>,
        stop: &Receiver<()>,
    ) {
        let clock = Arc::clone(&self.clock);
        Keeper::new(RunsFile::new(self.clone(), store), clock, logger).run(stop);
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ProcessHistoryPort for ProcessHistory {
    fn record(
        &self,
        snapshot: &ImmutableSnapshot,
        catalog: &CatalogSnapshot,
        period_ms: u64,
    ) -> bool {
        let mut book = self.book();
        book.record(snapshot, catalog, period_ms, Now::of(&*self.clock))
    }

    fn note_signal(&self, key: &ProcessKey, signal: Signal) {
        let now = Now::of(&*self.clock);
        self.book().note_signal(key, signal, now);
    }

    fn delete(&self, runs: &[ProcessKey]) {
        self.book().delete(runs);
    }

    fn latest(&self) -> Arc<ProcessHistoryModel> {
        self.book().model()
    }

    fn run(&self, request: &RunRequest) -> Option<RunDetail> {
        self.book().detail(request)
    }

    fn memory_parts(
        &self,
        gpus: &BTreeSet<EntityId>,
        tier: Tier,
        window: (i64, i64),
    ) -> Vec<HistoryPart> {
        let now = Now::of(&*self.clock);
        self.book().memory.parts(gpus, tier, window, now)
    }
}

/// The runs and their file.
struct RunsFile {
    history: ProcessHistory,
    store: Box<dyn ProcessHistoryStore>,
    /// The runs it holds.
    holds: BTreeSet<ProcessKey>,
    /// The book's revision it was written at.
    revision: u64,
}

impl RunsFile {
    const fn new(history: ProcessHistory, store: Box<dyn ProcessHistoryStore>) -> Self {
        Self {
            history,
            store,
            holds: BTreeSet::new(),
            revision: 0,
        }
    }
}

impl Kept for RunsFile {
    const TARGET: &'static str = "history.process";

    fn open(&mut self, now: Now) -> Result<i64, InfraError> {
        let loaded = self.store.load();
        let stored = loaded.inspect_err(|_| self.history.book().open(Vec::new(), now))?;
        self.holds = stored.iter().map(|run| run.info.key.clone()).collect();
        let buckets = stored.iter().flat_map(|run| &run.buckets);
        let newest = newest_minute(buckets, now);
        self.history.book().open(stored, now);
        Ok(newest)
    }

    /// The runs that left the book leave the file too.
    fn save(&mut self, lacking: Lacking) -> Result<(), InfraError> {
        let book = self.history.book();
        let runs = book.lacking(lacking, self.revision);
        let (listed, revision) = (book.keys(), book.revision());
        drop(book);
        let gone: Vec<ProcessKey> = self.holds.difference(&listed).cloned().collect();
        self.store.save(&runs, &gone)?;
        (self.holds, self.revision) = (listed, revision);
        Ok(())
    }

    fn prune(&mut self) -> Result<(), InfraError> {
        self.store.prune()
    }

    fn set_disk(&self, disk: DiskHistory) {
        self.history.book().set_disk(disk);
    }
}
