//! Everything that the last full reading holds (D-187), for a figure that
//! no page shows: a table of what there is many of, the GPUs beside each
//! other, and `name  value` for the rest, each under the title of what it
//! is of. What is 0 everywhere is named in one line.

use std::collections::{BTreeMap, BTreeSet};
use std::iter;

use dgxtop_core::event::figures::{Record, parts_of_name};
use dgxtop_core::gpu_state::THROTTLE_REASONS;
use dgxtop_core::metric::{Metric, Unit};
use dgxtop_core::num::ToF64Lossy;
use ratatui::style::Style;
use ratatui::text::Span;

use super::facts::{Fact, Facts};
use super::flow::Part;
use super::programs;
use super::recorded::{level_of, names, written};
use super::sections::{Cell, Section};
use super::words::Told;
use crate::format::{clean, format_duration_ms, format_value, truncate_middle};
use crate::theme::{Subject, ThemePalette};

/// What there is many of: a row for each, and a column for each thing that
/// is told of it, the most telling first.
struct Table {
    title: &'static str,
    subject: Subject,
    columns: &'static [(Metric, &'static str)],
}

const TABLES: [Table; 4] = [
    Table {
        title: "CPUs",
        subject: Subject::Cpu,
        columns: &[
            (Metric::CpuUtilizationTotal, "busy"),
            (Metric::CpuUtilizationUser, "user"),
            (Metric::CpuUtilizationSystem, "kernel"),
            (Metric::CpuUtilizationIowait, "I/O"),
            (Metric::CpuUtilizationSteal, "steal"),
            (Metric::CpuFrequencyCurrent, "MHz"),
            (Metric::CpuFrequencyLimit, "limit"),
            (Metric::CpuFrequencyMaximum, "most"),
        ],
    },
    Table {
        title: "Drives",
        subject: Subject::Drive,
        columns: &[
            (Metric::DiskBusy, "busy"),
            (Metric::DiskReadBps, "read"),
            (Metric::DiskWriteBps, "write"),
            (Metric::DiskAwait, "wait"),
            (Metric::DiskQueue, "queue"),
            (Metric::DiskTemperature, "heat"),
            (Metric::DiskReadIops, "reads"),
            (Metric::DiskWriteIops, "writes"),
        ],
    },
    Table {
        title: "File systems",
        subject: Subject::Drive,
        columns: &[
            (Metric::FsUsePercent, "full"),
            (Metric::FsUsed, "used"),
            (Metric::FsAvailable, "avail"),
            (Metric::FsTotal, "size"),
            (Metric::FsFree, "free"),
        ],
    },
    Table {
        title: "Networks",
        subject: Subject::Network,
        columns: &[
            (Metric::NetRxBps, "↓"),
            (Metric::NetTxBps, "↑"),
            (Metric::NetRxPackets, "packets ↓"),
            (Metric::NetTxPackets, "packets ↑"),
            (Metric::NetRxErrors, "errors ↓"),
            (Metric::NetTxErrors, "errors ↑"),
            (Metric::NetRxDrops, "drops ↓"),
            (Metric::NetTxDrops, "drops ↑"),
        ],
    },
];
/// The sensors beside those of the GPUs and the drives, by what the names of
/// their figures begin with.
const SENSORS: [&str; 5] = ["board.", "fan.", "soc.", "cpu.temperature.", "cpu.power."];
const MEMORY: &str = "memory.";
const GPU: &str = "gpu.";
const PRESSURE: &str = ".pressure.";
/// Whose waiting is measured, and over how long.
const WAITING: [(&str, &str); 5] = [
    ("cpu.pressure.some.", "CPU some tasks"),
    ("memory.pressure.some.", "RAM some tasks"),
    ("memory.pressure.full.", "RAM all tasks"),
    ("io.pressure.some.", "I/O some tasks"),
    ("io.pressure.full.", "I/O all tasks"),
];
const OVER: [(&str, &str); 3] = [("avg10", "10 s"), ("avg60", "1 min"), ("avg300", "5 min")];
/// What the whole machine is called: the first row of its table.
const MACHINE: &str = "machine";
/// How much of a table's width the names of its rows may take.
const NAME_SHARE: (usize, usize) = (2, 3);
/// How the scope of a cluster of CPUs begins.
const CLUSTER: &str = "cluster:";
/// Scopes that say no more than the part does.
const PLAIN_SCOPES: [&str; 8] = [
    "gpu",
    "host",
    "soc",
    "device",
    "system",
    "interface",
    "partition",
    "filesystem",
];

/// One figure of the reading.
struct Reading {
    part: String,
    metric: Metric,
    /// `fan 0`, `max operating`; empty where the part says it all.
    scope: String,
    value: f64,
}

/// A name with its numbers as numbers: `CPU 2` stands before `CPU 10`.
type Order = Vec<(String, u64)>;
/// A row of a table: a reading for each of its columns, where there is one.
type Cells<'a> = Vec<Option<&'a Reading>>;

/// The panels of `record`, each of so many `columns`.
pub(super) fn parts(record: &Record, columns: u16, theme: &ThemePalette) -> Vec<Part> {
    let mut readings = Vec::new();
    let mut unknown = Vec::new();
    for (name, value) in &record.everything {
        match parts_of_name(name) {
            Some((part, metric, scope)) => {
                // A cluster of a package is a part, as on the other pages.
                let (part, scope) = if scope.starts_with(CLUSTER) {
                    (format!("{part} {scope}"), String::new())
                } else {
                    (part.to_owned(), scope_words(scope))
                };
                readings.push(Reading {
                    part: clean(&part),
                    metric,
                    scope,
                    value: *value,
                });
            }
            None => unknown.push((clean(name), *value)),
        }
    }
    let is_in_a_table = |metric: Metric| {
        let mut tables = TABLES.iter().flat_map(|table| table.columns);
        metric.id().contains(PRESSURE) || tables.any(|(other, _)| *other == metric)
    };
    let begins =
        |metric: Metric, with: &[&str]| with.iter().any(|with| metric.id().starts_with(with));
    let of = |wanted: &dyn Fn(Metric) -> bool| -> Vec<&Reading> {
        let known = readings.iter().filter(|it| !is_in_a_table(it.metric));
        known.filter(|it| wanted(it.metric)).collect()
    };
    let gpus = of(&|metric| begins(metric, &[GPU]));
    let memory = of(&|metric| begins(metric, &[MEMORY]));
    let sensors = of(&|metric| begins(metric, &SENSORS));
    let machine = of(&|metric| !begins(metric, &[GPU, MEMORY]) && !begins(metric, &SENSORS));
    let [cpus, drives, file_systems, networks] =
        TABLES.map(|table| table.section(&readings, columns, theme).map(Part::Words));
    let programs = busiest(&record.programs, columns, theme).map(Part::Words);
    let pressures = readings
        .iter()
        .filter(|it| it.metric.id().contains(PRESSURE));
    let pressures: Vec<&Reading> = pressures.collect();
    let facts = |title, facts| Facts::of(title, facts, theme).map(Part::Facts);
    let parts = [
        programs,
        facts(("Machine", Subject::Board), of_the_whole(machine, theme)),
        waiting(&pressures, columns, theme).map(Part::Words),
        facts(("Memory", Subject::Memory), of_the_whole(memory, theme)),
        graphics(&gpus, columns, theme).map(Part::Words),
        cpus,
        drives,
        file_systems,
        networks,
        facts(("Sensors", Subject::Cooling), of_sensors(sensors, theme)),
        facts(
            ("Other readings", Subject::Software),
            of_unknown(unknown, theme),
        ),
    ];
    parts.into_iter().flatten().collect()
}

/// Who worked then.
fn busiest(programs: &[String], columns: u16, theme: &ThemePalette) -> Option<Section> {
    let title = theme.subject_title(Subject::Software);
    let mut section = Section::new(vec![Span::styled("Busiest programs", title)], columns);
    programs::tell(&mut section, programs, theme);
    (!section.is_empty()).then_some(section)
}

/// `load 1m  12.43`: what there is one of.
fn of_the_whole(mut readings: Vec<&Reading>, theme: &ThemePalette) -> Vec<Option<Fact>> {
    readings.sort_by(|left, right| (left.metric, &left.scope).cmp(&(right.metric, &right.scope)));
    let facts = readings.into_iter().map(|reading| {
        let name = joined(small(reading.metric.label()), &reading.scope);
        Some(Fact::new(name, vec![reading.figure(theme)]))
    });
    facts.collect()
}

/// `RAM module 1  50°C`: a sensor each, in the color of what it sits on.
fn of_sensors(mut readings: Vec<&Reading>, theme: &ThemePalette) -> Vec<Option<Fact>> {
    readings.sort_by_cached_key(|it| (it.metric, order(&it.part), order(&it.scope)));
    let facts = readings.into_iter().map(|reading| {
        let color = Style::new().fg(theme.part_color(&reading.part));
        let (part, words) = names(reading.metric, &reading.part);
        let name = joined(joined(part, words), &reading.scope);
        let value = vec![reading.figure(theme)];
        Some(Fact::new(Span::styled(name, color), value))
    });
    facts.collect()
}

/// What only another version knows the meaning of.
fn of_unknown(mut readings: Vec<(String, f64)>, theme: &ThemePalette) -> Vec<Option<Fact>> {
    readings.sort_by_cached_key(|(name, _)| order(name));
    let facts = readings.into_iter().map(|(name, value)| {
        let value = theme.value(format_value(value, Unit::Count));
        Some(Fact::new(name, vec![value]))
    });
    facts.collect()
}

/// The GPUs beside each other, a row for everything that is known of them.
fn graphics(readings: &[&Reading], columns: u16, theme: &ThemePalette) -> Option<Section> {
    let is_of_bits = |reading: &&&Reading| reading.metric == Metric::GpuThrottleReasons;
    let (mut bits, figures): (Vec<&Reading>, Vec<&Reading>) = readings.iter().partition(is_of_bits);
    let gpus = readings
        .iter()
        .map(|it| (order(&it.part), it.part.as_str()));
    let gpus: BTreeSet<(Order, &str)> = gpus.collect();
    let mut rows: BTreeMap<(Metric, &str), Cells<'_>> = BTreeMap::new();
    for reading in figures {
        let row = rows.entry((reading.metric, &reading.scope));
        let row = row.or_insert_with(|| vec![None; gpus.len()]);
        let place = gpus.iter().position(|(_, gpu)| *gpu == reading.part);
        if let Some(cell) = place.and_then(|place| row.get_mut(place)) {
            *cell = Some(reading);
        }
    }
    let colored = |gpu: &str| Span::styled(gpu.to_owned(), Style::new().fg(theme.part_color(gpu)));
    let rows = rows.into_iter().map(|((metric, scope), cells)| {
        let name = joined(small(names(metric, "").1), scope);
        (Span::styled(name, theme.label_style()), cells)
    });
    let grid = Grid {
        title: ("GPUs", Subject::Gpu),
        heads: gpus.iter().map(|(_, gpu)| colored(gpu)).collect(),
        rows: rows.collect(),
        figure: Reading::figure,
    };
    let mut section = grid.section(columns, theme);
    bits.sort_by_cached_key(|it| order(&it.part));
    for reading in bits {
        let lead = vec![
            colored(&reading.part),
            Span::styled(" held back by  ", theme.label_style()),
        ];
        let reasons = Told::plain(&limits(reading.value), theme.text_style());
        section.told(lead, &reasons);
    }
    (!section.is_empty()).then_some(section)
}

/// How much of the time tasks waited for something, over the last seconds
/// and minutes.
fn waiting(readings: &[&Reading], columns: u16, theme: &ThemePalette) -> Option<Section> {
    let rows = WAITING.iter().filter_map(|(id, name)| {
        let of = |(over, _): &(&str, &str)| {
            let mut readings = readings.iter().copied();
            readings.find(|it| it.metric.id().strip_prefix(id) == Some(*over))
        };
        let cells: Cells<'_> = OVER.iter().map(of).collect();
        let name = Span::styled((*name).to_owned(), theme.label_style());
        cells.iter().any(Option::is_some).then_some((name, cells))
    });
    let grid = Grid {
        title: ("Waiting", Subject::Kernel),
        heads: OVER
            .iter()
            .map(|(_, head)| Span::styled(*head, theme.label_style()))
            .collect(),
        rows: rows.collect(),
        figure: Reading::figure,
    };
    let section = grid.section(columns, theme);
    (!section.is_empty()).then_some(section)
}

/// Why the clocks of a GPU are where they are: `voltage limit`.
fn limits(bits: f64) -> String {
    let is_set = |bit: u64| (bits / bit.to_f64_lossy()).rem_euclid(2.0) >= 1.0;
    let reasons = THROTTLE_REASONS.iter().filter(|it| is_set(it.bit));
    let reasons: Vec<&str> = reasons.map(|reason| reason.label).collect();
    if reasons.is_empty() {
        return "nothing".to_owned();
    }
    reasons.join(", ")
}

impl Table {
    /// Its rows of `readings`, unless there are none.
    fn section(&self, readings: &[Reading], columns: u16, theme: &ThemePalette) -> Option<Section> {
        // The machine as a whole stands first.
        let key = |part: &str| (part != MACHINE, order(part));
        let mut rows: BTreeMap<(bool, Order), (&str, Cells<'_>)> = BTreeMap::new();
        for reading in readings {
            let mut heads = self.columns.iter();
            if let Some(place) = heads.position(|(metric, _)| *metric == reading.metric) {
                let nothing = || (reading.part.as_str(), vec![None; self.columns.len()]);
                let row = rows.entry(key(&reading.part)).or_insert_with(nothing);
                if let Some(cell) = row.1.get_mut(place) {
                    *cell = Some(reading);
                }
            }
        }
        let rows = rows.into_values().map(|(part, cells)| {
            let color = Style::new().fg(theme.part_color(part));
            (Span::styled(part.to_owned(), color), cells)
        });
        let heads = self.columns.iter();
        let grid = Grid {
            title: (self.title, self.subject),
            heads: heads
                .map(|(_, head)| Span::styled(*head, theme.label_style()))
                .collect(),
            rows: rows.collect(),
            figure: Reading::short_figure,
        };
        let section = grid.section(columns, theme);
        (!section.is_empty()).then_some(section)
    }
}

/// Readings in rows and columns, each of these with its name.
struct Grid<'a> {
    title: (&'static str, Subject),
    heads: Vec<Span<'static>>,
    rows: Vec<(Span<'static>, Cells<'a>)>,
    /// How one of them is written.
    figure: fn(&Reading, &ThemePalette) -> Span<'static>,
}

impl Grid<'_> {
    /// What of it says something, in a panel of so many `columns`; the rows
    /// and the columns with nothing but 0 by their names alone.
    fn section(self, columns: u16, theme: &ThemePalette) -> Section {
        let (title, subject) = self.title;
        let title = Span::styled(title, theme.subject_title(subject));
        let mut section = Section::new(vec![title], columns);
        let says = |cell: Option<&Reading>| cell.is_some_and(|reading| reading.value != 0.0);
        let (rows, idle): (Vec<_>, Vec<_>) = self
            .rows
            .into_iter()
            .partition(|(_, cells)| cells.iter().copied().any(says));
        let mut told = Vec::new();
        let mut empty = Vec::new();
        for (place, head) in self.heads.into_iter().enumerate() {
            let cells = rows.iter().map(|(_, cells)| cells.get(place).copied());
            let cells: Cells<'_> = cells.map(Option::flatten).collect();
            if cells.iter().copied().any(says) {
                let cells = cells.into_iter().map(|cell| {
                    cell.map_or_else(Cell::default, |it| Cell::of((self.figure)(it, theme)))
                });
                told.push(Column {
                    head: Cell::of(head),
                    cells: cells.collect(),
                });
            } else if cells.iter().any(Option::is_some) {
                empty.push(head.content.into_owned());
            }
        }
        let names: Vec<Cell> = rows
            .into_iter()
            .map(|(name, _)| Cell::name(cut(&name.content, columns), name.style))
            .collect();
        tell(&mut section, &names, &told);
        let idle = idle.into_iter().map(|(name, _)| name.content.into_owned());
        for names in [empty, idle.collect()] {
            tell_nothing(&mut section, &names, theme);
        }
        section
    }
}

/// One column of a table, with a cell for each of its rows.
struct Column {
    head: Cell,
    cells: Vec<Cell>,
}

/// Puts the rows with these `names` into `section`: as many `columns` as
/// there is room for beside each other, the others under them.
fn tell(section: &mut Section, names: &[Cell], columns: &[Column]) {
    let mut left = columns;
    while !left.is_empty() {
        let fitting = (1..=left.len()).rev().find(|count| {
            let shown = left.iter().take(*count);
            let heads = shown.clone().map(|it| it.head.clone());
            let rows = names.iter().enumerate().map(|(row, name)| {
                let cells = shown.clone().map(|it| it.cells.get(row).cloned());
                let cells = cells.map(Option::unwrap_or_default);
                iter::once(name.clone()).chain(cells).collect()
            });
            let heads = iter::once(Cell::default()).chain(heads);
            section.table(heads.collect(), rows.collect())
        });
        let Some(count) = fitting else {
            return;
        };
        left = left.get(count..).unwrap_or_default();
    }
}

/// `name` in the columns that a table of so many has for it.
fn cut(name: &str, columns: u16) -> String {
    let (share, of) = NAME_SHARE;
    truncate_middle(name, usize::from(columns) * share / of)
}

/// `all 0  errors ↓, drops ↓`
fn tell_nothing(section: &mut Section, names: &[String], theme: &ThemePalette) {
    if !names.is_empty() {
        let lead = vec![Span::styled("all 0  ", theme.label_style())];
        let names = Told::plain(&names.join(", "), theme.muted_style());
        section.told(lead, &names);
    }
}

impl Reading {
    /// Its value with its unit, colored by how much that is where a level is
    /// known.
    fn figure(&self, theme: &ThemePalette) -> Span<'static> {
        let text = match self.metric {
            Metric::GpuPerformanceState => format!("P{:.0}", self.value),
            Metric::GpuThrottleTime | Metric::CpuThrottleTime | Metric::GpuErrorTime => {
                format_duration_ms(self.value)
            }
            metric => written(metric, self.value),
        };
        let level = level_of(self.metric).unwrap_or_default();
        Span::styled(text, level.style(self.value, theme))
    }

    /// The same for a table whose head names the clocks' unit.
    fn short_figure(&self, theme: &ThemePalette) -> Span<'static> {
        if self.metric.unit() == Unit::MHz {
            return theme.value(format!("{:.0}", self.value));
        }
        self.figure(theme)
    }
}

/// `max operating` of `max_operating`, nothing of `gpu` and `package:0`.
fn scope_words(scope: &str) -> String {
    if PLAIN_SCOPES.contains(&scope) || scope.starts_with("package:") {
        return String::new();
    }
    clean(scope).replace(['_', ':'], " ")
}

fn joined(start: impl Into<String>, end: &str) -> String {
    let mut words = start.into();
    if !words.is_empty() && !end.is_empty() {
        words.push(' ');
    }
    words.push_str(end);
    words
}

/// `framebuffer used` of `Framebuffer used`, `power brake` of `GPU power
/// brake`; `PCIe replays` stays as it is.
fn small(label: &str) -> String {
    let label = label.strip_prefix("GPU ").unwrap_or(label);
    let mut letters = label.chars();
    let first = letters.next();
    let is_a_word = letters
        .clone()
        .next()
        .is_some_and(|next| next.is_ascii_lowercase());
    match first {
        Some(first) if is_a_word => iter::once(first.to_ascii_lowercase())
            .chain(letters)
            .collect(),
        _ => label.to_owned(),
    }
}

/// What `name` is sorted by.
fn order(name: &str) -> Order {
    let mut order = Order::new();
    let mut rest = name;
    while !rest.is_empty() {
        let is_digit = |letter: char| letter.is_ascii_digit();
        let (words, after) = rest.split_at(rest.find(is_digit).unwrap_or(rest.len()));
        let end = after.find(|letter| !is_digit(letter));
        let (number, after) = after.split_at(end.unwrap_or(after.len()));
        order.push((words.to_owned(), number.parse().unwrap_or(0)));
        rest = after;
    }
    order
}

#[cfg(test)]
mod tests {
    use dgxtop_core::event::figures::full_name;
    use ratatui::layout::Rect;

    use super::*;
    use crate::modules::system::flow::Flow;
    use crate::modules::system::strips::Heads;
    use crate::stage::at_rest;

    /// `values` as a full reading, each with its part, metric and scope.
    fn record(values: &[(&str, Metric, &str, f64)]) -> Record {
        let values = values.iter();
        let named = values
            .map(|(part, metric, scope, value)| (full_name(part, metric.id(), scope), *value));
        Record {
            everything: named.collect(),
            ..Record::default()
        }
    }

    /// The rows of all panels in one column of so many columns.
    fn shown(record: &Record, columns: u16) -> Vec<String> {
        let theme = ThemePalette::dark();
        let area = Rect::new(0, 0, columns, 60);
        let flow = Flow::new(parts(record, columns, theme), area, 1);
        assert_eq!(flow.pages(), 1);
        let heads = Heads::of_the_system();
        let screen = at_rest(area, |canvas| flow.draw(canvas, &[area], 0, &heads, theme));
        (0..area.height).map(|row| screen.row(row)).collect()
    }

    fn row_of<'a>(rows: &'a [String], text: &str) -> &'a str {
        let row = rows.iter().find(|row| row.contains(text));
        row.unwrap_or_else(|| panic!("{text}\n{}", rows.join("\n")))
    }

    fn place_of(rows: &[String], text: &str) -> usize {
        let place = rows.iter().position(|row| row.contains(text));
        place.unwrap_or_else(|| panic!("{text}\n{}", rows.join("\n")))
    }

    /// Many of a kind are a table: a row for each by its number, a column
    /// for each figure, and what is 0 for all of them in one line.
    #[test]
    fn cores_are_a_table_in_the_order_of_their_numbers() {
        let core = |name, scope, busy, clock| {
            [
                (name, Metric::CpuUtilizationTotal, scope, busy),
                (name, Metric::CpuUtilizationSteal, scope, 0.0),
                (name, Metric::CpuFrequencyCurrent, scope, clock),
            ]
        };
        let cores = [
            core("CPU 10", "core:10", 7.0, 800.0),
            core("CPU 2", "core:2", 98.5, 5_200.0),
            core("machine", "host", 41.25, 0.0),
        ];
        let rows = shown(&record(&cores.concat()), 60);
        let places = ["machine", "CPU 2 ", "CPU 10"].map(|name| place_of(&rows, name));
        assert!(places.is_sorted(), "{rows:?}");
        let heads: Vec<&str> = row_of(&rows, "busy").split_whitespace().collect();
        assert_eq!(heads, ["│", "busy", "MHz", "│"]);
        let words: Vec<&str> = row_of(&rows, "CPU 2 ").split_whitespace().collect();
        assert_eq!(words, ["│CPU", "2", "98.5%", "5200", "│"]);
        assert!(row_of(&rows, "all 0").contains("all 0  steal"), "{rows:?}");
    }

    /// The GPUs stand beside each other, each reason that limits their
    /// clocks in words.
    #[test]
    fn gpus_are_compared_row_by_row() {
        let gpu = |name, heat, reasons| {
            [
                (name, Metric::GpuTemperature, "gpu", heat),
                (name, Metric::GpuPcieReplays, "gpu", 0.0),
                (name, Metric::GpuTemperatureThreshold, "max_operating", 88.0),
                (name, Metric::GpuPerformanceState, "gpu", 2.0),
                (name, Metric::GpuThrottleTime, "power_brake", 179_507_941.0),
                (name, Metric::GpuThrottleReasons, "gpu", reasons),
            ]
        };
        let gpus = [gpu("GPU 0", 47.0, 1_028.0), gpu("GPU 1", 64.0, 0.0)];
        let rows = shown(&record(&gpus.concat()), 66);
        let words = |text: &str| {
            let row = row_of(&rows, text).trim_matches('│');
            row.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(words("heat"), ["heat", "47°C", "64°C"]);
        assert_eq!(words("performance"), ["performance", "state", "P2", "P2"]);
        let held = row_of(&rows, "held back by power brake");
        assert!(held.contains("2d 1h"), "{held}");
        let threshold = row_of(&rows, "heat limit max operating");
        assert_eq!(threshold.matches("88°C").count(), 2, "{threshold}");
        let limited = row_of(&rows, "GPU 0 held back by");
        assert!(limited.contains("power cap, voltage limit"), "{limited}");
        assert!(row_of(&rows, "GPU 1 held back by").contains("nothing"));
        assert!(row_of(&rows, "all 0").contains("PCIe replays"));
    }

    /// Who waited stands once, with a column for each time that was looked
    /// at.
    #[test]
    fn waiting_is_a_table_of_who_and_how_long() {
        let machine = |metric, value| ("machine", metric, "host", value);
        let rows = shown(
            &record(&[
                machine(Metric::IoPressureSomeAvg10, 1.94),
                machine(Metric::IoPressureSomeAvg60, 5.25),
                machine(Metric::IoPressureSomeAvg300, 8.88),
                machine(Metric::CpuPressureSomeAvg10, 0.0),
            ]),
            66,
        );
        let heads = row_of(&rows, "10 s");
        assert!(heads.contains("1 min  5 min"), "{heads}");
        let waited = row_of(&rows, "I/O some tasks");
        for text in ["1.94%", "5.25%", "8.88%"] {
            assert!(waited.contains(text), "{waited}");
        }
        assert!(row_of(&rows, "all 0").contains("CPU some tasks"));
        assert!(!rows.concat().contains("pressure"), "{rows:?}");
    }

    /// Drives without any work are named together, not each in a row of 0.
    #[test]
    fn what_did_nothing_is_only_named() {
        let drive = |name, busy, wait| {
            [
                (name, Metric::DiskBusy, "device", busy),
                (name, Metric::DiskAwait, "device", wait),
            ]
        };
        let drives = [
            drive("sda", 0.0, 0.0),
            drive("sdb", 12.0, 0.0),
            drive("sdc", 0.0, 0.0),
        ];
        let rows = shown(&record(&drives.concat()), 66);
        assert!(row_of(&rows, "sdb").contains("12.0%"));
        assert!(row_of(&rows, "all 0  wait").contains("wait"));
        row_of(&rows, "all 0  sda, sdc");
        assert_eq!(rows.concat().matches("sda").count(), 1);
    }

    /// A table with more columns than there is room for goes on under
    /// itself: nothing of it is left out.
    #[test]
    fn a_table_that_is_too_wide_goes_on_under_itself() {
        let drive = |name| {
            [
                (name, Metric::DiskBusy, "device", 98.0),
                (name, Metric::DiskReadBps, "device", 1.5e9),
                (name, Metric::DiskWriteBps, "device", 425_984.0),
                (name, Metric::DiskAwait, "device", 0.2),
                (name, Metric::DiskReadIops, "device", 134_544.0),
                (name, Metric::DiskWriteIops, "device", 110.0),
            ]
        };
        let record = record(&[drive("nvme0n1"), drive("sda")].concat());
        for (columns, tables) in [(90, 1), (60, 2), (30, 3)] {
            let rows = shown(&record, columns);
            let named = rows.iter().filter(|row| row.contains("nvme0n1"));
            assert_eq!(named.count(), tables, "{columns}: {rows:?}");
            for text in ["1.4 GiB/s", "416 KiB/s", "0.20 ms", "134544/s", "110/s"] {
                row_of(&rows, text);
            }
        }
    }

    /// The rest stands by its name; a figure that this version does not know
    /// keeps the name it was written with.
    #[test]
    fn what_there_is_one_of_stands_by_its_name() {
        let mut record = record(&[
            ("machine", Metric::CpuLoad1m, "host", 12.43),
            ("RAM", Metric::MemoryAvailable, "system", 4e9),
            ("RAM", Metric::MemoryBuffers, "system", 4e8),
            ("RAM module 1", Metric::BoardTemperature, "device", 49.5),
            ("CPU package 0", Metric::CpuTemperatureCore, "core:8", 63.0),
            (
                "CPU package 0",
                Metric::CpuTemperatureCluster,
                "cluster:0p",
                65.0,
            ),
            ("CPU package 0", Metric::CpuPowerCluster, "cluster:e", 4.5),
        ]);
        let unknown = "GPU 0 · gpu.of.tomorrow · gpu";
        record.everything.insert(unknown.to_owned(), 7.0);
        let rows = shown(&record, 66);
        for text in [
            "load 1m  12.4",
            "RAM available  3.7 GiB",
            "buffers        381 MiB",
            "CPU core 8         63°C",
            "CPU 0p heat        65°C",
            "CPU e power        4.5 W",
            "RAM module 1 heat  50°C",
            "GPU 0 · gpu.of.tomorrow · gpu  7",
        ] {
            row_of(&rows, text);
        }
        let titles = ["Machine", "Memory", "Sensors", "Other readings"];
        assert!(titles.map(|title| place_of(&rows, title)).is_sorted());
        assert_eq!(parts(&Record::default(), 66, ThemePalette::dark()).len(), 0);
    }

    #[test]
    fn numbers_in_names_are_sorted_as_numbers() {
        let mut names = ["sdb1", "nvme0n1p10", "sda", "nvme0n1p2", "nvme0n1", ""];
        names.sort_by_cached_key(|name| order(name));
        assert_eq!(
            names,
            ["", "nvme0n1", "nvme0n1p2", "nvme0n1p10", "sda", "sdb1"]
        );
        assert_eq!(small("Framebuffer used"), "framebuffer used");
        assert_eq!(small("GPU power peak"), "power peak");
        assert_eq!(small("PCIe replays"), "PCIe replays");
        assert_eq!(small("SM clock"), "SM clock");
        assert_eq!(small(""), "");
    }
}
