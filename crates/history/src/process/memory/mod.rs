//! What each GPU process holds over time (D-64), from the process tables.
//!
//! The processes that hold the most GPU memory get a color each, the one
//! their display name hashes to when they can, so a job keeps its color
//! ([`tracking`], D-65); the views draw their parts of the memory bars and
//! charts in it, and the process table names it. For every tracked process
//! the record holds what it held on each GPU: a table's values hold until
//! the next table, at most until they are stale, so a stalled read never
//! stretches a value. The time process lists were known is kept
//! beside them: it is the time base of a process's part of a chart, in which
//! a time it was not listed counts as 0.
//!
//! What the processes without a color hold now is counted from the same
//! table: what its GPU lists hold in all less the tracked processes' part,
//! so it never is the time between the read of a GPU's total and the read of
//! its processes.
//!
//! It is recorded while dgxtop runs, for at most
//! [`tracking::MAX_TRACKED_PROCESSES`] processes. An exited process keeps its
//! record until it has not been listed for a day or its place goes to a new
//! process; a process that loses its place takes its record with it, and its
//! memory then counts among the other processes.

mod tracking;

use std::collections::{BTreeMap, BTreeSet};

use dgxtop_compression::BarSeries;
use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_model::TrackedProcess;
use dgxtop_core::process_table::{ProcessRow, ProcessTable};
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::HistoryPart;

use self::tracking::{Listed, Tracking};
use crate::clock::Now;
use crate::held::HeldSeries;

/// A process not listed for this long gives its place and record up.
const RETENTION_NS: u64 = 86_400 * NANOS_PER_SECOND;

/// See the module documentation.
#[derive(Debug)]
pub(super) struct MemoryRecord {
    /// Local time's offset from UTC: the bars follow the local clock.
    shift_ns: i64,
    tracking: Tracking,
    held: BTreeMap<ProcessKey, Held>,
    /// Holds a value while the process lists are known.
    listing: HeldSeries,
    /// What the newest table's lists hold in all.
    listed: Vec<(EntityId, u64)>,
    /// ... and beyond the tracked processes.
    other: Vec<(EntityId, u64)>,
}

/// What a tracked process held.
#[derive(Debug, Default)]
struct Held {
    name: String,
    on: BTreeMap<EntityId, HeldSeries>,
    /// In the newest table; empty when it is not listed there.
    current: Vec<(EntityId, u64)>,
}

impl MemoryRecord {
    pub(super) fn new(shift_ns: i64) -> Self {
        Self {
            shift_ns,
            tracking: Tracking::default(),
            held: BTreeMap::new(),
            listing: HeldSeries::new(BarSeries::new(shift_ns)),
            listed: Vec::new(),
            other: Vec::new(),
        }
    }

    /// Whether the GPUs' lists in `table` are others than the ones recorded
    /// last.
    pub(super) fn is_behind(&self, table: &ProcessTable) -> bool {
        self.listed != table.gpu_listed_bytes
    }

    /// Takes a new `table`, whose values hold until `until_ns` (boot clock).
    pub(super) fn record(&mut self, table: &ProcessTable, until_ns: u64, now: Now) {
        let at = now.utc_of(table.read_ns);
        let until = now.utc_of(until_ns);
        let holders: Vec<(&ProcessRow, Vec<(EntityId, u64)>)> = table
            .rows
            .iter()
            .map(|row| (row, held_bytes(row)))
            .filter(|(_, bytes)| !bytes.is_empty())
            .collect();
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
        for held in self.held.values_mut() {
            held.read(at, until, self.shift_ns);
        }
        self.listing.read(at, Some((1.0, until)));
        self.listed.clone_from(&table.gpu_listed_bytes);
        self.other = self.beyond_the_tracked(&table.gpu_listed_bytes);
    }

    /// Gives the holders their places; the records of the processes that
    /// lost theirs go.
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

    /// Lets go what lies after `utc_ns`: the clock was set back to it.
    pub(super) fn forget_after(&mut self, utc_ns: i64) {
        self.listing.forget_after(utc_ns);
        for series in self.held.values_mut().flat_map(|held| held.on.values_mut()) {
            series.forget_after(utc_ns);
        }
    }

    /// What the GPU processes without a color hold on each GPU whose list
    /// the newest table carries, in GPU order.
    pub(super) fn other(&self) -> &[(EntityId, u64)] {
        &self.other
    }

    /// Every tracked process, in color order; of one color the listed one
    /// first.
    pub(super) fn tracked(&self) -> Vec<TrackedProcess> {
        self.by_color()
            .into_iter()
            .map(|(slot, key, held)| TrackedProcess {
                slot,
                key: key.clone(),
                pid: key.pid.get(),
                name: held.name.clone(),
                current: held.current.clone(),
            })
            .collect()
    }

    fn by_color(&self) -> Vec<(u8, &ProcessKey, &Held)> {
        let mut tracked: Vec<(u8, &ProcessKey, &Held)> = self
            .tracking
            .colors()
            .filter_map(|(color, key)| Some((color, key, self.held.get(key)?)))
            .collect();
        tracked.sort_by_key(|(color, key, held)| (*color, held.current.is_empty(), *key));
        tracked
    }

    /// Each tracked process's part of a chart of `gpus` in each bar of
    /// `tier` in `window`: what it held over the time process lists were
    /// known in it, so the parts of all processes add up to what they held
    /// together; `None` where none was known. In color order, without the
    /// processes that held nothing there.
    pub(super) fn parts(
        &self,
        gpus: &BTreeSet<EntityId>,
        tier: Tier,
        window: (i64, i64),
        now: Now,
    ) -> Vec<HistoryPart> {
        let column = |start: i64| {
            let bars = start.saturating_sub(window.0) / tier.step_i64();
            usize::try_from(bars).unwrap_or(usize::MAX)
        };
        let mut listed_ns = vec![0; column(window.1)];
        for bar in self.listing.window(tier, window, now.utc_ns) {
            if let Some(ns) = listed_ns.get_mut(column(bar.start_utc_ns)) {
                *ns = bar.covered_ns;
            }
        }
        let part_of = |(slot, _, held): (u8, &ProcessKey, &Held)| {
            let mut integrals = vec![0.0; listed_ns.len()];
            for (_, series) in held.on.iter().filter(|(gpu, _)| gpus.contains(gpu)) {
                for bar in series.window(tier, window, now.utc_ns) {
                    if let Some(sum) = integrals.get_mut(column(bar.start_utc_ns)) {
                        *sum += bar.weighted_sum;
                    }
                }
            }
            let is_drawn = integrals.iter().any(|integral| *integral > 0.0);
            is_drawn.then(|| HistoryPart {
                slot,
                means: listed_ns
                    .iter()
                    .zip(integrals)
                    .map(|(ns, integral)| (*ns > 0).then(|| integral / ns.to_f64_lossy()))
                    .collect(),
            })
        };
        self.by_color().into_iter().filter_map(part_of).collect()
    }
}

impl Held {
    /// Records what the newest table, read at `at`, says it holds until
    /// `until`: nothing where it is not listed.
    fn read(&mut self, at: i64, until: i64, shift_ns: i64) {
        for (gpu, _) in &self.current {
            if !self.on.contains_key(gpu) {
                let series = HeldSeries::new(BarSeries::new(shift_ns));
                self.on.insert(gpu.clone(), series);
            }
        }
        for (gpu, series) in &mut self.on {
            let bytes = self.current.iter().find(|(on, _)| on == gpu);
            series.read(at, bytes.map(|(_, bytes)| (bytes.to_f64_lossy(), until)));
        }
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
