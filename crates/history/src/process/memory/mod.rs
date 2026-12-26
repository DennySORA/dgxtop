//! What each GPU process holds now, and in which color it is drawn (D-64).
//!
//! The processes that hold the most GPU memory get a color each, the one
//! their display name hashes to when they can, so a job keeps its color
//! ([`tracking`], D-65); the views draw their parts of the memory bars and
//! charts in it, and the process table names it.
//!
//! What the processes without a color hold is counted from the same table:
//! what its GPU lists hold in all less the tracked processes' part, so it
//! never is the time between the read of a GPU's total and the read of its
//! processes.
//!
//! An exited process keeps its color until it has not been listed for a day
//! or its place goes to a new process.

mod tracking;

use std::collections::BTreeMap;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::process_model::TrackedProcess;
use dgxtop_core::process_table::{ProcessRow, ProcessTable};

use self::tracking::{Listed, Tracking};

pub(crate) use self::tracking::preferred_color;

/// A process not listed for this long gives its place up.
const RETENTION_NS: u64 = 86_400 * NANOS_PER_SECOND;

/// See the module documentation.
#[derive(Debug, Default)]
pub(super) struct MemoryRecord {
    tracking: Tracking,
    held: BTreeMap<ProcessKey, Held>,
    /// What the newest table's lists hold in all.
    listed: Vec<(EntityId, u64)>,
    /// ... and beyond the tracked processes.
    other: Vec<(EntityId, u64)>,
}

/// A tracked process.
#[derive(Debug, Default)]
struct Held {
    name: String,
    /// What it holds in the newest table; empty when it is not listed there.
    current: Vec<(EntityId, u64)>,
}

impl MemoryRecord {
    /// Whether the GPUs' lists in `table` are others than the ones recorded
    /// last.
    pub(super) fn is_behind(&self, table: &ProcessTable) -> bool {
        self.listed != table.gpu_listed_bytes
    }

    pub(super) fn record(&mut self, table: &ProcessTable) {
        let rows = table.rows.iter().map(|row| (row, held_bytes(row)));
        let holders: Vec<(&ProcessRow, Vec<(EntityId, u64)>)> =
            rows.filter(|(_, bytes)| !bytes.is_empty()).collect();
        self.track(&holders, table.read_ns);
        for held in self.held.values_mut() {
            held.current.clear();
        }
        for (row, bytes) in holders {
            if self.tracking.color_of(&row.key).is_some() {
                let held = self.held.entry(row.key.clone()).or_default();
                held.name.clone_from(&row.name);
                held.current = bytes;
            }
        }
        self.listed.clone_from(&table.gpu_listed_bytes);
        self.other = self.beyond_the_tracked(&table.gpu_listed_bytes);
    }

    /// Gives the holders their places.
    fn track(&mut self, holders: &[(&ProcessRow, Vec<(EntityId, u64)>)], read_boot_ns: u64) {
        let listed: Vec<Listed<'_>> = holders
            .iter()
            .map(|(row, bytes)| Listed {
                key: &row.key,
                name: &row.name,
                bytes: total(bytes),
            })
            .collect();
        let mut lost = self.tracking.update(&listed, read_boot_ns);
        let day_ago = read_boot_ns.saturating_sub(RETENTION_NS);
        lost.extend(self.tracking.expire(day_ago));
        for key in lost {
            self.held.remove(&key);
        }
    }

    /// What each GPU's list holds less what the tracked processes hold of
    /// it.
    fn beyond_the_tracked(&self, listed: &[(EntityId, u64)]) -> Vec<(EntityId, u64)> {
        listed
            .iter()
            .map(|(gpu, bytes)| {
                let tracked = self
                    .held
                    .values()
                    .flat_map(|held| &held.current)
                    .filter(|(on, _)| on == gpu)
                    .fold(0_u64, |sum, (_, bytes)| sum.saturating_add(*bytes));
                (gpu.clone(), bytes.saturating_sub(tracked))
            })
            .collect()
    }

    /// What the GPU processes without a color hold on each GPU whose list
    /// the newest table carries, in GPU order.
    pub(super) fn other(&self) -> &[(EntityId, u64)] {
        &self.other
    }

    pub(super) fn color_of(&self, key: &ProcessKey) -> Option<u8> {
        self.tracking.color_of(key)
    }

    /// Every tracked process, in color order; of one color the listed one
    /// first.
    pub(super) fn tracked(&self) -> Vec<TrackedProcess> {
        let tracked = self.tracking.colors().filter_map(|(slot, key)| {
            let held = self.held.get(key)?;
            Some(TrackedProcess {
                slot,
                key: key.clone(),
                pid: key.pid.get(),
                name: held.name.clone(),
                current: held.current.clone(),
            })
        });
        let mut tracked: Vec<TrackedProcess> = tracked.collect();
        tracked.sort_by_cached_key(|process| {
            let is_gone = process.current.is_empty();
            (process.slot, is_gone, process.key.clone())
        });
        tracked
    }
}

/// The GPU memory above zero `row` is known to hold, per GPU.
fn held_bytes(row: &ProcessRow) -> Vec<(EntityId, u64)> {
    row.gpus
        .iter()
        .filter_map(|link| {
            let bytes = link.memory_bytes.filter(|bytes| *bytes > 0)?;
            Some((link.gpu.clone(), bytes))
        })
        .collect()
}

fn total(bytes: &[(EntityId, u64)]) -> u64 {
    bytes
        .iter()
        .fold(0, |sum, (_, bytes)| sum.saturating_add(*bytes))
}

#[cfg(test)]
mod tests;
