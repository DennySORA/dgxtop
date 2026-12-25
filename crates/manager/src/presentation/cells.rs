//! What is known of a series, as the cell or the trend a panel draws.
//!
//! A cell has a value only while a source gives one that tells the present;
//! in every other state it says why, and never shows 0 for it.

use dgxtop_core::clock::ns_to_ms;
use dgxtop_core::entity::EntityKind;
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::num::sum_present;
use dgxtop_core::reading::Missing;
use dgxtop_core::snapshot::{Entry, LastGood, Snapshot};
use dgxtop_core::view::{CellState, LastGoodView, MetricCell, Trend};
use dgxtop_state::Trends;

use super::labels::label_text;

/// Points [`Cells::recent_rate`] looks back.
const RECENT_POINTS: usize = 60;

/// What is known at one moment, as the panels show it.
#[derive(Clone, Copy)]
pub(crate) struct Cells<'a> {
    pub(crate) snapshot: &'a Snapshot,
    pub(crate) trends: &'a Trends,
    pub(crate) now_ns: u64,
}

impl<'a> Cells<'a> {
    /// `metric` of `entity`, in the first of the scopes it has it in: most
    /// have one.
    pub(crate) fn cell(&self, metric: Metric, entity: &str) -> MetricCell {
        self.cell_or_nothing(metric, self.entry(metric, entity))
    }

    pub(crate) fn cell_in(&self, metric: Metric, entity: &str, scope: &str) -> MetricCell {
        self.cell_or_nothing(metric, self.snapshot.values.get(metric, entity, scope))
    }

    pub(crate) fn cell_or_nothing(&self, metric: Metric, entry: Option<&Entry>) -> MetricCell {
        entry.map_or_else(|| nothing(metric.unit()), |entry| self.cell_of(entry))
    }

    pub(crate) fn cell_of(&self, entry: &Entry) -> MetricCell {
        let current = entry.current(self.now_ns);
        let state = match entry.answer {
            Err(why) => state_without_value(why),
            Ok(_) if current.is_none() => CellState::Stale,
            Ok(_) if entry.is_fallback => CellState::Degraded,
            Ok(_) => CellState::Ok,
        };
        let last = entry.answer.ok().map(|value| LastGood {
            value,
            read_ns: entry.read_ns,
        });
        let last_good = last.or(entry.last_good).filter(|_| current.is_none());
        MetricCell {
            value: current,
            unit: entry.series.metric.unit(),
            state,
            last_good: last_good.map(|last| LastGoodView {
                value: last.value,
                age_ms: ns_to_ms(self.now_ns.saturating_sub(last.read_ns)),
            }),
        }
    }

    pub(crate) fn entry(&self, metric: Metric, entity: &str) -> Option<&'a Entry> {
        self.snapshot.values.of_entity(metric, entity).first()
    }

    /// What is told of `metric` of each entity of `kind`, by the name of the
    /// entity.
    pub(crate) fn each(&self, kind: EntityKind, metric: Metric) -> Vec<(String, &'a Entry)> {
        let entities = self.snapshot.entities.values();
        let of_kind = entities.filter(|entity| entity.kind == kind);
        let told = of_kind.filter_map(|entity| {
            let entry = self.entry(metric, entity.id.as_str())?;
            Some((label_text(&entity.name), entry))
        });
        let mut told: Vec<(String, &Entry)> = told.collect();
        told.sort_by(|(left, _), (right, _)| natural(left).cmp(&natural(right)));
        told
    }

    /// Whether anything is known of one of `metrics` of `entity`.
    pub(crate) fn has_any(&self, metrics: &[Metric], entity: &str) -> bool {
        metrics
            .iter()
            .any(|metric| self.entry(*metric, entity).is_some())
    }

    /// The latest `width` points of `metric` of `entity`.
    pub(crate) fn trend(&self, metric: Metric, entity: &str, width: usize) -> Trend {
        self.entry(metric, entity)
            .map_or_else(Trend::default, |entry| {
                self.trends.trend(&entry.series, width)
            })
    }

    /// How busy a device was lately: the mean of what `rates` add up to over
    /// the latest points, or now where none is kept. A place in a list that
    /// follows it changes with the work, not with every reading.
    pub(crate) fn recent_rate(&self, rates: [Metric; 2], entity: &str) -> Option<f64> {
        sum_present(rates.map(|metric| {
            mean(&self.trend(metric, entity, RECENT_POINTS).points)
                .or_else(|| self.entry(metric, entity)?.level(self.now_ns))
        }))
    }
}

/// The cell of a series nothing tells.
pub(crate) const fn nothing(unit: Unit) -> MetricCell {
    MetricCell::missing(unit, CellState::Unavailable)
}

/// What `value` works out of `parts`: a second choice where one of them is.
/// Without one of them there is nothing.
pub(crate) fn worked_out(
    unit: Unit,
    parts: &[&MetricCell],
    value: impl FnOnce() -> Option<Scalar>,
) -> MetricCell {
    if let Some(missing) = parts.iter().find(|part| part.value_f64().is_none()) {
        return MetricCell::missing(unit, missing.state);
    }
    let Some(value) = value() else {
        return nothing(unit);
    };
    let is_every = |state: CellState| parts.iter().all(|part| part.state == state);
    MetricCell {
        value: Some(value),
        unit,
        state: if is_every(CellState::Ok) {
            CellState::Ok
        } else {
            CellState::Degraded
        },
        last_good: None,
    }
}

const fn state_without_value(why: Missing) -> CellState {
    match why {
        Missing::Unsupported => CellState::Unsupported,
        Missing::PermissionDenied => CellState::PermissionDenied,
        Missing::TimedOut | Missing::Failed | Missing::Removed => CellState::ReadFailed,
        Missing::Warmup | Missing::CounterReset => CellState::Warmup,
        _ => CellState::Unavailable,
    }
}

/// `fan 2` before `fan 10`.
fn natural(name: &str) -> (&str, u64) {
    let number = name.rsplit_once(' ');
    let number = number.and_then(|(kind, number)| Some((kind, number.parse().ok()?)));
    number.unwrap_or((name, 0))
}

/// Mean of the points that hold a value.
fn mean(points: &[Option<f64>]) -> Option<f64> {
    let (count, sum) = points
        .iter()
        .flatten()
        .fold((0_u32, 0.0), |(count, sum), value| (count + 1, sum + value));
    (count > 0).then(|| sum / f64::from(count))
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{MEMORY, SCOPE_SYSTEM};
    use dgxtop_core::snapshot::Value;
    use dgxtop_core::testing::{measured, missing, put, snapshot};

    use super::*;

    const NOW: u64 = 100_000_000_000;

    fn cell(value: Value) -> MetricCell {
        let mut snapshot = snapshot();
        put(
            &mut snapshot,
            Metric::MemoryUsed,
            MEMORY,
            SCOPE_SYSTEM,
            value,
        );
        let cells = Cells {
            snapshot: &snapshot,
            trends: &Trends::default(),
            now_ns: NOW,
        };
        let cell = cells.cell(Metric::MemoryUsed, MEMORY);
        assert_eq!(
            cell,
            cells.cell_in(Metric::MemoryUsed, MEMORY, SCOPE_SYSTEM)
        );
        cell
    }

    #[test]
    fn a_value_is_the_present_one() {
        let now = cell(measured(0.0, NOW - 2_500_000_000));
        assert_eq!(now.state, CellState::Ok);
        assert_eq!(now.value_f64(), Some(0.0), "a true zero is a value");
        assert_eq!(now.unit, Unit::Bytes);
        assert_eq!(now.last_good, None);
    }

    /// A reader that hangs delivers nothing, so the value it gave last would
    /// stand there with an ever higher age.
    #[test]
    fn a_value_past_its_time_is_the_last_one_and_no_longer_the_present() {
        let old = cell(Value {
            stale_ns: NOW,
            ..measured(5.0, NOW - 3_000_000_000)
        });
        assert_eq!((old.value, old.state), (None, CellState::Stale));
        let last = LastGoodView {
            value: Scalar::Real(5.0),
            age_ms: 3_000,
        };
        assert_eq!(old.last_good, Some(last));
    }

    #[test]
    fn without_a_value_the_cell_says_why() {
        for (why, state) in [
            (Missing::Unsupported, CellState::Unsupported),
            (Missing::PermissionDenied, CellState::PermissionDenied),
            (Missing::TimedOut, CellState::ReadFailed),
            (Missing::Failed, CellState::ReadFailed),
            (Missing::Removed, CellState::ReadFailed),
            (Missing::Warmup, CellState::Warmup),
            (Missing::CounterReset, CellState::Warmup),
            (Missing::NoCompletedIo, CellState::Unavailable),
            (Missing::UnitUnverified, CellState::Unavailable),
        ] {
            let cell = cell(missing(why, NOW));
            assert_eq!((cell.value, cell.state), (None, state), "{why:?}");
        }
        let before = LastGood {
            value: Scalar::Real(7.0),
            read_ns: NOW - 1_000_000_000,
        };
        let failed = cell(Value {
            last_good: Some(before),
            ..missing(Missing::Failed, NOW)
        });
        assert_eq!(failed.last_good.map(|last| last.age_ms), Some(1_000));
    }

    #[test]
    fn the_value_of_a_second_best_source_says_so() {
        let fallback = cell(Value {
            is_fallback: true,
            ..measured(1.0, NOW)
        });
        assert_eq!(fallback.state, CellState::Degraded);
        assert_eq!(fallback.value_f64(), Some(1.0));
    }

    /// What is worked out is no surer than what it comes from.
    #[test]
    fn a_figure_is_as_good_as_the_worst_of_its_parts() {
        let sure = cell(measured(2.0, NOW));
        let guess = MetricCell {
            state: CellState::Degraded,
            ..sure
        };
        let sum = || Some(Scalar::Real(4.0));
        let both = worked_out(Unit::Bytes, &[&sure, &guess], sum);
        assert_eq!(both.value_f64(), Some(4.0));
        assert_eq!(both.state, CellState::Degraded);
        let one = worked_out(Unit::Bytes, &[&sure], sum);
        assert_eq!(one.state, CellState::Ok);

        let warming = cell(missing(Missing::Warmup, NOW));
        let none = worked_out(Unit::Bytes, &[&sure, &warming], sum);
        assert_eq!((none.value, none.state), (None, CellState::Warmup));
        let nothing = worked_out(Unit::Bytes, &[&sure], || None);
        assert_eq!(
            (nothing.value, nothing.state),
            (None, CellState::Unavailable)
        );
    }

    #[test]
    fn a_mean_leaves_gaps_out() {
        assert_eq!(mean(&[Some(1.0), None, Some(3.0)]), Some(2.0));
        assert_eq!(mean(&[None]), None);
    }
}
