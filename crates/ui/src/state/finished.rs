//! The runs that finished while the screen was there: each has its turn on it
//! once, one after another.

use std::collections::{BTreeSet, VecDeque};
use std::time::Duration;

use dgxtop_core::identity::ProcessKey;
use dgxtop_core::view::FinishedRun;

/// How long each stands on the screen.
const TURN: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Default)]
pub(crate) struct FinishedRuns {
    /// The ones known; `None` before the first readings, whose runs finished
    /// before the screen was there.
    known: Option<BTreeSet<ProcessKey>>,
    /// The one whose turn it is, then those that wait for theirs.
    queue: VecDeque<FinishedRun>,
    /// How many had their turn, and when the one that has it now is done.
    turns: u64,
    until: Duration,
}

/// A run that has its turn.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Told<'a> {
    pub run: &'a FinishedRun,
    /// Which turn it is; no other run has the same.
    pub turn: u64,
    /// How many wait for theirs.
    pub waiting: usize,
}

impl FinishedRuns {
    /// Takes over the runs that new readings call finished.
    pub(crate) fn follow(&mut self, finished: &[FinishedRun], now: Duration) {
        let first = self.known.is_none();
        let known = self.known.get_or_insert_default();
        let idle = self.queue.is_empty();
        for run in finished {
            if known.insert(run.key.clone()) && !first {
                self.queue.push_back(run.clone());
            }
        }
        if idle {
            self.until = now + TURN;
        }
    }

    pub(crate) fn told(&self) -> Option<Told<'_>> {
        self.queue.front().map(|run| Told {
            run,
            turn: self.turns,
            waiting: self.queue.len() - 1,
        })
    }

    /// Ends the turn of `run`, if it has it.
    pub(crate) fn close(&mut self, run: &ProcessKey, now: Duration) {
        if self.queue.front().is_some_and(|told| told.key == *run) {
            self.next(now);
        }
    }

    /// Ends a turn that lasted its time; whether there was one.
    pub(crate) fn expire(&mut self, now: Duration) -> bool {
        let done = !self.queue.is_empty() && self.until <= now;
        if done {
            self.next(now);
        }
        done
    }

    fn next(&mut self, now: Duration) {
        self.queue.pop_front();
        self.turns += 1;
        self.until = now + TURN;
    }
}
