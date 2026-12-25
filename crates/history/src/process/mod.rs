//! The history of the GPU processes (D-76, D-77): each followed as a run
//! ([`run`]) by the rules of the [`book`], and what each held on each GPU
//! ([`memory`], D-64).
//!
//! [`ProcessHistory`] takes the process table of each beat with what a
//! sample needs beside it ([`table`]), and what a probe of the followed
//! processes read; it gives the runs, their charts and the processes' parts
//! of the memory charts. [`ProcessHistory::keep`] keeps the runs in a file.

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
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::{BootId, EntityId, ProcessKey};
use dgxtop_core::ports::{Logger, ProcessHistoryStore};
use dgxtop_core::process_history::StoredRun;
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail, RunRequest};
use dgxtop_core::process_probe::{ProbeReport, ProbeTarget};
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::{DiskHistory, HistoryPart};

use self::book::Book;
use self::run::Run;
use crate::clock::Now;
use crate::keeper::{Keeper, Kept, Lacking};

/// The one Process History: cheap to clone, shared by the Manager's thread,
/// the probe's and the one that keeps the file.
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
    /// The clock runs in the boot `boot_id`: runs of an earlier one have
    /// ended. `kept_on_disk`: [`Self::keep`] reads the file first, and the
    /// runs are followed when it has.
    #[must_use]
    pub fn new(
        clock: Arc<dyn TimeProvider>,
        boot_id: BootId,
        utc_offset_s: i32,
        kept_on_disk: bool,
    ) -> Self {
        let shift_ns = i64::from(utc_offset_s).saturating_mul(1_000_000_000);
        let now = Now::of(&*clock);
        let book = Book::new(boot_id, shift_ns, kept_on_disk, now);
        Self {
            clock,
            book: Arc::new(Mutex::new(book)),
        }
    }

    /// Takes the process table of `snapshot` with what a sample needs of
    /// the rest. Whether its processes were read since the last one: then
    /// the followed ones are to be probed.
    #[must_use]
    pub fn record(&self, snapshot: &Snapshot) -> bool {
        self.book().record(snapshot, Now::of(&*self.clock))
    }

    /// The followed processes, to probe them.
    #[must_use]
    pub fn probe_targets(&self) -> Vec<ProbeTarget> {
        self.book().probe_targets()
    }

    /// Takes what a probe of them read.
    pub fn take_probe(&self, report: &ProbeReport) {
        self.book().take_probe(report, Now::of(&*self.clock));
    }

    /// dgxtop sent `signal` to `key` (D-71): why it ends, if it soon does.
    pub fn note_signal(&self, key: &ProcessKey, signal: Signal) {
        self.book().note_signal(key, signal, Now::of(&*self.clock));
    }

    /// The user deleted these runs (D-108): the ended ones leave the list
    /// now and the file with its next write; a run still running stays.
    pub fn delete(&self, runs: &[ProcessKey]) {
        self.book().delete(runs);
    }

    /// The runs and colors; the same `Arc` until something changed.
    #[must_use]
    pub fn latest(&self) -> Arc<ProcessHistoryModel> {
        self.book().model()
    }

    /// The run `request` names, with its bars; `None` when it is not listed.
    #[must_use]
    pub fn run(&self, request: &RunRequest) -> Option<RunDetail> {
        self.book().detail(request)
    }

    /// Each tracked process's part of a memory chart of the GPUs in `gpus`,
    /// a mean for each bar of `tier` in `window` (`[start, end)`, UTC), in
    /// color order; a process that held nothing there is left out.
    #[must_use]
    pub fn memory_parts(
        &self,
        gpus: &BTreeSet<EntityId>,
        tier: Tier,
        window: (i64, i64),
    ) -> Vec<HistoryPart> {
        let now = Now::of(&*self.clock);
        self.book().memory.parts(gpus, tier, window, now)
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

    /// Starts following runs on top of what the file held. They are made
    /// before the book is taken: a file full of runs delays no beat.
    fn open(&self, stored: Vec<StoredRun>, now: Now) {
        let book = self.book();
        let (boot_id, shift_ns) = (book.boot_id.clone(), book.shift_ns);
        drop(book);
        let kept = stored
            .into_iter()
            .map(|stored| Run::restored(stored, &boot_id, shift_ns, now))
            .collect();
        self.book().open(kept);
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

    fn open(&mut self, now: Now) -> Result<(), InfraError> {
        let loaded = self.store.load();
        let stored = loaded.inspect_err(|_| self.history.open(Vec::new(), now))?;
        self.holds = stored.iter().map(|run| run.info.key.clone()).collect();
        self.history.open(stored, now);
        Ok(())
    }

    /// The runs that left the book leave the file too.
    fn save(&mut self, lacking: Lacking) -> Result<(), InfraError> {
        let mut book = self.history.book();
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
