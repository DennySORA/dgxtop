//! What is known of one event: what it means, which part the traces speak
//! for, where it was, what the system wrote that tells of it, and the
//! machine's last minutes. What only a program would read is left to the
//! export and to `y` (D-182).

use dgxtop_core::event::clues::{Clue, verdict};
use dgxtop_core::event::figures::{Column as Figure, Kept, Record};
use dgxtop_core::event::problems::Problem;
use dgxtop_core::event::trace::{Trace, Versions};
use dgxtop_core::event::{EventKind, EventsView, Logged, span_words};
use dgxtop_core::metric::{Metric, Unit};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{kind_color, told, utc_ns};
use crate::color::Rgb;
use crate::format::{
    clean, format_local_datetime, format_local_second, format_value, truncate_to_width, wrap_words,
};
use crate::modules::Show;
use crate::modules::power::voltage_plot;
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{ARROWS_TURN, Chart, RowCursor, draw_divider, page_tails};

/// Columns before the values under a heading.
const INDENT: usize = 2;
/// The columns of a fact's name: `search for`.
const FACT_NAME: usize = 12;
/// The name of a figure, its lowest and highest or its last value.
const FIGURE_NAME: u16 = 23;
const FIGURE_VALUE: u16 = 24;
/// The system's lines shown under a list, and of an opened event.
const MOST_LINES: usize = 6;
const MOST_LINES_OPENED: usize = 24;
/// Callers and waiting programs that are named.
const MOST_CALLERS: usize = 4;
const MOST_WAITING: usize = 6;

/// What the record shows first, the rest is in what `y` copies.
pub(in crate::modules) const FIGURES: [(Metric, Kept, &str); 19] = [
    (Metric::HostPowerTotal, Kept::Highest, "power"),
    (Metric::CpuPowerPackage, Kept::Highest, "power"),
    (Metric::GpuPowerPeak, Kept::Highest, "power peak"),
    (Metric::GpuPowerJump, Kept::Highest, "power jump"),
    (Metric::GpuPowerDraw, Kept::Highest, "power"),
    (Metric::CpuUtilizationTotal, Kept::Highest, "busy"),
    (Metric::GpuUtilizationCompute, Kept::Highest, "busy"),
    (Metric::BoardVoltage, Kept::Lowest, "lowest"),
    (Metric::BoardVoltage, Kept::Highest, "highest"),
    (Metric::CpuTemperaturePackage, Kept::Highest, "temperature"),
    (Metric::SocTemperature, Kept::Highest, "temperature"),
    (Metric::GpuTemperature, Kept::Highest, "temperature"),
    (Metric::BoardTemperature, Kept::Highest, "temperature"),
    (Metric::DiskTemperature, Kept::Highest, "temperature"),
    (Metric::MemoryAvailable, Kept::Lowest, "free"),
    (Metric::GpuMemoryFbUsed, Kept::Highest, "memory"),
    (Metric::GpuClockGraphics, Kept::Highest, "clock"),
    (Metric::CpuPowerLimit, Kept::Last, "power limit"),
    (Metric::GpuPowerLimit, Kept::Last, "power limit"),
];

/// One row of what is known of an event.
pub(super) enum Detail {
    Text(Line<'static>),
    Bars {
        name: String,
        color: Rgb,
        unit: Unit,
        bars: Vec<Option<f64>>,
        value: String,
    },
}

impl Detail {
    pub(super) fn draw(self, canvas: &mut Canvas<'_>, row: Rect, theme: &ThemePalette) {
        match self {
            Self::Text(line) => canvas.line(row, &line),
            Self::Bars {
                name,
                color,
                unit,
                mut bars,
                value,
            } => {
                let indent = saturate_u16(INDENT);
                let left = Rect {
                    x: row.x + indent,
                    width: FIGURE_NAME.min(row.width.saturating_sub(indent)),
                    ..row
                };
                let style = theme.gpu_style(&name, theme.label_style());
                canvas.write(left, &name, style);
                let free = row.width.saturating_sub(indent + FIGURE_NAME);
                let value_width = FIGURE_VALUE.min(free);
                let plot = Rect {
                    x: left.right(),
                    width: free - value_width,
                    ..row
                };
                if plot.width > 0 && unit == Unit::Volts {
                    voltage_plot(canvas, plot, &mut bars, theme, false);
                } else if plot.width > 0 {
                    let full = (unit == Unit::Percent).then_some(100.0);
                    let chart = Chart::of_bars(&bars, None, color).max(full);
                    chart.draw(canvas, plot);
                }
                let right = Rect {
                    x: (plot.right() + 2).min(row.right()),
                    width: value_width.saturating_sub(2),
                    ..row
                };
                canvas.write(right, &value, theme.text_style());
            }
        }
    }
}

/// What is known of the latest event of a trouble, in rows of a `width`.
pub(super) struct Details<'a> {
    problem: &'a Problem,
    logged: &'a Logged,
    view: &'a EventsView,
    offset_s: i32,
    width: usize,
    theme: &'a ThemePalette,
}

impl<'a> Details<'a> {
    pub(super) fn of(problem: &'a Problem, show: &Show<'a>, width: usize) -> Option<Self> {
        Some(Self {
            problem,
            logged: show.model.events.latest(problem)?,
            view: &show.model.events,
            offset_s: show.model.utc_offset_s,
            width,
            theme: show.theme,
        })
    }

    /// All of it, a page at a time.
    pub(super) fn draw_pages(&self, canvas: &mut Canvas<'_>, area: Rect, page: usize) {
        let details = self.rows(true);
        let mut rows = RowCursor::new(area);
        let first = if details.len() > usize::from(area.height) {
            let Some(divider) = rows.next_row() else {
                return;
            };
            let shown = usize::from(rows.remaining()).max(1);
            let count = details.len().div_ceil(shown);
            let page = page.min(count - 1);
            let tails = page_tails((page, count), Vec::new(), "part", ARROWS_TURN);
            draw_divider(canvas, divider, &tails, self.theme);
            canvas.pages(page, count - 1 - page);
            page * shown
        } else {
            0
        };
        for detail in details.into_iter().skip(first) {
            let Some(row) = rows.next_row() else { return };
            detail.draw(canvas, row, self.theme);
        }
    }

    /// What there is to tell; `whole` when it has the view to itself.
    pub(super) fn rows(&self, whole: bool) -> Vec<Detail> {
        let (theme, event) = (self.theme, &self.logged.event);
        let mut rows = vec![self.head()];
        let told = told(self.problem, self.logged);
        self.text(&mut rows, &told, 0, theme.text_style());
        let meaning = self.logged.kind.meaning();
        self.text(&mut rows, meaning, 0, theme.muted_style());
        for (name, value) in self.place() {
            self.fact(&mut rows, name, &value);
        }
        if let Some(verdict) = verdict(&event.clues) {
            rows.push(Detail::Text(Line::from(vec![
                Span::styled("suspect  ", theme.label_style()),
                Span::styled(verdict, Style::new().fg(theme.warning)),
            ])));
        }
        for clue in &event.clues {
            self.text(&mut rows, &clue_text(clue), INDENT, theme.text_style());
        }
        self.power_evidence(&mut rows);
        for (name, value) in self.facts() {
            self.fact(&mut rows, name, &value);
        }
        self.lines(&mut rows, whole);
        if let Some(record) = &event.record {
            self.record(&mut rows, record);
        }
        rows
    }

    fn power_evidence(&self, rows: &mut Vec<Detail>) {
        let event = &self.logged.event;
        let style = self.theme.text_style();
        if let Some(change) = &event.limit_change {
            let at = |ms| super::timestamp(ms, self.offset_s);
            self.fact(
                rows,
                "last seen",
                &format!("{} W at {}", change.before_w, at(change.previous_ms)),
            );
            self.fact(
                rows,
                "observed",
                &format!("{} W at {}", change.after_w, at(change.observed_ms)),
            );
            self.fact(rows, "source", &change.source);
            self.fact(rows, "device", &change.id);
        }
        let comparison = self.view.comparison.lines(self.logged);
        if !comparison.is_empty() {
            self.heading(rows, "Compare stops");
            for line in comparison {
                self.text(rows, &clean(&line), INDENT, style);
            }
        }
        if let Some(trace) = event
            .power
            .as_ref()
            .filter(|trace| !trace.frames.is_empty())
        {
            self.heading(rows, "Fast power · p inspect samples");
            for line in trace.lines() {
                self.text(rows, &clean(&line), INDENT, style);
            }
        } else if self.logged.kind == EventKind::SuddenStop {
            self.text(
                rows,
                "No fast power samples for this stop.",
                0,
                self.theme.muted_style(),
            );
        }
    }

    /// `standstill  #5580  2026-12-26 16:32:55 – 16:44:53  212 times  kept
    /// for good`
    fn head(&self) -> Detail {
        let (theme, problem, event) = (self.theme, self.problem, &self.logged.event);
        let kind = problem.kind;
        let mut at = format_local_datetime(utc_ns(problem.first_ms), self.offset_s);
        if problem.last_ms != problem.first_ms {
            let day = |ms: i64| (ms + i64::from(self.offset_s) * 1_000).div_euclid(86_400_000);
            let last = utc_ns(problem.last_ms);
            let last = if day(problem.last_ms) == day(problem.first_ms) {
                format_local_second(last, self.offset_s)
            } else {
                format_local_datetime(last, self.offset_s)
            };
            at = format!("{at} – {last}");
        }
        let mut line = Vec::new();
        if event.is_of_the_driver(kind) {
            line.push(Span::styled("◆ ", Style::new().fg(theme.accent)));
        }
        let title = Style::new().fg(kind_color(kind, theme));
        line.push(Span::styled(kind.title(), title));
        let times = (problem.times > 1).then(|| format!("{} times", problem.times));
        let told = [Some(format!("#{}", self.logged.number)), Some(at), times];
        let told = told
            .into_iter()
            .flatten()
            .map(|it| (it, theme.text_style()));
        let kept = format!("kept {}", kind.keep().words());
        // Each a part of its own, so a narrow row leaves whole ones out.
        for (part, style) in told.chain([(kept, theme.muted_style())]) {
            line.extend([Span::raw("  "), Span::styled(part, style)]);
        }
        Detail::Text(Line::from(line))
    }

    /// Where it was, as the kernel's own report tells.
    fn place(&self) -> Vec<(&'static str, String)> {
        let Some(trace) = &self.logged.event.trace else {
            return Vec::new();
        };
        vec![
            ("where", trace.place()),
            ("called by", trace.callers(MOST_CALLERS)),
            ("program", program(trace)),
            ("waiting", waiting(trace)),
        ]
    }

    /// What somebody needs who looks for the cause.
    fn facts(&self) -> [(&'static str, String); 3] {
        let (kind, event) = (self.logged.kind, &self.logged.event);
        let tracker = event.tracker(kind).unwrap_or_default();
        [
            ("versions", versions(&event.versions)),
            ("search for", event.search(kind).unwrap_or_default()),
            ("report to", tracker.to_owned()),
        ]
    }

    /// Nothing where the value is not known.
    fn fact(&self, rows: &mut Vec<Detail>, name: &'static str, value: &str) {
        if value.is_empty() {
            return;
        }
        let width = self.width.saturating_sub(FACT_NAME);
        let names = std::iter::once(name).chain(std::iter::repeat(""));
        for (name, line) in names.zip(wrap_words(&clean(value), width)) {
            rows.push(Detail::Text(Line::from(vec![
                Span::styled(format!("{name:FACT_NAME$}"), self.theme.label_style()),
                Span::styled(line, self.theme.text_style()),
            ])));
        }
    }

    /// What the system wrote that tells of it, the driver's own words in a
    /// color of theirs.
    fn lines(&self, rows: &mut Vec<Detail>, whole: bool) {
        let (theme, event) = (self.theme, &self.logged.event);
        let most = if whole { MOST_LINES_OPENED } else { MOST_LINES };
        let telling = event.telling_lines(self.logged.kind);
        let shown = telling.len().min(most);
        let all = event.lines.len();
        if shown == 0 {
            return;
        }
        let mut heading = vec![Span::styled("what the system wrote", theme.label_style())];
        if shown < all {
            let rest = format!("  {shown} of {all} lines, y copies them all");
            heading.push(Span::styled(rest, theme.muted_style()));
        }
        rows.push(Detail::Text(Line::from(heading)));
        for line in telling.into_iter().take(shown) {
            let style = if is_of_nvidia(line) {
                Style::new().fg(theme.accent)
            } else {
                theme.text_style()
            };
            self.text(rows, clean(line).trim(), INDENT, style);
        }
    }

    fn heading(&self, rows: &mut Vec<Detail>, text: &str) {
        let heading = Span::styled(text.to_owned(), self.theme.label_style());
        rows.push(Detail::Text(Line::from(heading)));
    }

    fn text(&self, rows: &mut Vec<Detail>, text: &str, indent: usize, style: Style) {
        let before = " ".repeat(indent);
        for line in wrap_words(text, self.width.saturating_sub(indent)) {
            let line = Span::styled(format!("{before}{line}"), style);
            rows.push(Detail::Text(Line::from(line)));
        }
    }

    /// The machine's last minutes, a row for each figure, and who worked.
    fn record(&self, rows: &mut Vec<Detail>, record: &Record) {
        let (Some((first_ms, _)), Some((last_ms, _))) = (record.rows.first(), record.rows.last())
        else {
            return;
        };
        let clock = |ms: i64| format_local_second(utc_ns(ms), self.offset_s);
        let title = format!(
            "the machine from {} to {}",
            clock(*first_ms),
            clock(*last_ms)
        );
        self.heading(rows, &title);
        let room = self
            .width
            .saturating_sub(INDENT + usize::from(FIGURE_NAME + FIGURE_VALUE));
        for (metric, kept, words) in FIGURES {
            let of_metric = record
                .series(metric)
                .filter(|(column, _)| column.kept == kept);
            for (column, values) in of_metric {
                rows.extend(self.figure((column, words), &values, room * 2));
            }
        }
        if !record.programs.is_empty() {
            self.heading(rows, "the busiest programs at the end");
        }
        for program in &record.programs {
            self.text(rows, &clean(program), INDENT, self.theme.text_style());
        }
    }

    fn figure(
        &self,
        (column, words): (&Figure, &str),
        values: &[(i64, f64)],
        bars: usize,
    ) -> Option<Detail> {
        let (_, last) = values.last()?;
        let figures = values.iter().map(|(_, value)| *value);
        let (word, most) = match column.kept {
            Kept::Last => ("last", *last),
            Kept::Lowest => ("lowest", figures.reduce(f64::min)?),
            Kept::Highest => ("highest", figures.reduce(f64::max)?),
        };
        let unit = column.metric.unit();
        let name = format!("{} {words}", clean(&column.part));
        let theme = self.theme;
        let color = theme.gpu_label_color(&column.part).unwrap_or(theme.primary);
        let reading = if unit == Unit::Volts {
            format!("{most:.3} V")
        } else {
            format_value(most, unit)
        };
        Some(Detail::Bars {
            name: truncate_to_width(&name, usize::from(FIGURE_NAME) - 1),
            color: Rgb::from(color),
            unit,
            bars: even(values, bars, column.kept),
            value: format!("{word} {reading}"),
        })
    }
}

/// `blender 4242 · keeps CPU 15 busy · 10 min`
fn program(trace: &Trace) -> String {
    if trace.program.is_empty() {
        return String::new();
    }
    let pid = trace.pid.map(|pid| format!(" {pid}"));
    let does = trace
        .cpu
        .map_or_else(|| "waits".to_owned(), |cpu| format!("keeps CPU {cpu} busy"));
    let told = format!("{}{} · {does}", trace.program, pid.unwrap_or_default());
    match i64::try_from(trace.seconds) {
        Ok(seconds) if seconds > 0 => format!("{told} · {}", span_words(seconds)),
        _ => told,
    }
}

/// `chrome 63×, nvidia-smi 20×, 3 more`: those told of most first.
fn waiting(trace: &Trace) -> String {
    let mut waiting: Vec<_> = trace.waiting.iter().collect();
    waiting.sort_by_key(|(_, times)| std::cmp::Reverse(**times));
    let more = waiting.len().saturating_sub(MOST_WAITING);
    let named = waiting.into_iter().take(MOST_WAITING);
    let named = named.map(|(name, times)| match times {
        1 => name.clone(),
        times => format!("{name} {times}×"),
    });
    let more = (more > 0).then(|| format!("{more} more"));
    named.chain(more).collect::<Vec<_>>().join(", ")
}

/// `NVIDIA 620.85.02 (open) · kernel 6.12.122+deb13-amd64`
fn versions(versions: &Versions) -> String {
    let driver = versions.driver().map(|driver| format!("NVIDIA {driver}"));
    let kernel = Some(versions.kernel.as_str()).filter(|kernel| !kernel.is_empty());
    let kernel = kernel.map(|kernel| format!("kernel {kernel}"));
    let known = driver.into_iter().chain(kernel);
    known.collect::<Vec<_>>().join(" · ")
}

fn is_of_nvidia(line: &str) -> bool {
    line.contains("NVRM") || line.contains("[nvidia") || line.trim().starts_with("nvidia")
}

/// `it was hot → cooling → less the software`
fn clue_text(clue: &Clue) -> String {
    let parts = |speaks_for: bool| {
        let parts = clue.weighs.iter();
        let parts = parts.filter(|(_, weight)| (*weight > 0) == speaks_for);
        let words: Vec<_> = parts.map(|(part, _)| part.words()).collect();
        words.join(", ")
    };
    let (likely, unlikely) = (parts(true), parts(false));
    let mut told = clean(&clue.seen);
    if !likely.is_empty() {
        told = format!("{told} → {likely}");
    }
    if !unlikely.is_empty() {
        told = format!("{told} → less the {unlikely}");
    }
    told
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
        of_step.reduce(match kept {
            Kept::Last => |_, next| next,
            Kept::Lowest => f64::min,
            Kept::Highest => f64::max,
        })
    });
    bars.collect()
}
