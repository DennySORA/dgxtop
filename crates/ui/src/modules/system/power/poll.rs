//! What one poll of the fast recorder read: each device on its own clock,
//! with every sample its driver returned, and what the others read last.

use std::collections::{BTreeMap, BTreeSet};

use dgxtop_core::event::power::{Cpu, Frame, Gpu, Limit, Rail};
use dgxtop_core::num::ToF64Lossy;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::{called, part};
use crate::format::{clean, format_duration_ms, format_local_second};
use crate::modules::system::events::{timestamp, utc_ns};
use crate::modules::system::sections::{Cell, Section};
use crate::state::PowerInspection;
use crate::theme::{Subject, ThemePalette};

/// The keys that go along the polls, the most needed first.
const KEYS: &[&str] = &[
    "Enter back",
    ",/. poll",
    "[/] 1 s",
    "Home/End ends",
    "y copy",
];

/// All that the poll looked into read, in `columns` with borders.
pub(super) fn section(
    inspected: &PowerInspection,
    columns: u16,
    offset_s: i32,
    theme: &ThemePalette,
) -> Section {
    let frames = &inspected.trace.frames;
    let place = format!("Poll {} of {}", inspected.index + 1, frames.len());
    let mut title = vec![Span::styled(place, theme.subject_title(Subject::Power))];
    if let Some(number) = inspected.event {
        title.push(theme.aside(format!(" · #{number}")));
    }
    let mut section = Section::new(title, columns).keys(KEYS);
    let Some(frame) = frames.get(inspected.index) else {
        return section;
    };
    section.row(vec![Span::styled(
        timestamp(frame.at_ms, offset_s),
        theme.text_style().add_modifier(Modifier::BOLD),
    )]);
    let gpus = frame
        .gpu
        .iter()
        .flat_map(|gpu| of_gpu(gpu, offset_s, theme));
    // In the order of the charts and of the limits beside them.
    let mut limits: Vec<&Limit> = frame.limits.iter().collect();
    limits.sort_by(|left, right| left.name.cmp(&right.name));
    let limits = limits.into_iter().map(|limit| {
        let watts = theme.value(format!("{:.2} W", limit.watts));
        (part(&limit.name, theme), vec![theme.aside("limit "), watts])
    });
    let mut rails: Vec<&Rail> = frame.rails.iter().collect();
    rails.sort_by(|left, right| left.name.cmp(&right.name));
    let rows = frame.cpu.iter().map(|cpu| of_cpu(cpu, theme));
    let rows = rows
        .chain(gpus)
        .chain(rails.into_iter().map(|rail| of_rail(rail, theme)));
    let rows: Vec<Read> = rows.chain(limits).collect();
    let names = rows.iter().map(|(name, _)| name.width()).max().unwrap_or(0);
    for (name, mut told) in rows {
        let after = Span::raw(" ".repeat(names - name.width() + 2));
        told.splice(0..0, [name, after]);
        section.row(told);
    }
    for issue in &frame.issues {
        let issue = Span::styled(clean(issue), Style::new().fg(theme.warning));
        section.row(vec![issue]);
    }
    section
}

/// What each other part read last before the poll looked into, and how long
/// before it: every device answers on its own clock, so one poll seldom has
/// them all.
pub(super) fn earlier(
    inspected: &PowerInspection,
    columns: u16,
    theme: &ThemePalette,
) -> Option<Section> {
    let frames = inspected.trace.frames.split_at_checked(inspected.index);
    let (before, rest) = frames?;
    let poll = rest.first()?;
    let read: BTreeSet<Place<'_>> = readings(poll).map(|reading| reading.of).collect();
    let others = before.iter().flat_map(readings);
    let others = others.filter(|reading| !read.contains(&reading.of));
    // Of a part the last one stays.
    let last: BTreeMap<Place<'_>, Reading<'_>> =
        others.map(|reading| (reading.of, reading)).collect();
    let rows = last.into_values().map(|reading| {
        let before_us = poll.at_ms.saturating_mul(1_000) - reading.at_us;
        let before = format_duration_ms(before_us.max(0).to_f64_lossy() / 1_000.0);
        let (_, name) = reading.of;
        vec![
            Cell::name(called(name), Style::new().fg(theme.part_color(name))),
            Cell::of(reading.figure.span(theme)),
            Cell::figures(&before, theme.muted_style()),
        ]
    });
    let title = Span::styled(
        "Last readings before it",
        theme.subject_title(Subject::Power),
    );
    let mut section = Section::new(vec![title], columns);
    let head = |words| Cell::figures(words, theme.label_style());
    let heads = vec![Cell::default(), head("read"), head("before")];
    section.table(heads, rows.collect()).then_some(section)
}

/// Where a part stands among the others, and its name: the CPU, the GPUs,
/// the voltages.
type Place<'a> = (u8, &'a str);

/// The last that a poll read of a part.
#[derive(Clone, Copy)]
struct Reading<'a> {
    of: Place<'a>,
    figure: Figure,
    at_us: i64,
}

#[derive(Clone, Copy)]
enum Figure {
    Watts(f64),
    Volts { volts: f64, is_off: bool },
}

impl Figure {
    fn span(self, theme: &ThemePalette) -> Span<'static> {
        match self {
            Self::Watts(watts) => theme.value(format!("{watts:.1} W")),
            Self::Volts { volts, is_off } => {
                let style = if is_off {
                    theme.danger_style()
                } else {
                    theme.text_style()
                };
                Span::styled(format!("{volts:.3} V"), style)
            }
        }
    }
}

fn readings(frame: &Frame) -> impl Iterator<Item = Reading<'_>> {
    let polled_us = frame.at_ms.saturating_mul(1_000);
    let cpus = frame.cpu.iter().map(move |cpu| Reading {
        of: (0, &cpu.name),
        figure: Figure::Watts(cpu.watts),
        at_us: polled_us,
    });
    let gpus = frame.gpu.iter().filter_map(|gpu| {
        let (at_us, watts) = *gpu.samples.last()?;
        Some(Reading {
            of: (1, &gpu.name),
            figure: Figure::Watts(watts),
            at_us,
        })
    });
    let rails = frame.rails.iter().map(move |rail| Reading {
        of: (2, &rail.name),
        figure: Figure::Volts {
            volts: rail.volts,
            is_off: rail.warning(),
        },
        at_us: polled_us,
    });
    cpus.chain(gpus).chain(rails)
}

/// The name of a part, and what was read of it.
type Read = (Span<'static>, Vec<Span<'static>>);

/// `CPU  95.00 W over 100.00 ms`
fn of_cpu(cpu: &Cpu, theme: &ThemePalette) -> Read {
    let mut told = vec![theme.value(format!("{:.2} W", cpu.watts))];
    if cpu.interval_ms > 0.0 {
        told.push(theme.aside(format!(" over {:.2} ms", cpu.interval_ms)));
    }
    (part(&cpu.name, theme), told)
}

/// `GPU 0  351.250 W at 20:37:31.050000`, a row for every sample that its
/// driver had.
fn of_gpu(gpu: &Gpu, offset_s: i32, theme: &ThemePalette) -> Vec<Read> {
    if gpu.samples.is_empty() {
        let none = Span::styled("no new driver samples", theme.muted_style());
        return vec![(part(&gpu.name, theme), vec![none])];
    }
    let samples = gpu.samples.iter().enumerate();
    let samples = samples.map(|(at, &(us, watts))| {
        let name = if at == 0 {
            part(&gpu.name, theme)
        } else {
            Span::default()
        };
        let time = format_local_second(utc_ns(us.div_euclid(1_000)), offset_s);
        let mut told = vec![
            theme.value(format!("{watts:.3} W")),
            theme.aside(format!(" at {time}.{:06}", us.rem_euclid(1_000_000))),
        ];
        if gpu.instant {
            told.push(theme.aside(" · instant field"));
        }
        (name, told)
    });
    samples.collect()
}

/// `+12 V  12.096 V · within 11.424 – 12.576`, and an alarm of its sensor.
fn of_rail(rail: &Rail, theme: &ThemePalette) -> Read {
    let style = if rail.warning() {
        theme.danger_style()
    } else {
        theme.text_style()
    };
    let mut told = vec![Span::styled(format!("{:.3} V", rail.volts), style)];
    let within = match (rail.low, rail.high) {
        (Some(low), Some(high)) => Some(format!(" · within {low:.3} – {high:.3}")),
        (Some(low), None) => Some(format!(" · not below {low:.3}")),
        (None, Some(high)) => Some(format!(" · not above {high:.3}")),
        (None, None) => None,
    };
    told.extend(within.map(|within| theme.aside(within)));
    if rail.alarm == Some(true) {
        told.push(Span::styled(" · alarm", theme.danger_style()));
    }
    (part(&rail.name, theme), told)
}
