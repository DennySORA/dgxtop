//! When the adapters are read, and how what they gave reaches the engine.
//!
//! Every reader waits for the same moments, the whole multiples of the
//! interval on one [`Grid`]. So one beat brings everything together and the
//! screen changes once. The engine says what is wanted in a
//! [`Schedule`]; a reader looks at it whenever it wakes, and answers with
//! [`Delivery`]s.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::clock::Grid;
use crate::identity::Pid;
use crate::reading::{AdapterId, Catalog, ReadGroup, Readings};
use crate::view::ReaderStatus;

/// What the engine wants read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub interval_ms: u32,
    /// Whether the GPUs' driver is asked at all.
    pub gpus: bool,
    /// Somebody looks at a GPU's details, at the machine's.
    pub gpu_details: bool,
    pub system_details: bool,
    /// The processes someone asks about, by PID.
    pub processes: Vec<Pid>,
}

impl Wanted {
    /// Whether someone looks at what `group` tells. What one view alone
    /// shows is read only while it is shown: most of it keeps a driver
    /// busy for milliseconds.
    #[must_use]
    pub const fn wants(&self, group: ReadGroup) -> bool {
        match group {
            ReadGroup::GpuActivity | ReadGroup::GpuCounters | ReadGroup::Pcie => self.gpu_details,
            ReadGroup::GpuRpm => self.gpu_details || self.system_details,
            ReadGroup::Kernel | ReadGroup::Board => self.system_details,
            _ => true,
        }
    }
}

/// What a reader finds when it looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub wanted: Wanted,
    /// The groups to read now, whatever their period says.
    pub nudged: Vec<ReadGroup>,
    /// Handed to the next [`Schedule::wait`], so nothing is missed between.
    pub edition: u64,
    pub is_stopped: bool,
}

#[derive(Debug)]
struct Plan {
    wanted: Wanted,
    /// Counts the changes.
    edition: u64,
    /// The edition in which each group was asked for last.
    nudges: BTreeMap<ReadGroup, u64>,
    is_stopped: bool,
}

/// What is read and how often, shared by the engine and the readers.
#[derive(Debug)]
pub struct Schedule {
    grid: Grid,
    plan: Mutex<Plan>,
    changed: Condvar,
}

impl Schedule {
    #[must_use]
    pub const fn new(wanted: Wanted, grid: Grid) -> Self {
        Self {
            grid,
            plan: Mutex::new(Plan {
                wanted,
                edition: 1,
                nudges: BTreeMap::new(),
                is_stopped: false,
            }),
            changed: Condvar::new(),
        }
    }

    /// The moments of every beat lie on it.
    #[must_use]
    pub const fn grid(&self) -> Grid {
        self.grid
    }

    /// Changes what is wanted; the readers wake only when something did
    /// change.
    pub fn change(&self, change: impl FnOnce(&mut Wanted)) {
        let mut plan = self.plan();
        let before = plan.wanted.clone();
        change(&mut plan.wanted);
        if plan.wanted != before {
            self.publish(plan);
        }
    }

    /// Has `group` read once more, now.
    pub fn nudge(&self, group: ReadGroup) {
        let mut plan = self.plan();
        let edition = plan.edition + 1;
        plan.nudges.insert(group, edition);
        self.publish(plan);
    }

    /// Ends every reader once it is done with what it reads now.
    pub fn stop(&self) {
        let mut plan = self.plan();
        plan.is_stopped = true;
        self.publish(plan);
    }

    /// What is wanted, and what was asked for since the edition `seen`.
    #[must_use]
    pub fn look(&self, seen: u64) -> Look {
        let plan = self.plan();
        Look {
            wanted: plan.wanted.clone(),
            nudged: plan
                .nudges
                .iter()
                .filter(|(_, asked)| **asked > seen)
                .map(|(group, _)| *group)
                .collect(),
            edition: plan.edition,
            is_stopped: plan.is_stopped,
        }
    }

    /// Waits until something differs from the edition `seen`, for `timeout`
    /// at most.
    pub fn wait(&self, seen: u64, timeout: Duration) {
        drop(
            self.changed
                .wait_timeout_while(self.plan(), timeout, |plan| plan.edition == seen),
        );
    }

    fn plan(&self) -> MutexGuard<'_, Plan> {
        self.plan.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, mut plan: MutexGuard<'_, Plan>) {
        plan.edition += 1;
        drop(plan);
        self.changed.notify_all();
    }
}

/// What a reader hands to the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    /// What there is to read, when that changed.
    Catalog(AdapterId, Catalog),
    Beat(Beat),
    /// The reader does better or worse than before.
    Status(ReaderStatus),
}

/// What one reader read in one beat. What takes a driver long follows the
/// rest in a second one.
#[derive(Debug, Clone, PartialEq)]
pub struct Beat {
    pub adapter: AdapterId,
    /// The moment everything of the beat was due, on the boot clock.
    pub due_ns: u64,
    /// When this reader reads again.
    pub next_ns: u64,
    pub readings: Vec<Readings>,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn schedule() -> Arc<Schedule> {
        let wanted = Wanted {
            interval_ms: 1_000,
            gpus: true,
            gpu_details: false,
            system_details: false,
            processes: Vec::new(),
        };
        Arc::new(Schedule::new(wanted, Grid::default()))
    }

    #[test]
    fn a_change_wakes_the_readers_and_the_same_again_does_not() {
        let schedule = schedule();
        let first = schedule.look(0);
        schedule.change(|wanted| wanted.interval_ms = 1_000);
        assert_eq!(schedule.look(first.edition).edition, first.edition);

        let reader = {
            let schedule = Arc::clone(&schedule);
            std::thread::spawn(move || {
                let started = Instant::now();
                schedule.wait(first.edition, LONG);
                (schedule.look(first.edition), started.elapsed())
            })
        };
        schedule.change(|wanted| wanted.gpu_details = true);
        let (seen, waited) = reader.join().unwrap();
        assert!(seen.wanted.wants(ReadGroup::Pcie) && seen.wanted.wants(ReadGroup::Cpu));
        assert!(!seen.wanted.wants(ReadGroup::Board), "nobody looks at it");
        assert!(waited < LONG);
        // What changed before the wait began is not waited for.
        let started = Instant::now();
        schedule.wait(first.edition, LONG);
        assert!(started.elapsed() < LONG);
    }

    #[test]
    fn a_nudge_is_seen_once_by_each_reader() {
        let schedule = schedule();
        let before = schedule.look(0).edition;
        schedule.nudge(ReadGroup::Process);
        let seen = schedule.look(before);
        assert_eq!(seen.nudged, [ReadGroup::Process]);
        assert_eq!(schedule.look(seen.edition).nudged, []);
        assert!(!seen.is_stopped);
        schedule.stop();
        assert!(schedule.look(seen.edition).is_stopped);
    }
}
