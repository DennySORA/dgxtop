//! What dgxtop knows at one moment: the parts of the host, the latest value
//! of every series and the processes.
//!
//! The state keeps one and brings it up to date with every beat; the
//! panels, the histories and the documents read it between two beats.

use std::collections::BTreeMap;
use std::ops::Deref;

use serde::Deserialize;

use crate::entity::Entity;
use crate::identity::{BootId, EntityId, HostId, PidNamespace, Series, SourceId};
use crate::metric::{Metric, Scalar};
use crate::process_table::ProcessTable;
use crate::reading::{AdapterId, Answer, Quality, Remark, SampleKind};

/// The machine and its boot, read once at the start: they cannot change
/// under a running process.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Host {
    pub id: HostId,
    pub boot: BootId,
    pub pid_namespace: PidNamespace,
    pub name: String,
    pub kernel: Option<String>,
    /// It is the host of a recording, and nothing about this one.
    #[serde(skip)]
    pub is_replay: bool,
}

/// The last value a series had, shown beside the reason it has none now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LastGood {
    pub value: Scalar,
    pub read_ns: u64,
}

/// How high something was until a moment, from where the piece before it
/// ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub until_ns: u64,
    pub level: f64,
}

/// The latest answer for one series and what there is to know about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub answer: Answer,
    /// Where it was read; of a value worked out from several, the first.
    pub source: SourceId,
    pub adapter: AdapterId,
    pub quality: Quality,
    pub kind: SampleKind,
    pub remark: Option<Remark>,
    /// Boot clock.
    pub read_ns: u64,
    /// What it tells is of the time since then: a rate or a mean since the
    /// reading before it, a level of its own moment alone.
    pub since_ns: u64,
    /// The same piece by piece, where it was looked at in between.
    pub pieces: Vec<Piece>,
    /// From then on nobody may take it for the present.
    pub stale_ns: u64,
    /// Of its source among those of the series: the lowest comes first.
    pub rank: u8,
    /// A better source of the series gives nothing.
    pub is_fallback: bool,
    /// While `answer` is a reason.
    pub last_good: Option<LastGood>,
}

impl Value {
    /// Whether it was read too long ago to tell the present.
    #[must_use]
    pub const fn is_stale(&self, now_ns: u64) -> bool {
        now_ns >= self.stale_ns
    }

    /// The number while it tells the present.
    #[must_use]
    pub fn current(&self, now_ns: u64) -> Option<Scalar> {
        self.answer.ok().filter(|_| !self.is_stale(now_ns))
    }

    /// The same as a level, to compare, add or draw.
    #[must_use]
    pub fn level(&self, now_ns: u64) -> Option<f64> {
        self.current(now_ns).map(Scalar::to_f64_lossy)
    }
}

/// One series and its latest value.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub series: Series,
    pub value: Value,
}

impl Deref for Entry {
    type Target = Value;

    fn deref(&self) -> &Value {
        &self.value
    }
}

impl Entry {
    fn place(&self) -> (&str, &str) {
        (self.series.entity.as_str(), self.series.scope.as_str())
    }
}

/// The latest value of every series, found by metric, entity and scope
/// without making a key.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Values {
    /// Per metric, by entity and scope.
    by_metric: Vec<Vec<Entry>>,
}

impl Values {
    /// Every entry of `metric`, by entity and scope.
    #[must_use]
    pub fn of(&self, metric: Metric) -> &[Entry] {
        self.by_metric
            .get(metric as usize)
            .map_or(&[], Vec::as_slice)
    }

    #[must_use]
    pub fn get(&self, metric: Metric, entity: &str, scope: &str) -> Option<&Entry> {
        let entries = self.of(metric);
        let place = entries
            .binary_search_by(|entry| entry.place().cmp(&(entity, scope)))
            .ok()?;
        entries.get(place)
    }

    /// The entries of `metric` of one entity, by scope.
    #[must_use]
    pub fn of_entity(&self, metric: Metric, entity: &str) -> &[Entry] {
        let entries = self.of(metric);
        let start = entries.partition_point(|entry| entry.place().0 < entity);
        let length = entries.get(start..).map_or(0, |rest| {
            rest.partition_point(|entry| entry.place().0 == entity)
        });
        entries.get(start..start + length).unwrap_or(&[])
    }

    /// Every entry, by metric, entity and scope.
    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.by_metric.iter().flatten()
    }

    /// The entry of `series`, made by `first` when there is none yet.
    pub fn entry_or_insert_with(
        &mut self,
        series: &Series,
        first: impl FnOnce() -> Value,
    ) -> &mut Value {
        let metric = series.metric as usize;
        if self.by_metric.len() <= metric {
            self.by_metric.resize_with(Metric::ALL.len(), Vec::new);
        }
        let entries = &mut self.by_metric[metric];
        let wanted = (series.entity.as_str(), series.scope.as_str());
        let place = match entries.binary_search_by(|entry| entry.place().cmp(&wanted)) {
            Ok(place) => place,
            Err(place) => {
                entries.insert(
                    place,
                    Entry {
                        series: series.clone(),
                        value: first(),
                    },
                );
                place
            }
        };
        &mut entries[place].value
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Entry) -> bool) {
        for entries in &mut self.by_metric {
            entries.retain(&mut keep);
        }
    }
}

/// What dgxtop knows at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub host: Host,
    /// Counts the beats that changed something.
    pub revision: u64,
    /// The interval everything is read at.
    pub interval_ms: u32,
    pub entities: BTreeMap<EntityId, Entity>,
    pub values: Values,
    pub processes: ProcessTable,
}

impl Snapshot {
    /// Nothing read yet.
    #[must_use]
    pub fn empty(host: Host, interval_ms: u32) -> Self {
        Self {
            host,
            revision: 0,
            interval_ms,
            entities: BTreeMap::new(),
            values: Values::default(),
            processes: ProcessTable::default(),
        }
    }

    #[must_use]
    pub fn entity(&self, id: &EntityId) -> Option<&Entity> {
        self.entities.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::Missing;
    use crate::testing::measured;

    #[test]
    fn values_are_found_by_metric_entity_and_scope() {
        let mut values = Values::default();
        for (entity, scope) in [("b", "2"), ("a", "1"), ("b", "1"), ("c", "1")] {
            let series = Series::new(Metric::DiskAwait, entity, scope);
            values.entry_or_insert_with(&series, || measured(1.0, 5));
        }
        let places: Vec<(&str, &str)> = values
            .of(Metric::DiskAwait)
            .iter()
            .map(Entry::place)
            .collect();
        assert_eq!(places, [("a", "1"), ("b", "1"), ("b", "2"), ("c", "1")]);
        assert_eq!(values.of_entity(Metric::DiskAwait, "b").len(), 2);
        assert_eq!(values.of_entity(Metric::DiskAwait, "bb").len(), 0);
        assert_eq!(values.of(Metric::FsTotal).len(), 0);
        assert!(values.get(Metric::DiskAwait, "b", "2").is_some());
        assert!(values.get(Metric::DiskAwait, "b", "3").is_none());

        let known = Series::new(Metric::DiskAwait, "a", "1");
        let kept = values.entry_or_insert_with(&known, || measured(9.0, 9));
        assert_eq!(kept.answer, Ok(Scalar::Real(1.0)));
        values.retain(|entry| entry.series.entity.as_str() == "a");
        assert_eq!(values.iter().count(), 1);
    }

    #[test]
    fn a_value_tells_the_present_until_it_is_stale() {
        let mut value = measured(4.0, 10);
        value.stale_ns = 20;
        assert_eq!(value.level(19), Some(4.0));
        assert_eq!(value.level(20), None);
        value.answer = Err(Missing::TimedOut);
        assert_eq!(value.current(11), None);
    }
}
