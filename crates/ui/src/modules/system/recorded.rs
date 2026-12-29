//! What the recorder kept of each part (D-187), drawn the same before a
//! trouble and on the timeline: under the title of what it is of, with one
//! name, one color and one scale.
//!
//! What moved is drawn, what held all the time is told in words: a row of
//! equal bars would say no more. A rail is one row, its lowest drawn, for a
//! dip is what tells, and its highest under that.

use std::collections::BTreeSet;

use dgxtop_core::event::figures::{Column, Kept, Record, short_part};
use dgxtop_core::metric::{Metric, Unit};
use ratatui::style::Style;
use ratatui::text::Span;

use super::facts::{Fact, Facts};
use super::strips::{Group, Scale, Strip, rail_chart, up_to, volts};
use crate::format::{clean, format_value};
use crate::theme::{Subject, ThemePalette};
use crate::widgets::Chart;

/// What stands under one title, and the figures in it in this order. What is
/// in none of them is in the last panel.
type Titled = (&'static str, Subject, &'static [Metric]);
const GROUPS: [Titled; 8] = [
    (
        "Power",
        Subject::Power,
        &[
            Metric::HostPowerTotal,
            Metric::CpuPowerPackage,
            Metric::CpuPowerPlatform,
            Metric::GpuPowerPeak,
            Metric::GpuPowerJump,
            Metric::GpuPowerDraw,
            Metric::CpuPowerLimit,
            Metric::GpuPowerLimit,
        ],
    ),
    ("Voltage", Subject::Power, &[Metric::BoardVoltage]),
    (
        "Load",
        Subject::Cpu,
        &[
            Metric::CpuUtilizationTotal,
            Metric::GpuUtilizationCompute,
            Metric::GpuClockGraphics,
        ],
    ),
    (
        "Temperature",
        Subject::Board,
        &[
            Metric::CpuTemperaturePackage,
            Metric::CpuTemperatureCluster,
            Metric::SocTemperature,
            Metric::GpuTemperature,
            Metric::BoardTemperature,
            Metric::DiskTemperature,
        ],
    ),
    (
        "Fans",
        Subject::Cooling,
        &[Metric::FanSpeed, Metric::GpuFanSpeed],
    ),
    (
        "Memory",
        Subject::Memory,
        &[
            Metric::MemoryAvailable,
            Metric::MemorySwapUsed,
            Metric::GpuMemoryFbUsed,
        ],
    ),
    (
        "Waiting",
        Subject::Kernel,
        &[
            Metric::IoPressureSomeAvg10,
            Metric::IoPressureFullAvg10,
            Metric::CpuPressureSomeAvg10,
            Metric::MemoryPressureSomeAvg10,
            Metric::MemoryPressureFullAvg10,
            Metric::CpuUtilizationIowait,
        ],
    ),
    (
        "Drives",
        Subject::Drive,
        &[
            Metric::DiskReadBps,
            Metric::DiskWriteBps,
            Metric::DiskReadIops,
            Metric::DiskWriteIops,
            Metric::DiskAwait,
            Metric::DiskQueue,
            Metric::DiskBusy,
        ],
    ),
];
const OTHERS: (&str, Subject) = ("Other readings", Subject::Software);

/// What a figure is called after the name of its part, where its label would
/// be too long there; a rail and a fan say themselves what they are.
const NAMES: [(Metric, &str); 46] = [
    (Metric::BoardVoltage, ""),
    (Metric::HostPowerTotal, "power"),
    (Metric::CpuPowerPackage, "power"),
    (Metric::CpuPowerCluster, "power"),
    (Metric::CpuPowerPlatform, "platform"),
    (Metric::GpuPowerPeak, "power peak"),
    (Metric::GpuPowerJump, "power jump"),
    (Metric::GpuPowerDraw, "power"),
    (Metric::CpuPowerLimit, "limit"),
    (Metric::GpuPowerLimit, "limit"),
    (Metric::CpuUtilizationTotal, "busy"),
    (Metric::GpuUtilizationCompute, "busy"),
    (Metric::GpuClockGraphics, "clock"),
    (Metric::CpuTemperaturePackage, "heat"),
    (Metric::CpuTemperatureCluster, "heat"),
    (Metric::CpuTemperatureCore, ""),
    (Metric::SocTemperature, "heat"),
    (Metric::GpuTemperature, "heat"),
    (Metric::BoardTemperature, "heat"),
    (Metric::DiskTemperature, "heat"),
    (Metric::FanSpeed, ""),
    (Metric::GpuFanSpeed, ""),
    (Metric::GpuFanRpm, ""),
    (Metric::MemoryAvailable, "free"),
    (Metric::MemorySwapUsed, "swap"),
    (Metric::GpuMemoryFbUsed, "memory"),
    (Metric::IoPressureSomeAvg10, "I/O some tasks"),
    (Metric::IoPressureFullAvg10, "I/O all tasks"),
    (Metric::CpuPressureSomeAvg10, "CPU some tasks"),
    (Metric::MemoryPressureSomeAvg10, "RAM some tasks"),
    (Metric::MemoryPressureFullAvg10, "RAM all tasks"),
    (Metric::CpuUtilizationIowait, "I/O wait"),
    (Metric::DiskReadBps, "read"),
    (Metric::DiskWriteBps, "write"),
    (Metric::DiskReadIops, "read IOPS"),
    (Metric::DiskWriteIops, "write IOPS"),
    (Metric::DiskAwait, "wait"),
    (Metric::DiskQueue, "queue"),
    (Metric::DiskBusy, "busy"),
    (Metric::GpuPcieLinkGeneration, "PCIe gen"),
    (Metric::GpuPcieLinkWidth, "PCIe lanes"),
    (Metric::GpuPcieLinkMaximum, "PCIe most"),
    (Metric::GpuTemperatureThreshold, "heat limit"),
    (Metric::GpuThrottleTime, "held back by"),
    (Metric::GpuErrorCode, "last error"),
    (Metric::GpuErrorTime, "time of the last error"),
];

const LIMITS: [Metric; 2] = [Metric::CpuPowerLimit, Metric::GpuPowerLimit];
/// A voltage that moved by no more than this share of itself held, and a
/// temperature by no more than so many degrees: steps of the chips that read
/// them.
const HELD_VOLTS: f64 = 0.02;
const HELD_DEGREES: f64 = 1.0;
/// Stands where nothing was recorded.
const GAP: &str = "·";

/// The bars of the column at a place in a record, two for each column of a
/// plot, and what stands at their left: its last value, or that at the
/// cursor.
#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    pub bars: &'a dyn Fn(usize) -> Vec<Option<f64>>,
    pub now: &'a dyn Fn(usize) -> Option<f64>,
}

/// The record of some time, and how a page draws it.
pub(super) struct Recorded<'a> {
    record: &'a Record,
    /// Of each of its columns that the page tells of and that has a reading.
    reaches: Vec<Option<Reach>>,
    /// Nothing moved: there would be no chart at all.
    draws_all: bool,
    shown: Shown<'a>,
    theme: &'a ThemePalette,
}

/// The lowest and the highest that something was.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Reach {
    low: f64,
    high: f64,
}

impl Reach {
    const fn and(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }

    /// Whether it stayed where it was, as far as its sensor can tell.
    fn has_held(self, metric: Metric) -> bool {
        let moved = self.high - self.low;
        moved
            <= match metric.unit() {
                Unit::Volts => self.high.abs() * HELD_VOLTS,
                Unit::DegC => HELD_DEGREES,
                _ => 0.0,
            }
    }

    /// `12.000 – 12.096 V`, `48 – 49°C`, or one value where both read alike.
    fn words(self, metric: Metric) -> String {
        let (low, high) = (written(metric, self.low), written(metric, self.high));
        if low == high {
            return high;
        }
        match metric.unit() {
            Unit::Volts => format!("{:.3} – {high}", self.low),
            Unit::DegC => format!("{:.0} – {high}", self.low),
            _ => format!("{low} – {high}"),
        }
    }
}

/// One voltage over the time shown.
struct Rail {
    name: String,
    /// The column of its lowest readings, or of the only ones there are.
    drawn: usize,
    reach: Reach,
}

impl<'a> Recorded<'a> {
    /// What `shown` draws of `record`, of the metrics that `tells` picks.
    pub(super) fn of(
        record: &'a Record,
        tells: fn(Metric) -> bool,
        shown: Shown<'a>,
        theme: &'a ThemePalette,
    ) -> Self {
        let drives = record.columns.iter();
        let drives = drives.filter(|column| column.metric == Metric::DiskBusy);
        let drives: Vec<&str> = drives.map(|column| column.part.as_str()).collect();
        let is_told = |column: &Column| {
            let is_repeated = match column.metric {
                Metric::DiskBusy => lies_on_a_drive(&column.part, &drives),
                Metric::CpuTemperaturePackage => has_clusters(&column.part, &record.columns),
                _ => false,
            };
            tells(column.metric) && !is_repeated
        };
        let told: Vec<bool> = record.columns.iter().map(is_told).collect();
        let mut reaches: Vec<Option<Reach>> = vec![None; record.columns.len()];
        for (_, row) in &record.rows {
            for ((reach, value), is_told) in reaches.iter_mut().zip(row).zip(&told) {
                if let Some(value) = value.filter(|_| *is_told) {
                    let (low, high) = (f64::from(value), f64::from(value));
                    let new = Reach { low, high };
                    *reach = Some(reach.map_or(new, |old| old.and(new)));
                }
            }
        }
        let mut recorded = Self {
            record,
            reaches,
            draws_all: false,
            shown,
            theme,
        };
        recorded.draws_all = !recorded.has_moved();
        recorded
    }

    fn has_moved(&self) -> bool {
        const VOLTS: Metric = Metric::BoardVoltage;
        let mut rails = self.rails().into_iter();
        let columns = self.record.columns.iter().zip(&self.reaches);
        let mut others = columns.filter(|(column, _)| column.metric != VOLTS);
        rails.any(|rail| !rail.reach.has_held(VOLTS))
            || others.any(|(column, reach)| reach.is_some_and(|it| !it.has_held(column.metric)))
    }

    /// The charts, those of one title in a panel of their own.
    pub(super) fn groups(&self) -> Vec<Group> {
        let titled = GROUPS.iter().map(|(title, subject, metrics)| {
            let strips = metrics.iter().flat_map(|metric| self.strips(*metric));
            Group::of((title, *subject), strips.collect()).map(|group| Group {
                most: metrics.contains(&Metric::BoardVoltage).then_some("min"),
                ..group
            })
        });
        let others = self.others().into_iter();
        let others = others.flat_map(|metric| self.strips(metric)).collect();
        titled
            .chain([Group::of(OTHERS, others)])
            .flatten()
            .collect()
    }

    /// What stayed where it was all the time, in the order of the charts,
    /// but the limits first: the charts of power are drawn against them.
    pub(super) fn held(&self) -> Option<Facts> {
        if self.draws_all {
            return None;
        }
        let theme = self.theme;
        let fact = |metric: Metric, part: &str, reach: Reach| {
            let color = Style::new().fg(theme.part_color(part));
            let (part, words) = names(metric, part);
            let name = format!("{part} {words}").trim_end().to_owned();
            let value = vec![theme.value(reach.words(metric))];
            Some(Fact::new(Span::styled(name, color), value))
        };
        let titled = GROUPS.iter().flat_map(|(.., metrics)| *metrics).copied();
        let limits = LIMITS.into_iter();
        let others = titled.filter(|metric| !LIMITS.contains(metric));
        let told = limits.chain(others).chain(self.others());
        let facts = told.flat_map(|metric| {
            if metric == Metric::BoardVoltage {
                let rails = self.rails().into_iter();
                let held = rails.filter(|rail| rail.reach.has_held(metric));
                let facts = held.map(|rail| fact(metric, &rail.name, rail.reach));
                return facts.collect::<Vec<_>>();
            }
            let columns = self.columns(metric);
            let held = columns.filter(|(.., reach)| reach.has_held(metric));
            let facts = held.map(|(_, column, reach)| fact(metric, &clean(&column.part), reach));
            facts.collect()
        });
        Facts::of(("Held steady", Subject::Board), facts, theme)
    }

    /// The columns of `metric`, each with its place in the record.
    fn columns(&self, metric: Metric) -> impl Iterator<Item = (usize, &Column, Reach)> {
        let columns = self.record.columns.iter().enumerate();
        let known = columns.zip(&self.reaches);
        let known = known.filter_map(|((place, column), reach)| Some((place, column, (*reach)?)));
        known.filter(move |(_, column, _)| column.metric == metric)
    }

    /// The metrics that no title is there for.
    fn others(&self) -> BTreeSet<Metric> {
        let known = self.record.columns.iter().zip(&self.reaches);
        let known = known.filter(|(_, reach)| reach.is_some());
        let metrics = known.map(|(column, _)| column.metric);
        let is_titled =
            |metric: &Metric| GROUPS.iter().any(|(.., metrics)| metrics.contains(metric));
        metrics.filter(|metric| !is_titled(metric)).collect()
    }

    /// The voltages, each once: a record has the lowest and the highest that
    /// each was since the moment before.
    fn rails(&self) -> Vec<Rail> {
        let mut rails: Vec<Rail> = Vec::new();
        for (place, column, reach) in self.columns(Metric::BoardVoltage) {
            let name = clean(&column.part);
            if let Some(rail) = rails.iter_mut().find(|rail| rail.name == name) {
                rail.reach = rail.reach.and(reach);
                if column.kept == Kept::Lowest {
                    rail.drawn = place;
                }
            } else {
                rails.push(Rail {
                    name,
                    drawn: place,
                    reach,
                });
            }
        }
        rails
    }

    fn strips(&self, metric: Metric) -> Vec<Strip> {
        let is_drawn = |reach: Reach| self.draws_all || !reach.has_held(metric);
        if metric == Metric::BoardVoltage {
            let rails = self.rails().into_iter();
            let moved = rails.filter(|rail| is_drawn(rail.reach));
            return moved.map(|rail| self.of_rail(&rail)).collect();
        }
        let columns = self.columns(metric);
        let moved = columns.filter(|(.., reach)| is_drawn(*reach));
        moved.map(|column| self.strip(column)).collect()
    }

    fn of_rail(&self, rail: &Rail) -> Strip {
        let theme = self.theme;
        let value =
            |value: Option<f64>| value.map_or_else(Span::default, |it| theme.value(volts(it)));
        let color = Style::new().fg(theme.part_color(&rail.name));
        let chart = rail_chart(&rail.name, &(self.shown.bars)(rail.drawn).into(), theme);
        Strip {
            name: vec![Span::styled(rail.name.clone(), color)],
            now: value((self.shown.now)(rail.drawn)),
            most: value(Some(rail.reach.low)),
            mean: Some(up_to(rail.reach.high, theme)),
            chart: Some(chart.mark_gaps(GAP, theme.border)),
            ..Strip::default()
        }
    }

    fn strip(&self, (place, column, reach): (usize, &Column, Reach)) -> Strip {
        let theme = self.theme;
        let reached = if column.kept == Kept::Lowest {
            reach.low
        } else {
            reach.high
        };
        let scale = self.scale(column, reached);
        let told = |value: Option<f64>| {
            value.map_or_else(Span::default, |value| {
                Span::styled(written(column.metric, value), scale.style(value, theme))
            })
        };
        let part = clean(&column.part);
        let ramp = scale.ramp(theme.part_color(&part), theme);
        let chart = Chart::of_bars(&(self.shown.bars)(place), None, ramp).max(scale.top);
        Strip {
            name: named(column.metric, &part, theme),
            now: told((self.shown.now)(place)),
            most: told(Some(reached)),
            chart: Some(chart.mark_gaps(GAP, theme.border)),
            ..Strip::default()
        }
    }

    fn scale(&self, column: &Column, reached: f64) -> Scale {
        let of_limit = || {
            let limit = self.limit_of(column)?;
            Some(Scale::of_limit(limit, reached))
        };
        level_of(column.metric)
            .or_else(of_limit)
            .unwrap_or_default()
    }

    /// The most that the part of `column` was allowed to draw, where that is
    /// what the column tells.
    fn limit_of(&self, column: &Column) -> Option<f64> {
        let limit = match column.metric {
            Metric::CpuPowerPackage => Metric::CpuPowerLimit,
            Metric::GpuPowerPeak | Metric::GpuPowerDraw => Metric::GpuPowerLimit,
            _ => return None,
        };
        let mut limits = self.columns(limit);
        let (.., reach) = limits.find(|(_, other, _)| other.part == column.part)?;
        (reach.high > 0.0).then_some(reach.high)
    }
}

/// Whether the block device `name` only passes on what one of `drives` does:
/// a partition of it, or a volume mapped onto it.
///
/// What was recorded before 3.3 has the load of each of these as well.
fn lies_on_a_drive(name: &str, drives: &[&str]) -> bool {
    let is_volume = |name: &str| name.starts_with("dm-");
    if is_volume(name) {
        return drives.iter().any(|drive| !is_volume(drive));
    }
    drives.iter().any(|drive| {
        let rest = name.strip_prefix(drive).unwrap_or_default();
        // `sda2` is a part of `sda`, `nvme0n1p2` one of `nvme0n1`.
        let number = if drive.ends_with(|last: char| last.is_ascii_digit()) {
            rest.strip_prefix('p').unwrap_or_default()
        } else {
            rest
        };
        !number.is_empty() && number.bytes().all(|it| it.is_ascii_digit())
    })
}

/// Whether the temperature of `package` is only that of the hottest of its
/// clusters (D-137), which `columns` have as well.
fn has_clusters(package: &str, columns: &[Column]) -> bool {
    let mut parts = columns
        .iter()
        .filter(|column| column.metric == Metric::CpuTemperatureCluster)
        .filter_map(|column| column.part.strip_prefix(package));
    parts.any(|cluster| cluster.starts_with(' '))
}

/// How much of a figure is much, where that is the same for every machine.
pub(super) fn level_of(metric: Metric) -> Option<Scale> {
    match metric.unit() {
        _ if is_pressure(metric) => Some(Scale::PRESSURE),
        _ if metric == Metric::GpuFanSpeed => Some(Scale::FAN),
        _ if metric == Metric::GpuTemperatureThreshold => None,
        Unit::Percent => Some(Scale::PERCENT),
        Unit::DegC => Some(Scale::TEMPERATURE),
        _ => None,
    }
}

/// What a figure is called: its part, and what is told of it.
pub(super) fn names(metric: Metric, part: &str) -> (String, &'static str) {
    let words = NAMES.iter().find(|(other, _)| *other == metric);
    let words = words.map_or_else(|| metric.label(), |(_, words)| words);
    if is_pressure(metric) {
        return (words.to_owned(), "");
    }
    (short_part(part), words)
}

/// The part in its color, then what is told of it.
fn named(metric: Metric, part: &str, theme: &ThemePalette) -> Vec<Span<'static>> {
    let color = Style::new().fg(theme.part_color(part));
    let (part, words) = names(metric, part);
    let mut name = vec![Span::styled(part, color)];
    if !words.is_empty() {
        name.push(Span::styled(format!(" {words}"), theme.label_style()));
    }
    name
}

pub(super) fn written(metric: Metric, value: f64) -> String {
    match metric {
        Metric::DiskAwait => format!("{value:.2} ms"),
        Metric::CpuUtilizationIowait => format!("{value:.2}%"),
        metric if is_pressure(metric) => format!("{value:.2}%"),
        metric if metric.unit() == Unit::Volts => volts(value),
        metric => format_value(value, metric.unit()),
    }
}

/// What two readings come to that share a bar.
pub(super) const fn combine(earlier: f64, later: f64, kept: Kept) -> f64 {
    match kept {
        Kept::Highest => earlier.max(later),
        Kept::Lowest => earlier.min(later),
        Kept::Last => later,
    }
}

/// How long tasks waited for something, of any time.
fn is_pressure(metric: Metric) -> bool {
    metric.id().contains(".pressure.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Screen, at_rest};
    use ratatui::layout::Rect;

    /// A record of these columns, a row for each of their values.
    fn record(columns: &[(&str, Metric, Kept, &[f32])]) -> Record {
        let count = columns.iter().map(|(.., values)| values.len()).max();
        let rows = (0..count.unwrap_or(0)).map(|row| {
            let values = columns.iter().map(|(.., values)| values.get(row).copied());
            (i64::try_from(row).unwrap() * 1_000, values.collect())
        });
        let columns = columns.iter().map(|(part, metric, kept, _)| Column {
            part: (*part).to_owned(),
            metric: *metric,
            kept: *kept,
        });
        Record {
            columns: columns.collect(),
            rows: rows.collect(),
            ..Record::default()
        }
    }

    /// What a page draws that shows all of `record`, and what it says held.
    fn told(record: &Record) -> (Vec<Group>, Option<Facts>) {
        let value = |place: usize, row: usize| {
            let value = record.rows.get(row)?.1.get(place).copied().flatten();
            value.map(f64::from)
        };
        let shown = Shown {
            bars: &|place| {
                let rows = 0..record.rows.len();
                rows.map(|row| value(place, row)).collect()
            },
            now: &|place| value(place, record.rows.len().checked_sub(1)?),
        };
        let tells = |metric| metric != Metric::GpuPerformanceState;
        let recorded = Recorded::of(record, tells, shown, ThemePalette::dark());
        (recorded.groups(), recorded.held())
    }

    fn text(spans: &[Span<'_>]) -> String {
        spans.iter().map(|span| span.content.as_ref()).collect()
    }

    fn words(record: &Record) -> Option<Screen> {
        let held = told(record).1?;
        let area = Rect::new(0, 0, 50, 12);
        Some(at_rest(area, |canvas| {
            held.draw(canvas, area, false, ThemePalette::dark());
        }))
    }

    const LOWEST: Kept = Kept::Lowest;
    const HIGHEST: Kept = Kept::Highest;

    /// Every figure is under the title of what it is of, in the same order
    /// whatever the record has first; one without a title is in the last.
    #[test]
    fn figures_stand_under_the_title_of_what_they_are_of() {
        let record = record(&[
            ("GPU 0", Metric::GpuTemperature, HIGHEST, &[50.0, 64.0]),
            ("machine", Metric::CpuLoad1m, Kept::Last, &[3.0, 5.0]),
            ("machine", Metric::HostPowerTotal, HIGHEST, &[300.0, 524.0]),
            (
                "GPU 0",
                Metric::GpuPerformanceState,
                Kept::Last,
                &[2.0, 8.0],
            ),
            ("GPU 0 fan:0", Metric::GpuFanSpeed, HIGHEST, &[30.0, 60.0]),
            ("fan 1", Metric::FanSpeed, Kept::Last, &[1_200.0, 1_100.0]),
            (
                "CPU package 0",
                Metric::CpuPowerPackage,
                HIGHEST,
                &[129.0, 95.0],
            ),
            ("CPU", Metric::CpuUtilizationTotal, HIGHEST, &[]),
            ("machine", Metric::MemoryAvailable, LOWEST, &[3e9, 2e9, 4e9]),
        ]);
        let (groups, held) = told(&record);
        assert_eq!(held, None);
        let titles: Vec<&str> = groups.iter().map(|group| group.title).collect();
        assert_eq!(
            titles,
            ["Power", "Temperature", "Fans", "Memory", "Other readings"]
        );
        let rows = |group: &Group| -> Vec<(String, String)> {
            let strips = group.strips.iter();
            let rows = strips.map(|strip| (text(&strip.name), strip.most.content.to_string()));
            rows.collect()
        };
        let row = |name: &str, most: &str| (name.to_owned(), most.to_owned());
        assert_eq!(
            rows(&groups[0]),
            [row("machine power", "524 W"), row("CPU power", "129 W")]
        );
        assert_eq!(rows(&groups[1]), [row("GPU 0 heat", "64°C")]);
        // The most it was, even if the last reading of a bar is kept.
        assert_eq!(
            rows(&groups[2]),
            [row("fan 1", "1200 rpm"), row("GPU 0 fan 0", "60.0%")]
        );
        assert_eq!(rows(&groups[3]), [row("machine free", "1.9 GiB")]);
    }

    /// The four sensors of a GB10's CPU are told apart where names are cut,
    /// and called as they are among the temperatures of the machine.
    #[test]
    fn a_cluster_is_named_as_everywhere_else() {
        let heat = |part: &str| {
            let theme = ThemePalette::dark();
            text(&named(Metric::CpuTemperatureCluster, part, theme))
        };
        assert_eq!(heat("CPU package 0 cluster:0e"), "CPU 0e heat");
        assert_eq!(heat("CPU package 0 cluster:1p"), "CPU 1p heat");
        let package = names(Metric::CpuTemperaturePackage, "CPU package 1");
        assert_eq!(package.0, "CPU package 1");
    }

    /// A voltage is one row, its lowest with its highest under it, and only
    /// if it moved; the others are told in words.
    #[test]
    fn a_voltage_is_drawn_if_it_moved() {
        let volts = Metric::BoardVoltage;
        let record = record(&[
            ("+12 V", volts, HIGHEST, &[12.0, 12.096]),
            ("+12 V", volts, LOWEST, &[12.0, 12.0]),
            ("+5 V", volts, LOWEST, &[5.0, 5.0]),
            ("CPU core", volts, HIGHEST, &[1.12, 1.10]),
            ("CPU core", volts, LOWEST, &[1.08, 1.09]),
        ]);
        let (groups, _) = told(&record);
        assert_eq!(groups.len(), 1);
        assert_eq!((groups[0].title, groups[0].most), ("Voltage", Some("min")));
        let [core] = groups[0].strips.as_slice() else {
            panic!("{:?}", groups[0].strips);
        };
        assert_eq!(text(&core.name), "CPU core");
        assert_eq!(
            (&*core.now.content, &*core.most.content),
            ("1.090 V", "1.080 V")
        );
        assert_eq!(core.mean.as_ref().unwrap().content, "to 1.120");
        let held = words(&record).unwrap();
        for text in ["+12 V  12.000 – 12.096 V", "+5 V   5.000 V"] {
            assert!(held.contains(text), "{text}\n{}", held.text());
        }
        assert!(!held.contains("CPU core"), "{}", held.text());
    }

    /// Bars of one height say nothing: a drive that rested, a part that kept
    /// its temperature to a degree and a limit nobody changed are words.
    #[test]
    fn what_never_moved_is_told_in_words() {
        let record = record(&[
            ("sda", Metric::DiskBusy, HIGHEST, &[0.0, 0.0]),
            ("sdb", Metric::DiskBusy, HIGHEST, &[0.0, 0.5]),
            ("chipset", Metric::BoardTemperature, HIGHEST, &[48.0, 49.0]),
            ("SoC", Metric::BoardTemperature, HIGHEST, &[48.0, 50.0]),
            ("GPU 0", Metric::GpuPowerLimit, Kept::Last, &[300.0, 300.0]),
        ]);
        let (groups, _) = told(&record);
        let drawn = groups.iter().flat_map(|group| &group.strips);
        let drawn: Vec<String> = drawn.map(|strip| text(&strip.name)).collect();
        assert_eq!(drawn, ["SoC heat", "sdb busy"]);
        let held = words(&record).unwrap();
        let rows = [
            "GPU 0 limit   300 W",
            "chipset heat  48 – 49°C",
            "sda busy      0.0%",
        ];
        let places = rows.map(|text| held.row_of(text));
        assert!(places.iter().all(Option::is_some), "{}", held.text());
        assert!(places.is_sorted(), "{}", held.text());
    }

    /// A partition and a volume do the work of the drive below them a second
    /// time. Without that drive in the record they stand for themselves.
    #[test]
    fn a_drive_is_told_once() {
        let busy = |names: &[&'static str]| {
            let columns = names.iter();
            let columns: Vec<_> = columns
                .map(|name| (*name, Metric::DiskBusy, HIGHEST, &[0.0, 50.0][..]))
                .collect();
            let (groups, _) = told(&record(&columns));
            let strips = groups.into_iter().flat_map(|group| group.strips);
            strips.map(|strip| text(&strip.name)).collect::<Vec<_>>()
        };
        let all = [
            "dm-0",
            "md0",
            "nvme0n1",
            "nvme0n1p3",
            "nvme0n12",
            "sda",
            "sda1",
            "sdab",
        ];
        assert_eq!(
            busy(&all),
            [
                "md0 busy",
                "nvme0n1 busy",
                "nvme0n12 busy",
                "sda busy",
                "sdab busy"
            ]
        );
        assert_eq!(busy(&["dm-0", "dm-1"]), ["dm-0 busy", "dm-1 busy"]);
        assert_eq!(busy(&["sda2"]), ["sda2 busy"]);
    }

    /// The temperature of a package without a sensor of its own is that of
    /// its hottest cluster, and they are told of already (D-137).
    #[test]
    fn a_package_is_left_to_its_clusters() {
        const PACKAGE: Metric = Metric::CpuTemperaturePackage;
        const CLUSTER: Metric = Metric::CpuTemperatureCluster;
        let warm = |parts: &[(&'static str, Metric)]| {
            let columns = parts.iter();
            let columns: Vec<_> = columns
                .map(|(part, metric)| (*part, *metric, HIGHEST, &[40.0, 60.0][..]))
                .collect();
            let (groups, _) = told(&record(&columns));
            let strips = groups.into_iter().flat_map(|group| group.strips);
            strips.map(|strip| text(&strip.name)).collect::<Vec<_>>()
        };
        let clusters = [
            ("CPU package 0 cluster:0e", CLUSTER),
            ("CPU package 0 cluster:0p", CLUSTER),
        ];
        let all = [&[("CPU package 0", PACKAGE)], &clusters[..]].concat();
        assert_eq!(warm(&all), ["CPU 0e heat", "CPU 0p heat"]);
        assert_eq!(warm(&all[..1]), ["CPU heat"]);
        let other = [("CPU package 1", PACKAGE), clusters[1]];
        assert_eq!(warm(&other), ["CPU package 1 heat", "CPU 0p heat"]);
    }

    /// A limit that nobody changed is one line of words, one that was
    /// changed is drawn. Watts stand against it: what comes near is red.
    #[test]
    fn a_limit_is_drawn_only_if_it_changed() {
        let theme = ThemePalette::dark();
        let watts = |limits: &'static [f32]| {
            record(&[
                ("GPU 0", Metric::GpuPowerPeak, HIGHEST, &[30.0, 351.0]),
                ("GPU 0", Metric::GpuPowerJump, HIGHEST, &[3.0, 308.0]),
                ("GPU 0", Metric::GpuPowerLimit, Kept::Last, limits),
            ])
        };
        let steady = watts(&[300.0, 300.0]);
        let (groups, _) = told(&steady);
        let [power] = groups.as_slice() else {
            panic!("{groups:?}");
        };
        let [peak, jump] = power.strips.as_slice() else {
            panic!("{:?}", power.strips);
        };
        assert_eq!(peak.most.style.fg, Some(theme.level_color(1.17)));
        assert_eq!(peak.now.content, "351 W");
        assert_eq!(jump.most.style.fg, Some(theme.text), "a rise has no limit");
        assert!(words(&steady).unwrap().contains("GPU 0 limit  300 W"));
        let changed = watts(&[360.0, 300.0]);
        assert_eq!(told(&changed).0[0].strips.len(), 3);
        assert!(words(&changed).is_none());
    }

    /// One reading does not say that anything held, and where nothing moved
    /// at all the charts say so.
    #[test]
    fn a_record_of_one_moment_is_drawn() {
        let record = record(&[
            ("CPU", Metric::CpuUtilizationTotal, HIGHEST, &[12.0]),
            ("+5 V", Metric::BoardVoltage, LOWEST, &[5.0]),
        ]);
        let (groups, held) = told(&record);
        assert_eq!(groups.len(), 2);
        assert_eq!(held, None);
    }

    #[test]
    fn a_record_without_a_reading_draws_nothing() {
        let empty = record(&[("CPU", Metric::CpuUtilizationTotal, HIGHEST, &[])]);
        for record in [empty, Record::default()] {
            let (groups, held) = told(&record);
            assert!(groups.is_empty() && held.is_none(), "{groups:?}");
        }
    }
}
