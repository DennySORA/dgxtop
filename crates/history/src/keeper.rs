//! Keeps the history on a thread of its own: in its file, or without one in
//! memory alone.
//!
//! The file is read once at the start. A little after each full minute the
//! blocks whose time is over are closed, and everything that changed is
//! written in one transaction; what a failed write left out goes with the
//! next one. In between the keeper brings back what a chart waits for. At
//! the end it writes the rest.

use std::fmt;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::errors::InfraError;
use dgxtop_core::ports::{HistoryStore, LogLevel, Logger};
use dgxtop_core::recorded::{Level, Recorded};
use dgxtop_core::view::DiskHistory;

use crate::clock::Now;
use crate::earlier;
use crate::history::{Book, Saved, lock};

const LOG: &str = "history";
const MINUTE_NS: i64 = 60_000_000_000;
/// The last readings of a minute have come in this long after it.
const GRACE_NS: i64 = 3_000_000_000;

/// See the module documentation.
pub struct Keeper {
    book: Arc<Mutex<Book>>,
    clock: Arc<dyn TimeProvider>,
    woken: Receiver<()>,
}

impl fmt::Debug for Keeper {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Keeper").finish_non_exhaustive()
    }
}

/// The file and what it holds.
pub(crate) struct File {
    store: Box<dyn HistoryStore>,
    /// `None` while it holds nothing.
    saved: Option<Saved>,
    /// It took or gave the last time what it was asked to.
    works: bool,
}

impl Keeper {
    pub(crate) const fn new(
        book: Arc<Mutex<Book>>,
        clock: Arc<dyn TimeProvider>,
        woken: Receiver<()>,
    ) -> Self {
        Self { book, clock, woken }
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        lock(&self.book)
    }

    /// Works until the history is closed. `told` is called when something a
    /// chart waited for is back.
    pub fn run(self, store: Option<Box<dyn HistoryStore>>, logger: &dyn Logger, told: impl Fn()) {
        let mut file = store.and_then(|store| self.open(store, logger));
        let mut due_ns = next_tick_ns(self.now());
        loop {
            let left = Duration::from_nanos(due_ns.saturating_sub(self.now().boot_ns));
            let woken = self.woken.recv_timeout(left);
            if self.book().is_closing || woken == Err(RecvTimeoutError::Disconnected) {
                break;
            }
            if let Some(file) = &mut file
                && self.bring_back(file, logger)
            {
                told();
            }
            if self.now().boot_ns >= due_ns {
                self.tick(file.as_mut(), logger);
                due_ns = next_tick_ns(self.now());
            }
        }
        self.tick(file.as_mut(), logger);
    }

    fn now(&self) -> Now {
        Now::of(&*self.clock)
    }

    /// Reads the file and starts the recording on top of it. One that
    /// cannot be read is left alone: the history goes on in memory.
    pub(crate) fn open(
        &self,
        mut store: Box<dyn HistoryStore>,
        logger: &dyn Logger,
    ) -> Option<File> {
        let loaded = store.load();
        let now = self.now();
        let mut recorded = match loaded {
            Ok(recorded) => recorded,
            Err(error) => {
                let mut book = self.book();
                book.open(Recorded::default(), now);
                book.set_disk(DiskHistory::Failed(error.to_string()));
                drop(book);
                logger.log(LogLevel::Warn, LOG, &not_kept(&error));
                return None;
            }
        };
        let earlier = std::mem::take(&mut recorded.earlier);
        let takes_over = !(earlier.series.is_empty() && earlier.runs.is_empty());
        let saved = Saved {
            series: recorded.last_number,
            runs: 0,
        };
        let blocks = earlier::take_over(earlier, &mut recorded, now.utc_s());
        let mut book = self.book();
        book.open(recorded, now);
        for (id, strips) in blocks {
            book.blocks.lay(id, strips, now.utc_s());
        }
        drop(book);
        let mut file = File {
            store,
            saved: (!takes_over).then_some(saved),
            works: true,
        };
        if takes_over {
            self.tick(Some(&mut file), logger);
        }
        Some(file)
    }

    /// Reads the blocks that charts wait for; whether there were any.
    pub(crate) fn bring_back(&self, file: &mut File, logger: &dyn Logger) -> bool {
        let wanted = self.book().blocks.take_wanted();
        for id in &wanted {
            let found = file.store.read(*id);
            self.note(file, found.as_ref().map(|_| ()), logger);
            // Where the file could not be read the chart asks again.
            if let Ok(bytes) = found {
                self.book().blocks.take_back(*id, bytes);
            }
        }
        !wanted.is_empty()
    }

    /// Closes what is over and writes what changed.
    pub(crate) fn tick(&self, file: Option<&mut File>, logger: &dyn Logger) {
        let now_s = self.now().utc_s();
        let mut book = self.book();
        book.blocks.close_ended(now_s);
        book.blocks.rest();
        let on_disk = file.is_some();
        book.blocks.prune(|level| budget(level, on_disk));
        let Some(file) = file else {
            return;
        };
        let (changes, after) = book.unsaved(file.saved);
        drop(book);
        let written = file.store.save(&changes);
        if written.is_ok() {
            self.book().saved(&changes);
            file.saved = Some(after);
        } else {
            self.book().not_saved(changes);
        }
        self.note(file, written.as_ref().copied(), logger);
    }

    /// Tells the owner when the file stops working, and when it works again.
    fn note(&self, file: &mut File, done: Result<(), &InfraError>, logger: &dyn Logger) {
        let worked = std::mem::replace(&mut file.works, done.is_ok());
        match done {
            Ok(()) if !worked => {
                self.book().set_disk(DiskHistory::On);
                logger.log(LogLevel::Info, LOG, "the history is kept again");
            }
            Err(error) if worked => {
                self.book().set_disk(DiskHistory::Failed(error.to_string()));
                logger.log(LogLevel::Warn, LOG, &not_kept(error));
            }
            Ok(()) | Err(_) => {}
        }
    }
}

/// A little after the next full minute, on the boot clock: the wall clock may
/// be set back.
fn next_tick_ns(now: Now) -> u64 {
    let into_minute = now.utc_ns.saturating_sub(GRACE_NS).rem_euclid(MINUTE_NS);
    let left = u64::try_from(MINUTE_NS - into_minute).unwrap_or(0);
    now.boot_ns.saturating_add(left)
}

fn not_kept(error: &InfraError) -> String {
    format!("HISTORY_NOT_KEPT: only this run is shown: {error}")
}

/// The bytes of the closed blocks of a level that are kept: with a file days
/// of seconds even of a busy machine, months of minutes and years of
/// quarters, 35 MiB in all.
const fn budget(level: Level, on_disk: bool) -> usize {
    const MIB: usize = 1 << 20;
    match (level, on_disk) {
        (Level::Second, true) => 15 * MIB,
        (Level::Minute, true) => 8 * MIB,
        (Level::Quarter, true) => 12 * MIB,
        (Level::Second, false) => 4 * MIB,
        (Level::Minute | Level::Quarter, false) => 2 * MIB,
    }
}
