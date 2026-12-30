//! What the pages of the machine have in common (D-187, D-192): a reading as
//! it is now, its course over the time chosen and the most it was, in rows at
//! the left, and at the right in words what no chart tells. The
//! [`super::load`] page says how busy the machine is, the [`super::machine`]
//! page how warm that makes it and what it is.

use dgxtop_core::entity::attributes;
use dgxtop_core::metric::Unit;
use dgxtop_core::view::{
    HistoryChartKind, HistoryChartView, HistoryView, MetricCell, SystemView, TimeAxis,
    system_plot_columns,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

use super::facts::{Fact, Facts};
use super::flow::{Part, draw_panes};
use super::strips::{Columns, Group, Heads, Scale, Strip, chart_of, part_name, told_of};
use super::time_row;
use crate::format::{clean, display_width, format_scale_top, format_value, value_text};
use crate::modules::Show;
use crate::modules::figures::NOT_READ;
use crate::modules::history::axis::{Tick, clock_ticks};
use crate::scene::Canvas;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{RowCursor, Tail, draw_empty_panel};

/// A page of the machine: the row of times over its charts and its words.
pub(super) struct Page {
    /// Its panel while nothing is read yet.
    pub title: &'static str,
    pub columns: Columns,
    pub charts: fn(&Readings<'_>) -> Vec<Group>,
    pub words: fn(&Readings<'_>) -> Vec<Facts>,
}

impl Page {
    /// Draws it into `area`; what there is to say of its other parts.
    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) -> Vec<Tail> {
        let mut rows = RowCursor::new(area);
        if let Some(row) = rows.next_row() {
            time_row::draw(canvas, row, None, show);
        }
        let Some(body) = rows.rest() else {
            return Vec::new();
        };
        let Some(system) = show.model.modules.system.as_deref() else {
            draw_empty_panel(canvas, body, self.title, NOT_READ, show.theme);
            return Vec::new();
        };
        let readings = Readings {
            system,
            kernel: show.model.header.kernel.as_deref(),
            history: show.model.modules.history.as_deref(),
            columns: self.columns,
            theme: show.theme,
        };
        let words = (self.words)(&readings).into_iter().map(Part::Facts);
        let panes = ((self.charts)(&readings), words.collect());
        let drawn = Drawn::of(readings.history.map(|history| &history.axis), area.width);
        let heads = Heads {
            columns: self.columns,
            ..drawn.as_ref()
        };
        draw_panes(canvas, body, panes, &heads, show)
    }
}

/// What the plots of a page show, and what its columns are called.
pub(super) struct Drawn {
    ticks: Vec<Tick>,
    now: &'static str,
}

impl Drawn {
    pub(super) fn of(axis: Option<&TimeAxis>, columns: u16) -> Self {
        let plot = system_plot_columns(columns);
        Self {
            ticks: axis.map_or_default(|axis| clock_ticks(axis, plot)),
            now: if axis.is_some_and(TimeAxis::is_earlier) {
                "last"
            } else {
                "now"
            },
        }
    }

    pub(super) const fn as_ref(&self) -> Heads<'_> {
        Heads {
            now: self.now,
            ticks: self.ticks.as_slice(),
            ..Heads::of_the_system()
        }
    }
}

/// What a row is called, and the color of its bars where no level is known.
pub(super) struct Named {
    pub name: Vec<Span<'static>>,
    pub color: Color,
}

impl Named {
    /// A part of the machine in its color.
    pub(super) fn part(name: &str, theme: &ThemePalette) -> Self {
        let name = clean(name);
        Self {
            color: theme.part_color(&name),
            name: part_name(name, theme),
        }
    }

    /// `nvme0n1 busy`: what is told of a part, which has the bars in its
    /// color.
    pub(super) fn of_part(name: &str, word: &'static str, theme: &ThemePalette) -> Self {
        let color = theme.part_color(name);
        let part = Span::styled(clean(name), Style::new().fg(color));
        Self {
            name: told_of(part, (word, theme.label_style())),
            color,
        }
    }

    /// `nvme0n1 read`: one direction of a part, which has a color of its
    /// own.
    pub(super) fn flow(
        name: &str,
        (word, color): (&'static str, Color),
        theme: &ThemePalette,
    ) -> Self {
        let part = Style::new().fg(theme.part_color(name));
        let part = Span::styled(clean(name), part);
        Self {
            name: told_of(part, (word, Style::new().fg(color))),
            color,
        }
    }
}

/// The machine as it is read now, and what is recorded of it.
pub(super) struct Readings<'a> {
    pub system: &'a SystemView,
    pub kernel: Option<&'a str>,
    pub history: Option<&'a HistoryView>,
    pub columns: Columns,
    pub theme: &'static ThemePalette,
}

impl Readings<'_> {
    /// What is recorded of `subject`, over the time shown.
    pub(super) fn recorded(
        &self,
        kind: HistoryChartKind,
        subject: &str,
    ) -> Option<&HistoryChartView> {
        let mut charts = self.history?.charts.iter();
        charts.find(|chart| chart.kind == kind && chart.subject == subject)
    }

    pub(super) fn is_earlier(&self) -> bool {
        self.history
            .is_some_and(|history| history.axis.is_earlier())
    }

    /// What a row says now: the reading, or of a time that is over the last
    /// value it had.
    pub(super) fn told(
        &self,
        cell: &MetricCell,
        recorded: Option<&HistoryChartView>,
    ) -> (String, Option<f64>) {
        if !self.is_earlier() {
            return (value_text(cell), cell.value_f64());
        }
        let last = recorded.and_then(|chart| chart.means.iter().rev().copied().flatten().next());
        let text = last.map_or_else(String::new, |last| format_value(last, cell.unit));
        (text, last)
    }

    /// A row of `cell`, colored by its level where `scale` knows of one,
    /// else as it is `named`.
    pub(super) fn strip(
        &self,
        named: Named,
        cell: &MetricCell,
        recorded: Option<&HistoryChartView>,
        scale: Scale,
    ) -> Strip {
        let theme = self.theme;
        let style = |value: Option<f64>| {
            value.map_or_else(|| theme.muted_style(), |value| scale.style(value, theme))
        };
        let (now, value) = self.told(cell, recorded);
        let peak = recorded.and_then(|chart| chart.peak);
        // A bar is the mean of its time, what it is now can be above them.
        let peak = peak.into_iter().chain(value).reduce(f64::max);
        let written = peak.map_or_else(String::new, |peak| format_value(peak, cell.unit));
        let mean = recorded.and_then(|chart| chart.mean);
        let mean = mean.map(|mean| self.mean(mean, cell.unit));
        let ramp = scale.ramp(named.color, theme);
        let chart = recorded.zip(self.history);
        let chart = chart
            .map(|(recorded, history)| chart_of(recorded, &history.axis, ramp, scale.top, theme));
        Strip {
            name: named.name,
            now: Span::styled(now, style(value)),
            most: Span::styled(written, style(peak)),
            mean: mean.map(|mean| Span::styled(mean, theme.muted_style())),
            chart,
            ..Strip::default()
        }
    }

    /// `avg 41°C`, in fewer characters where its column is too narrow.
    fn mean(&self, mean: f64, unit: Unit) -> String {
        let whole = format!("avg {}", format_value(mean, unit));
        if display_width(&whole) <= usize::from(self.columns.most) {
            return whole;
        }
        if unit == Unit::BytesPerSecond {
            return format!("avg {}", format_scale_top(mean, unit));
        }
        // Its unit stands right above it.
        format!("avg {mean:.0}")
    }

    /// The panel of `strips` with what they come to now, which is not told
    /// of a time that is over.
    pub(super) fn group(
        &self,
        titled: (&'static str, Subject),
        strips: Vec<Strip>,
        fact: Vec<Span<'static>>,
    ) -> Option<Group> {
        let fact = if self.is_earlier() { Vec::new() } else { fact };
        Group::of(titled, strips).map(|group| Group { fact, ..group })
    }

    /// `hottest chipset 48°C`: which of several has the most of it now, where
    /// there are several.
    pub(super) fn highest<'c>(
        &self,
        word: &'static str,
        cells: impl Iterator<Item = (&'c str, &'c MetricCell)>,
        scale: Scale,
    ) -> Vec<Span<'static>> {
        let theme = self.theme;
        let told: Vec<(&str, f64, &MetricCell)> = cells
            .filter_map(|(name, cell)| Some((name, cell.value_f64()?, cell)))
            .collect();
        let highest = told.iter().max_by(|left, right| left.1.total_cmp(&right.1));
        let Some((name, value, cell)) =
            highest.filter(|(_, value, _)| told.len() > 1 && *value > 0.0)
        else {
            return Vec::new();
        };
        vec![
            theme.aside(format!("{word} ")),
            Span::styled(clean(name), Style::new().fg(theme.part_color(name))),
            Span::styled(format!(" {}", value_text(cell)), scale.style(*value, theme)),
        ]
    }

    pub(super) fn attribute(&self, name: &str) -> Option<String> {
        let mut attributes = self.system.attributes.iter();
        let (_, value) = attributes.find(|(key, _)| key == name)?;
        Some(clean(value))
    }

    /// What the machine is called by who made it.
    pub(super) fn product(&self) -> Option<Span<'static>> {
        let product = self.attribute(attributes::PRODUCT)?;
        Some(Span::styled(product, self.theme.text_style()))
    }
}

/// What a device `name` is, and under that what it does now.
pub(super) fn device(
    name: Span<'static>,
    what: Vec<Span<'static>>,
    does: Vec<Span<'static>>,
) -> [Option<Fact>; 2] {
    [
        Some(Fact::new(name, what)),
        (!does.is_empty()).then(|| Fact::new("", does)),
    ]
}
