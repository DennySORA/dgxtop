//! Keeps a history in its file, on a thread of its own.
//!
//! The file is read once at the start; the coarser bars it lacks are made of
//! the finer ones. Then, a little after each full minute, the bars that
//! ended since the last time are written in one transaction, the first time
//! with the ones that had to be made; what a failed write left out goes with
//! the next one, since the bars are all still in memory. At the end the
//! unfinished minute goes too.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use dgxtop_compression::{BarSeries, Bucket};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::errors::InfraError;
use dgxtop_core::ports::{LogLevel, Logger};
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::DiskHistory;

use crate::clock::Now;

/// The readings of a minute are committed this long after it at the latest.
const GRACE_NS: i64 = 3_000_000_000;

/// A history and its file.
pub(crate) trait Kept {
    /// The target of its log lines.
    const TARGET: &'static str;

    /// Reads the file and starts recording on top of it, or without it when
    /// it cannot be read.
    fn open(&mut self, now: Now) -> Result<(), InfraError>;
    fn save(&mut self, lacking: Lacking) -> Result<(), InfraError>;
    fn prune(&mut self) -> Result<(), InfraError>;
    fn set_disk(&self, disk: DiskHistory);
}

/// The bars a file lacks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lacking {
    /// Nothing was written since it was read: the bars made then go too.
    first: bool,
    /// It holds every other bar that ended by then.
    after: i64,
    pub(crate) until: i64,
    /// The recording ends here: the minute being filled goes too.
    closing: bool,
}

impl Lacking {
    pub(crate) fn of<B: Bucket>(self, bars: &mut BarSeries<B>) -> Vec<(Tier, B)> {
        if !self.first {
            bars.forget_made();
        }
        let is_over = |(tier, bucket): &(Tier, B)| end_of(*tier, bucket) <= self.after;
        let made = bars.made().iter().copied().filter(is_over);
        let unfinished = bars
            .buckets(Tier::OneMinute)
            .back()
            .filter(|minute| self.closing && end_of(Tier::OneMinute, *minute) > self.until);
        made.chain(bars.ended((self.after, self.until)))
            .chain(unfinished.map(|minute| (Tier::OneMinute, *minute)))
            .collect()
    }
}

/// See the module documentation.
pub(crate) struct Keeper<H> {
    history: H,
    clock: Arc<dyn TimeProvider>,
    logger: Arc<dyn Logger>,
    /// Every bar that ended by then is in the file, but for the ones made
    /// when it was read while `first` holds.
    saved_until: i64,
    /// Nothing was written since the file was read.
    first: bool,
    /// The file was read or written the last time.
    keeps_up: bool,
}

impl<H: Kept> Keeper<H> {
    pub(crate) const fn new(
        history: H,
        clock: Arc<dyn TimeProvider>,
        logger: Arc<dyn Logger>,
    ) -> Self {
        Self {
            history,
            clock,
            logger,
            saved_until: i64::MIN,
            first: true,
            keeps_up: true,
        }
    }

    /// Reads the file and keeps it until `stop` says so or its sender is
    /// gone. A file that cannot be read is left alone: the history goes on
    /// in memory.
    pub(crate) fn run(mut self, stop: &Receiver<()>) {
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

    pub(crate) fn load(&mut self) -> bool {
        let now = Now::of(&*self.clock);
        self.saved_until = now.utc_ns;
        let opened = self.history.open(now);
        let is_open = opened.is_ok();
        self.show(opened);
        is_open
    }

    fn now_utc_ns(&self) -> i64 {
        Now::of(&*self.clock).utc_ns
    }

    fn until_next_minute(&self) -> Duration {
        let now = self.now_utc_ns();
        let due = last_minute(now)
            .saturating_add(Tier::OneMinute.step_i64())
            .saturating_add(GRACE_NS);
        Duration::from_nanos(u64::try_from(due.saturating_sub(now)).unwrap_or(0))
    }

    pub(crate) fn save_ended_minutes(&mut self) {
        let until = last_minute(self.now_utc_ns());
        // Set back, the clock runs over minutes that were written before.
        let before = until.saturating_sub(Tier::OneMinute.step_i64());
        let mut written = self.history.save(Lacking {
            first: self.first,
            after: self.saved_until.min(before),
            until,
            closing: false,
        });
        if written.is_ok() {
            self.first = false;
            self.saved_until = until;
            if until.rem_euclid(Tier::OneHour.step_i64()) == 0 {
                written = self.history.prune();
            }
        }
        self.show(written);
    }

    pub(crate) fn save_the_rest(&mut self) {
        let written = self.history.save(Lacking {
            first: self.first,
            after: self.saved_until,
            until: self.now_utc_ns(),
            closing: true,
        });
        self.show(written);
    }

    /// Shows whether the file keeps up, and logs when that changes.
    fn show(&mut self, done: Result<(), InfraError>) {
        let kept_up = std::mem::replace(&mut self.keeps_up, done.is_ok());
        match done {
            Ok(()) if kept_up => {}
            Ok(()) => {
                self.history.set_disk(DiskHistory::On);
                self.logger
                    .log(LogLevel::Info, H::TARGET, "the history is kept again");
            }
            Err(error) => {
                if kept_up {
                    let line = format!("HISTORY_NOT_KEPT: only this run is shown: {error}");
                    self.logger.log(LogLevel::Warn, H::TARGET, &line);
                }
                self.history
                    .set_disk(DiskHistory::Failed(error.to_string()));
            }
        }
    }
}

/// The last full minute whose readings are all committed at `now`.
fn last_minute(now: i64) -> i64 {
    Tier::OneMinute.align(now.saturating_sub(GRACE_NS), 0)
}

fn end_of(tier: Tier, bucket: &impl Bucket) -> i64 {
    bucket.start_utc_ns().saturating_add(tier.step_i64())
}
