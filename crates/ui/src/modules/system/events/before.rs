//! The machine in the minutes before a trouble: each figure that can tell of
//! the cause, on one clock.

use dgxtop_core::event::figures::{Kept, Record};
use dgxtop_core::event::span_words;
use dgxtop_core::metric::Metric;

use crate::modules::history::axis::{Tick, ticks_between};
use crate::modules::system::flow::Part;
use crate::modules::system::recorded::{Recorded, Shown, combine};
use crate::modules::system::strips::{Columns, Group};
use crate::theme::ThemePalette;

/// What is told of the record; the rest is in what `y` copies.
const TELLING: [Metric; 18] = [
    Metric::HostPowerTotal,
    Metric::CpuPowerPackage,
    Metric::GpuPowerPeak,
    Metric::GpuPowerJump,
    Metric::GpuPowerDraw,
    Metric::CpuPowerLimit,
    Metric::GpuPowerLimit,
    Metric::BoardVoltage,
    Metric::CpuUtilizationTotal,
    Metric::GpuUtilizationCompute,
    Metric::GpuClockGraphics,
    Metric::CpuTemperaturePackage,
    Metric::SocTemperature,
    Metric::GpuTemperature,
    Metric::BoardTemperature,
    Metric::DiskTemperature,
    Metric::MemoryAvailable,
    Metric::GpuMemoryFbUsed,
];

/// The figures of `record` under the titles of what they are of, in panels
/// of so many `columns`, and what of them held.
pub(super) fn parts(
    record: &Record,
    columns: u16,
    theme: &ThemePalette,
) -> (Vec<Part>, Option<Part>) {
    let count = usize::from(Columns::SYSTEM.plot(columns)) * 2;
    let values = |place: usize| -> Vec<(i64, f64)> {
        let rows = record.rows.iter();
        let values = rows.filter_map(|(at_ms, row)| {
            Some((*at_ms, f64::from(row.get(place).copied().flatten()?)))
        });
        values.collect()
    };
    let kept = |place: usize| record.columns.get(place).map_or(Kept::Last, |it| it.kept);
    let shown = Shown {
        bars: &|place| even(&values(place), count, kept(place)),
        now: &|place| values(place).last().map(|(_, value)| *value),
    };
    let recorded = Recorded::of(record, |metric| TELLING.contains(&metric), shown, theme);
    let time = format!("the {} before", span(record));
    let groups = recorded.groups().into_iter().map(|group| {
        Part::Charts(Group {
            fact: vec![theme.aside(time.clone())],
            ..group
        })
    });
    (groups.collect(), recorded.held().map(Part::Facts))
}

/// `5 min` of a record whose first moment is 299 s before the last one.
fn span(record: &Record) -> String {
    let ends = record.rows.first().zip(record.rows.last());
    let ms = ends.map_or(0, |((first, _), (last, _))| last.saturating_sub(*first));
    let seconds = (ms + 500) / 1_000;
    let is_told_in_minutes = seconds >= 90;
    span_words(if is_told_in_minutes {
        (seconds + 30) / 60 * 60
    } else {
        seconds
    })
}

/// The clock under them.
pub(super) fn ticks(record: &Record, columns: u16, offset_s: i32) -> Vec<Tick> {
    let ends = record.rows.first().zip(record.rows.last());
    ends.map_or_default(|((first_ms, _), (last_ms, _))| {
        let local = |at_ms: i64| at_ms.div_euclid(1_000) + i64::from(offset_s);
        ticks_between(
            (local(*first_ms), local(*last_ms)),
            Columns::SYSTEM.plot(columns),
        )
    })
}

/// `values`, each of the time since the one before it, in `count` steps of
/// the same length: moments come faster while the machine works hard.
pub(super) fn even(values: &[(i64, f64)], count: usize, kept: Kept) -> Vec<Option<f64>> {
    let (Some((first, _)), Some((last, _))) = (values.first(), values.last()) else {
        return Vec::new();
    };
    // One value has no length.
    let steps = i64::try_from(count.min(values.len() * 8))
        .unwrap_or(1)
        .max(1);
    let edge = |step: i64| first + (last - first) * step / steps;
    let bars = (0..steps).map(|step| {
        let (from, to) = (edge(step), edge(step + 1));
        let after = values.partition_point(|(at, _)| *at <= from);
        let until = values.partition_point(|(at, _)| *at < to);
        let of_step = values.get(after.min(until)..=until.min(values.len() - 1))?;
        let of_step = of_step.iter().map(|(_, value)| *value);
        of_step.reduce(|before, after| combine(before, after, kept))
    });
    bars.collect()
}
