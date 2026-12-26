//! # dgxtop-state
//!
//! What dgxtop knows now (D-79): the latest value of every series, the
//! process table and the short trends, in memory and gone with the process.
//!
//! The adapters' readings come in ([`State::apply`]); a counter becomes a
//! rate against the reading before it, and of several sources of one series
//! the best is shown. Once a beat [`State::settle`] works out what follows
//! from several adapters together, and the [`Snapshot`] is whole again.

#![forbid(unsafe_code)]

mod sources;
mod trends;

use std::collections::{BTreeMap, BTreeSet};

use dgxtop_collectors::processes::{self, Clock, CpuTimes, GpuList};
use dgxtop_collectors::together;
use dgxtop_core::clock::Grid;
use dgxtop_core::entity::{Entity, EntityKind, HOST, attributes};
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::Metric;
use dgxtop_core::process_table::ProcessRow;
use dgxtop_core::reading::{AdapterId, Catalog, GpuProcessList, ProcessFacts, ReadGroup, Readings};
use dgxtop_core::snapshot::{Entry, Host, Snapshot, Values};

use crate::sources::KnownSource;
pub use crate::trends::{TREND_BEATS, Trends};

/// What dgxtop knows now, and what it needs to understand the next reading.
#[derive(Debug)]
pub struct State {
    snapshot: Snapshot,
    catalogs: BTreeMap<AdapterId, Known>,
    listed: Listed,
    /// The beats lie on it.
    grid: Grid,
    trends: Trends,
}

/// What an adapter reads, by the places its readings name.
#[derive(Debug, Default)]
struct Known {
    entities: Vec<Entity>,
    sources: Vec<KnownSource>,
    /// The groups read since its catalog came.
    read: BTreeSet<ReadGroup>,
}

/// The processes as they were read last, and the GPUs' lists they are
/// joined with.
#[derive(Debug, Default)]
struct Listed {
    rows: Vec<ProcessRow>,
    read_ns: u64,
    times: CpuTimes,
    on_gpus: BTreeMap<EntityId, GpuList>,
    /// Since the table was made.
    is_new: bool,
}

impl Known {
    fn source(&mut self, place: u32) -> Option<&mut KnownSource> {
        self.sources.get_mut(usize::try_from(place).ok()?)
    }
}

impl State {
    /// Nothing read yet of `host`, whose adapters are read every
    /// `interval_ms` at the moments of `grid`.
    #[must_use]
    pub fn new(host: Host, interval_ms: u32, grid: Grid) -> Self {
        Self {
            snapshot: Snapshot::empty(host, interval_ms),
            catalogs: BTreeMap::new(),
            listed: Listed::default(),
            grid,
            trends: Trends::new(grid, interval_ms),
        }
    }

    #[must_use]
    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    #[must_use]
    pub const fn trends(&self) -> &Trends {
        &self.trends
    }

    /// Whether `adapter` told everything it can of the host as it is now: a
    /// counter was read twice, and so were the processes.
    #[must_use]
    pub fn is_complete(&self, adapter: AdapterId) -> bool {
        let has_told = self.catalogs.get(&adapter).is_some_and(|known| {
            let mut sources = known.sources.iter();
            sources.all(|source| source.has_told(&known.read))
        });
        let counts_ticks = clock(&self.snapshot).ticks_per_second.is_some();
        let mut rows = self.snapshot.processes.rows.iter();
        has_told && (!counts_ticks || rows.all(|row| row.cpu_percent.is_some()))
    }

    /// Everything is read every `interval_ms` from now on. The trends begin
    /// again: their steps are parts of it.
    pub fn set_interval(&mut self, interval_ms: u32) {
        if self.snapshot.interval_ms != interval_ms {
            self.snapshot.interval_ms = interval_ms;
            self.trends = Trends::new(self.grid, interval_ms);
        }
    }

    /// Takes what `adapter` can read now. A source it had before goes on
    /// where it was; what is gone takes its values with it.
    pub fn set_catalog(&mut self, adapter: AdapterId, catalog: Catalog) {
        let known = self.catalogs.entry(adapter).or_default();
        known.sources = sources::carried_over(&mut known.sources, catalog.sources);
        known.entities = catalog.entities;
        known.read.clear();
        let told: BTreeSet<_> = known.sources.iter().map(KnownSource::place).collect();
        self.snapshot.values.retain(|entry| {
            entry.adapter != adapter || told.contains(&(&entry.source, &entry.series))
        });
        sources::rank(
            self.catalogs
                .values_mut()
                .flat_map(|known| &mut known.sources),
        );
        self.gather_entities();
    }

    /// The parts every adapter found. One that several found is described
    /// by the first, and has the attributes of all of them.
    fn gather_entities(&mut self) {
        let mut entities: BTreeMap<EntityId, Entity> = BTreeMap::new();
        for found in self.catalogs.values().flat_map(|known| &known.entities) {
            let Some(entity) = entities.get_mut(&found.id) else {
                entities.insert(found.id.clone(), found.clone());
                continue;
            };
            for (key, value) in &found.attributes {
                let attribute = entity.attributes.entry(key.clone());
                attribute.or_insert_with(|| value.clone());
            }
        }
        let listed = self.listed.on_gpus.len();
        self.listed
            .on_gpus
            .retain(|gpu, _| entities.contains_key(gpu));
        self.listed.is_new |= listed != self.listed.on_gpus.len();
        self.snapshot.entities = entities;
    }

    /// Takes what `adapter` read. A reading that names no source of its
    /// catalog is of an earlier one.
    pub fn apply(&mut self, adapter: AdapterId, readings: Readings) {
        let Some(known) = self.catalogs.get_mut(&adapter) else {
            return;
        };
        known.read.insert(readings.group);
        let at_ns = readings.at_ns;
        let interval_ms = self.snapshot.interval_ms;
        let stale_ns = readings.group.stale_ns(at_ns, interval_ms);
        let window_ns = stale_ns - at_ns;
        for moment in readings.earlier {
            for reading in moment.values {
                if let Some(source) = known.source(reading.source) {
                    source.look(reading.sample, moment.at_ns, window_ns);
                }
            }
        }
        for reading in readings.values {
            if let Some(source) = known.source(reading.source) {
                let answer = source.answer(reading.sample, at_ns, window_ns);
                source.tell(&mut self.snapshot.values, adapter, answer, at_ns, stale_ns);
            }
        }
        match readings.group {
            ReadGroup::Process => self.take_processes(readings.processes, at_ns, window_ns),
            ReadGroup::GpuProcess => self.take_lists(readings.gpu_lists, at_ns),
            _ => {}
        }
    }

    fn take_processes(&mut self, facts: Vec<ProcessFacts>, at_ns: u64, window_ns: u64) {
        let clock = clock(&self.snapshot);
        let (rows, times) = processes::rows(clock, facts, at_ns, &self.listed.times, window_ns);
        self.listed.rows = rows;
        self.listed.times = times;
        self.listed.read_ns = at_ns;
        self.listed.is_new = true;
    }

    /// A list the driver did not give leaves the one before it standing
    /// until that is too old.
    fn take_lists(&mut self, lists: Vec<GpuProcessList>, at_ns: u64) {
        for list in lists {
            if let Ok(processes) = list.processes {
                let list_now = GpuList { processes, at_ns };
                self.listed.on_gpus.insert(list.gpu, list_now);
                self.listed.is_new = true;
            }
        }
    }

    /// Makes the snapshot whole after the readings of a beat.
    pub fn settle(&mut self, now_ns: u64) {
        self.join_processes(now_ns);
        self.work_out(now_ns);
        self.trends.record(&self.snapshot, now_ns);
        self.snapshot.revision += 1;
    }

    fn join_processes(&mut self, now_ns: u64) {
        let listed = &mut self.listed;
        let interval_ms = self.snapshot.interval_ms;
        let lists = listed.on_gpus.len();
        listed
            .on_gpus
            .retain(|_, list| now_ns < ReadGroup::GpuProcess.stale_ns(list.at_ns, interval_ms));
        if !listed.is_new && lists == listed.on_gpus.len() {
            return;
        }
        listed.is_new = false;
        let clock = clock(&self.snapshot);
        let rows = listed.rows.clone();
        let table = processes::table(clock, rows, listed.read_ns, &listed.on_gpus);
        self.snapshot.processes = table;
    }

    /// The figures that come from several sensors together.
    fn work_out(&mut self, now_ns: u64) {
        let Snapshot {
            values, entities, ..
        } = &mut self.snapshot;
        for package in packages(values, Metric::CpuPowerCluster) {
            show(values, together::cluster_power(values, &package, now_ns));
        }
        for package in packages(values, Metric::CpuTemperatureCluster) {
            let hottest = together::cluster_temperature(values, &package, now_ns);
            show(values, hottest);
        }
        let gpus = entities
            .values()
            .filter(|part| part.kind == EntityKind::Gpu);
        let gpus = gpus.map(|gpu| &gpu.id);
        show(values, together::total_power(values, gpus, now_ns));
    }
}

/// The CPU packages with values of `metric`.
fn packages(values: &Values, metric: Metric) -> BTreeSet<EntityId> {
    let entries = values.of(metric).iter();
    entries.map(|entry| entry.series.entity.clone()).collect()
}

fn show(values: &mut Values, entry: Option<Entry>) {
    if let Some(entry) = entry {
        sources::show(values, &entry.series, entry.value);
    }
}

fn clock(snapshot: &Snapshot) -> Clock<'_> {
    let host = snapshot.entity(&HOST.into());
    Clock {
        host: &snapshot.host,
        ticks_per_second: host.and_then(|host| host.number(attributes::CLK_TCK)),
    }
}

#[cfg(test)]
mod tests;
