//! Keeps the Overview History in its file, on a thread of its own.
//!
//! The file is read once at the start. Then, a little after each full
//! minute, the bars that ended since the last time are written in one
//! transaction; what a failed write left out goes with the next one, since
//! the bars are all still in memory. At the end the unfinished minute goes
//! too: the coarser bars are made of the minutes when the file is read.

use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use dgxtop_core::errors::InfraError;
use dgxtop_core::overview_history::StoredSeries;
use dgxtop_core::ports::{LogLevel, Logger, OverviewStore};
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::DiskHistory;

use super::OverviewHistory;

const LOG_TARGET: &str = "history.overview";
/// The readings of a minute are committed this long after it at the latest.
const GRACE_NS: i64 = 3_000_000_000;

/// See the module documentation.
pub struct OverviewKeeper {
    history: OverviewHistory,
    store: Box<dyn OverviewStore>,
    logger: Arc<dyn Logger>,
    /// Every bar that ended by then is in the file.
    saved_until: i64,
}

impl fmt::Debug for OverviewKeeper {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OverviewKeeper")
            .field("saved_until", &self.saved_until)
            .finish_non_exhaustive()
    }
}

impl OverviewKeeper {
    #[must_use]
    pub const fn new(
        history: OverviewHistory,
        store: Box<dyn OverviewStore>,
        logger: Arc<dyn Logger>,
    ) -> Self {
        Self {
            history,
            store,
            logger,
            saved_until: i64::MIN,
        }
    }

    /// Reads the file and keeps it until `stop` says so or its sender is
    /// gone. A file that cannot be read is left alone: the history goes on
    /// in memory.
    pub fn run(mut self, stop: &Receiver<()>) {
        if !self.load() {
            return;
        }
        while matches!(
            stop.recv_timeout(self.until_next_minute()),
            Err(RecvTimeoutError::Timeout)
        ) {
            self.save_ended_minutes();
        }
        self.save_the_rest();
    }

    pub(super) fn load(&mut self) -> bool {
        match self.store.load() {
            Ok(stored) => {
                self.saved_until = newest_minute(&stored, self.history.now_utc_ns());
                self.history.open(stored, DiskHistory::On);
                true
            }
            Err(error) => {
                self.report(&error);
                let issue = DiskHistory::Failed(error.to_string());
                self.history.open(Vec::new(), issue);
                false
            }
        }
    }

    fn until_next_minute(&self) -> Duration {
        let now = self.history.now_utc_ns();
        let due = last_minute(now)
            .saturating_add(Tier::OneMinute.step_i64())
            .saturating_add(GRACE_NS);
        Duration::from_nanos(u64::try_from(due.saturating_sub(now)).unwrap_or(0))
    }

    pub(super) fn save_ended_minutes(&mut self) {
        let until = last_minute(self.history.now_utc_ns());
        // Set back, the clock runs over minutes that were written before.
        let before = until.saturating_sub(Tier::OneMinute.step_i64());
        self.saved_until = self.saved_until.min(before);
        let ended = self.history.ended(self.saved_until, until);
        let mut written = self.store.save(&ended);
        if written.is_ok() {
            self.saved_until = until;
            if until.rem_euclid(Tier::OneHour.step_i64()) == 0 {
                written = self.store.prune();
            }
        }
        self.show(written);
    }

    pub(super) fn save_the_rest(&mut self) {
        let now = self.history.now_utc_ns();
        let rest = self.history.unsaved(self.saved_until, now);
        let written = self.store.save(&rest);
        self.show(written);
    }

    /// Shows on the charts whether the file keeps up, and logs when that
    /// changes.
    fn show(&self, written: Result<(), InfraError>) {
        let kept = matches!(self.history.book().disk, DiskHistory::On);
        match written {
            Ok(()) if kept => {}
            Ok(()) => {
                self.history.set_disk(DiskHistory::On);
                self.logger
                    .log(LogLevel::Info, LOG_TARGET, "the history is kept again");
            }
            Err(error) => {
                if kept {
                    self.report(&error);
                }
                self.history
                    .set_disk(DiskHistory::Failed(error.to_string()));
            }
        }
    }

    fn report(&self, error: &InfraError) {
        let line = format!(
            "HISTORY_NOT_KEPT [{}]: only this run is shown: {error}",
            error.code().as_str()
        );
        self.logger.log(LogLevel::Warn, LOG_TARGET, &line);
    }
}

/// The last full minute whose readings are all committed at `now`.
fn last_minute(now: i64) -> i64 {
    Tier::OneMinute.align(now.saturating_sub(GRACE_NS), 0)
}

/// The start of the newest minute the file holds: it may have been written
/// unfinished, and the coarser bars it belongs to are not in the file yet.
fn newest_minute(stored: &[StoredSeries], now: i64) -> i64 {
    stored
        .iter()
        .flat_map(|series| &series.buckets)
        .filter(|(tier, _)| *tier == Tier::OneMinute)
        .map(|(_, minute)| minute.start_utc_ns)
        .filter(|start| *start <= now)
        .max()
        .unwrap_or(i64::MIN)
}
