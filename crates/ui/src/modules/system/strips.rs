//! The charts of the System page (D-187): panels of rows that all have the
//! same columns, so what happened to one part is seen above what the next
//! one did at that time.
//!
//! `chipset     48°C  ▂▂▃▃▅▅▆▆▅▃▂▂   61°C`: what it is of in its color, what
//! it is now, its course over the time shown and the most it was. The names
//! of these columns and what the panel comes to stand on its upper border,
//! the clock on its lower one: a chart that fills its panel tells its scale.

use std::sync::Arc;

use dgxtop_core::event::clues::nominal_volts;
use dgxtop_core::view::{
    HistoryChartView, SYSTEM_MOST_COLUMNS, SYSTEM_NAME_COLUMNS, SYSTEM_NOW_COLUMNS, TimeAxis,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

use crate::color::{Ramp, Rgb};
use crate::format::display_width;
use crate::modules::history::axis::{Tick, draw_border_axis};
use crate::num::{mark, saturate_u16};
use crate::scene::{Canvas, Curve, Hit, WHEEL_WIDTH, Wheel};
use crate::theme::{LevelScale, Subject, ThemePalette};
use crate::widgets::{
    Chart, draw_keys, draw_titled_panel, keys_width, parts_width, write_at_end, write_cut,
};

/// Marks a column where nothing was recorded.
const NO_DATA: &str = "┈";
/// Stands over the column that the cursor is on.
const POINTER: &str = "▼";
/// Stands over a column in which something went wrong.
const MARK: &str = "●";
/// The rows of a panel's two borders.
pub(super) const BORDERS: u16 = 2;
/// A strip gets no taller: from here on more rows say nothing more.
const MOST_ROWS: u16 = 4;

/// What stands where in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Columns {
    pub name: u16,
    pub now: u16,
    pub most: u16,
}

/// The places of a row's parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Places {
    pub name: Rect,
    /// Its last column stays blank before the plot.
    pub now: Rect,
    pub plot: Rect,
    /// Its first column stays blank after the plot.
    pub most: Rect,
}

impl Heads<'_> {
    /// Those of the page's charts, without a clock.
    pub(super) const fn of_the_system() -> Self {
        Self {
            columns: Columns::SYSTEM,
            now: "now",
            most: "max",
            ticks: &[],
            marks: &[],
            pointer: None,
            hit: Hit::Chart,
        }
    }
}

impl Columns {
    /// Those the Manager counts the bars of a plot with.
    pub(super) const SYSTEM: Self = Self {
        name: SYSTEM_NAME_COLUMNS,
        now: SYSTEM_NOW_COLUMNS,
        most: SYSTEM_MOST_COLUMNS,
    };
    /// Of rows that tell rates: `99.9 MiB/s` is as wide as any gets.
    pub(super) const RATES: Self = Self {
        name: 18,
        now: 11,
        most: 11,
    };

    /// The columns of a row that are not its plot's.
    const fn beside(self) -> u16 {
        self.name + self.now + self.most
    }

    /// The columns of the plots in a panel of so many `columns` with its
    /// borders.
    pub(super) const fn plot(self, columns: u16) -> u16 {
        columns.saturating_sub(BORDERS + self.beside())
    }

    pub(super) fn places(self, area: Rect) -> Places {
        let at = |x: u16, width: u16| Rect {
            x: x.min(area.right()),
            width: width.min(area.right().saturating_sub(x)),
            ..area
        };
        let plot = area.width.saturating_sub(self.beside());
        let now = area.x + self.name;
        Places {
            name: at(area.x, self.name),
            now: at(now, self.now),
            plot: at(now + self.now, plot),
            most: at(now + self.now + plot, self.most),
        }
    }
}

/// Whatever a page's columns are, its plots have the bars that the Manager
/// counted for them.
const _: () = assert!(Columns::RATES.beside() == Columns::SYSTEM.beside());

/// One row, or several where there is room, of a panel.
#[derive(Debug, Clone, Default)]
pub(super) struct Strip {
    pub name: Vec<Span<'static>>,
    pub now: Span<'static>,
    pub most: Span<'static>,
    /// `avg 41°C`, or the highest of a rail, under the most where the strip
    /// has a second row.
    pub mean: Option<Span<'static>>,
    pub chart: Option<Chart>,
    /// The turns a minute of the fan that it is of.
    pub turns: Option<f64>,
    /// What a click on a column of its plot does, where that is not the same
    /// on all of them.
    pub hits: Vec<(u16, Hit)>,
}

/// What stands under one title.
#[derive(Debug, Clone)]
pub(super) struct Group {
    pub title: &'static str,
    pub subject: Subject,
    /// What it comes to: `hottest chipset 48°C`.
    pub fact: Vec<Span<'static>>,
    /// The keys that act on its charts, where no fact stands.
    pub keys: &'static str,
    pub strips: Vec<Strip>,
    /// The most rows each of them gets.
    pub tallest: u16,
    /// What the last column of this one is called, if not as the others'.
    pub most: Option<&'static str>,
    /// Stands over the strips.
    pub stack: Option<Stack>,
}

/// One chart of a whole and its parts.
#[derive(Debug, Clone)]
pub(super) struct Stack {
    pub chart: Chart,
    /// A row for each part, beside the chart and without one of its own.
    pub legend: Vec<Strip>,
}

impl Group {
    /// The panel of `strips`, unless there are none.
    pub(super) fn of(titled: (&'static str, Subject), strips: Vec<Strip>) -> Option<Self> {
        (!strips.is_empty()).then(|| Self::new(titled, None, strips))
    }

    /// The panel of `stack` with `strips` under it.
    pub(super) const fn stacked(
        titled: (&'static str, Subject),
        stack: Stack,
        strips: Vec<Strip>,
    ) -> Self {
        Self::new(titled, Some(stack), strips)
    }

    const fn new(
        (title, subject): (&'static str, Subject),
        stack: Option<Stack>,
        strips: Vec<Strip>,
    ) -> Self {
        Self {
            title,
            subject,
            fact: Vec::new(),
            keys: "",
            strips,
            tallest: MOST_ROWS,
            most: None,
            stack,
        }
    }

    /// The rows it needs with its borders.
    pub(super) fn least(&self) -> u16 {
        let legend = self.stack.as_ref().map_or(0, |stack| stack.legend.len());
        saturate_u16(legend + self.strips.len()) + BORDERS
    }

    /// What of it fills `rows` rows, and the rest of it. One with a stack
    /// stays whole.
    pub(super) fn split(mut self, rows: u16) -> (Self, Option<Self>) {
        if self.stack.is_some() {
            return (self, None);
        }
        let rest = split_rows(&mut self.strips, rows);
        let rest = rest.map(|strips| Self {
            strips,
            ..self.clone()
        });
        (self, rest)
    }
}

/// Leaves in `all` what fills a panel of `rows` rows with its borders; the
/// rest, which is never one row alone.
pub(super) fn split_rows<T>(all: &mut Vec<T>, rows: u16) -> Option<Vec<T>> {
    let room = usize::from(rows.saturating_sub(BORDERS)).max(1);
    if all.len() <= room {
        return None;
    }
    let is_lone = all.len() == room + 1 && room > 1;
    Some(all.split_off(room - usize::from(is_lone)))
}

/// The heads of the columns, and the time the plots show.
#[derive(Debug, Clone, Copy)]
pub(super) struct Heads<'a> {
    pub columns: Columns,
    /// `now`, or `last` of a time that is over.
    pub now: &'static str,
    pub most: &'static str,
    pub ticks: &'a [Tick],
    /// The columns of the plots in which something went wrong.
    pub marks: &'a [(u16, Color)],
    /// The column of the plots that the cursor is on.
    pub pointer: Option<u16>,
    /// What a click on a plot does.
    pub hit: fn(Rect) -> Hit,
}

/// How values are told: in the color of their level where it is known how
/// much of them is much, and drawn against `top`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Scale {
    pub levels: Option<LevelScale>,
    pub top: Option<f64>,
}

impl Scale {
    pub(super) const PERCENT: Self = Self::of_hundred(LevelScale::PERCENT);
    pub(super) const TEMPERATURE: Self = Self::of_hundred(LevelScale::TEMPERATURE);
    pub(super) const FAN: Self = Self::of_hundred(LevelScale::FAN);
    /// Seldom more than a few percent, and never of a whole.
    pub(super) const PRESSURE: Self = Self {
        levels: Some(LevelScale::PRESSURE),
        top: None,
    };

    const fn of_hundred(levels: LevelScale) -> Self {
        Self {
            levels: Some(levels),
            top: Some(100.0),
        }
    }

    /// Of watts, which can reach over the `limit` of their part for a moment.
    pub(super) const fn of_limit(limit: f64, reached: f64) -> Self {
        Self {
            levels: Some(LevelScale::share_of(limit)),
            top: Some(limit.max(reached)),
        }
    }

    /// The style that `value` is written in.
    pub(super) fn style(self, value: f64, theme: &ThemePalette) -> Style {
        let level = |levels: LevelScale| theme.level_color(levels.level(value));
        Style::new().fg(self.levels.map_or(theme.text, level))
    }

    /// The colors of its bars, all in `color` where no level is known.
    pub(super) fn ramp(self, color: Color, theme: &ThemePalette) -> Ramp {
        let one = || Ramp::from(Rgb::from(color));
        self.levels.map_or_else(one, |levels| theme.ramp(levels))
    }
}

/// `12.096 V`
pub(super) fn volts(value: f64) -> String {
    format!("{value:.3} V")
}

/// `to 12.096`, under the lowest that a rail was.
pub(super) fn up_to(high: f64, theme: &ThemePalette) -> Span<'static> {
    Span::styled(format!("to {high:.3}"), theme.muted_style())
}

/// Where and how a rail's volts are drawn: what it may leave its nominal by
/// fills the height, so noise stays flat and a dip is seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RailScale {
    lowest: f64,
    span: f64,
}

/// A rail may be so far off its nominal by the ATX standard; one without a
/// nominal is drawn within at least as much around where it stands.
const RAIL_REACH: f64 = 0.05;
/// The lowest reading still has so much of a row.
const RAIL_FOOT: f64 = 0.06;

impl RailScale {
    /// Of `rail`, which stood between `low` and `high` over the time shown.
    pub(super) fn of(rail: &str, low: f64, high: f64) -> Self {
        let middle = nominal_volts(rail).unwrap_or_else(|| low.midpoint(high));
        let reach = (middle * RAIL_REACH).max(middle - low).max(high - middle);
        Self {
            lowest: middle - reach,
            span: 2.0 * reach,
        }
    }

    /// `volts` as a share of the height.
    pub(super) fn share(self, volts: f64) -> f64 {
        if self.span <= 0.0 {
            return RAIL_FOOT;
        }
        ((volts - self.lowest) / self.span).clamp(RAIL_FOOT, 1.0)
    }
}

/// What the bars of a chart show: what was read in the time of each, and
/// where that is nothing the reading before while it still stood.
#[derive(Debug, Clone)]
pub(super) struct Bars {
    shown: Vec<Option<f64>>,
    /// Those of them that only stood.
    standing: Vec<Option<f64>>,
}

/// How much of the panel a bar takes on that only stood.
const PALE: f32 = 0.22;

impl From<Vec<Option<f64>>> for Bars {
    /// Those that were all read.
    fn from(shown: Vec<Option<f64>>) -> Self {
        Self {
            shown,
            standing: Vec::new(),
        }
    }
}

impl From<&HistoryChartView> for Bars {
    fn from(recorded: &HistoryChartView) -> Self {
        let standing = recorded.standing.clone();
        let stood = standing.iter().copied().chain(std::iter::repeat(None));
        let read = recorded.means.iter().zip(stood);
        Self {
            shown: read.map(|(read, stood)| read.or(stood)).collect(),
            standing,
        }
    }
}

impl Bars {
    fn known(&self) -> impl Iterator<Item = f64> {
        self.shown.iter().copied().flatten()
    }

    fn map(&self, value: impl Fn(f64) -> f64) -> Self {
        let mapped = |bars: &[Option<f64>]| bars.iter().map(|bar| bar.map(&value)).collect();
        Self {
            shown: mapped(&self.shown),
            standing: mapped(&self.standing),
        }
    }

    /// Their columns in `color`, pale where nothing new was read.
    fn chart(&self, came_ns: Option<u64>, color: impl Into<Ramp>, theme: &ThemePalette) -> Chart {
        let color = color.into();
        let standing = self.standing.iter().copied();
        let stood = standing.clone().flatten().reduce(f64::midpoint);
        let pale = color.at(stood.unwrap_or(0.0)).mix(theme.surface, PALE);
        // The columns keep their places while something new comes in.
        let parts = (!self.standing.is_empty()).then(|| (Curve::of(standing), pale));
        Chart::of_bars(&self.shown, came_ns, color)
            .parts(parts.into_iter().collect())
            .mark_gaps(NO_DATA, theme.border)
    }
}

/// The bars of a rail on a scale of its own: teal around its nominal, red
/// where the ATX standard ends.
pub(super) fn rail_chart(rail: &str, volts: &Bars, theme: &ThemePalette) -> Chart {
    let low = volts.known().fold(f64::INFINITY, f64::min);
    let high = volts.known().fold(f64::NEG_INFINITY, f64::max);
    let scale = RailScale::of(rail, low, high);
    let shares = volts.map(|volts| scale.share(volts));
    let color = |color: Color| Rgb::from(color);
    let steady = color(theme.subject_color(Subject::Power));
    let (warning, danger) = (color(theme.warning), color(theme.danger));
    let ramp = if nominal_volts(rail).is_some() {
        let colors = [danger, warning, steady, steady, steady, warning, danger];
        Ramp::new(Arc::from(colors), 0.0, 1.0)
    } else {
        Ramp::from(steady)
    };
    shares.chart(None, ramp, theme).max(Some(1.0))
}

/// Draws `group` into `area`, its rows as tall as that lets them be.
pub(super) fn draw_group(
    canvas: &mut Canvas<'_>,
    area: Rect,
    group: Group,
    heads: &Heads<'_>,
    theme: &ThemePalette,
) {
    let title = Span::styled(group.title, theme.subject_title(group.subject));
    let inner = draw_titled_panel(canvas, area, &[title], &[], theme);
    if inner.is_empty() {
        return;
    }
    let places = heads.columns.places(inner);
    draw_heads(canvas, area, &places, &group, heads, theme);
    let foot = match group.stack {
        Some(stack) => stack.draw(canvas, inner, group.strips.len(), heads, theme),
        None => inner,
    };
    draw_strips(canvas, foot, group.strips, heads, theme);
}

impl Stack {
    /// Draws it into `area` over as many rows as `strips` of the height of
    /// its own need, which it gives back.
    fn draw(
        self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        strips: usize,
        heads: &Heads<'_>,
        theme: &ThemePalette,
    ) -> Rect {
        let (legend, strips) = (saturate_u16(self.legend.len()), saturate_u16(strips));
        let each = area.height / (legend + strips).max(1);
        // What is left over is the chart's, under the rows of its legend.
        let above = Rect {
            height: area.height - strips * each,
            ..area
        };
        let plot = heads.columns.places(above).plot;
        self.chart.draw(canvas, plot);
        canvas.hit(plot, (heads.hit)(plot));
        let beside = Rect {
            height: legend * each,
            ..above
        };
        draw_strips(canvas, beside, self.legend, heads, theme);
        Rect {
            y: above.bottom(),
            height: strips * each,
            ..area
        }
    }
}

/// Shares the rows of `area` among `strips`, the first ones a row more while
/// some are left over.
fn draw_strips(
    canvas: &mut Canvas<'_>,
    area: Rect,
    strips: Vec<Strip>,
    heads: &Heads<'_>,
    theme: &ThemePalette,
) {
    let count = saturate_u16(strips.len()).max(1);
    let (each, over) = (area.height / count, area.height % count);
    let mut y = area.y;
    for (index, strip) in (0..).zip(strips) {
        let height = (each + u16::from(index < over)).min(area.bottom().saturating_sub(y));
        if height > 0 {
            strip.draw(canvas, Rect { y, height, ..area }, heads, theme);
        }
        y += height;
    }
}

/// The names of the columns on the upper border over them, between these
/// what the panel comes to, and the clock on the lower border.
fn draw_heads(
    canvas: &mut Canvas<'_>,
    area: Rect,
    places: &Places,
    group: &Group,
    heads: &Heads<'_>,
    theme: &ThemePalette,
) {
    let on = |place: Rect, y: u16| Rect {
        y,
        height: 1,
        ..place
    };
    let head = |canvas: &mut Canvas<'_>, place: Rect, name: &str| {
        if !name.is_empty() {
            let name = Span::styled(format!(" {name} "), theme.label_style());
            write_at_end(canvas, place, &[name]);
        }
    };
    let title = saturate_u16(display_width(group.title)) + 2;
    if title <= places.name.width + 2 {
        head(canvas, on(places.now, area.y), heads.now);
    }
    head(
        canvas,
        on(places.most, area.y),
        group.most.unwrap_or(heads.most),
    );
    if !group.fact.is_empty() {
        let mut fact = vec![Span::raw(" ")];
        fact.extend(group.fact.iter().cloned());
        fact.push(Span::raw(" "));
        let start = places.plot.x.max(area.x + 1 + title);
        let width = parts_width(&fact);
        if start + width <= places.plot.right() {
            write_cut(canvas, Rect::new(start, area.y, width, 1), &fact);
        }
    }
    let keys = keys_width(group.keys);
    if group.fact.is_empty() && keys > 0 && keys + 2 <= places.plot.width {
        // What is pointed at stands free of them.
        let is_pointed_at = heads.pointer.is_some_and(|column| column < keys + 2);
        let x = if is_pointed_at {
            places.plot.right() - keys - 2
        } else {
            places.plot.x
        };
        let place = Rect::new(x, area.y, keys + 2, 1);
        canvas.write(place, &" ".repeat(usize::from(keys + 2)), Style::new());
        draw_keys(canvas, (place.x + 1, area.y), group.keys, theme);
    }
    let foot = on(places.plot, area.bottom().saturating_sub(1));
    draw_border_axis(canvas, foot, heads.ticks, theme);
    let marks = heads
        .marks
        .iter()
        .map(|(column, color)| (*column, MARK, *color));
    let pointer = heads.pointer.map(|column| (column, POINTER, theme.accent));
    for (column, mark, color) in marks.chain(pointer) {
        if column < places.plot.width {
            let place = Rect::new(places.plot.x + column, area.y, 1, 1);
            canvas.write(place, mark, Style::new().fg(color));
        }
    }
}

impl Strip {
    pub(super) fn draw(
        self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        heads: &Heads<'_>,
        theme: &ThemePalette,
    ) {
        let places = heads.columns.places(area);
        let top = |place: Rect| Rect { height: 1, ..place };
        let turns = self.turns.filter(|_| places.name.width > WHEEL_WIDTH);
        let wheel = if turns.is_some() { WHEEL_WIDTH } else { 0 };
        let name = Rect {
            width: places.name.width.saturating_sub(wheel + 1),
            ..top(places.name)
        };
        write_cut(canvas, name, &self.name);
        if let Some(turns) = turns {
            let color = self.name.first().and_then(|name| name.style.fg);
            canvas.wheel(Wheel {
                x: places.name.right() - WHEEL_WIDTH,
                y: area.y,
                rpm: mark(turns),
                color: color.unwrap_or(theme.text).into(),
            });
        }
        let now = Rect {
            width: places.now.width.saturating_sub(1),
            ..top(places.now)
        };
        write_at_end(canvas, now, &[self.now]);
        write_at_end(canvas, top(places.most), &[self.most]);
        if area.height > 1
            && let Some(mean) = self.mean
        {
            let under = Rect {
                y: area.y + 1,
                ..top(places.most)
            };
            write_at_end(canvas, under, &[mean]);
        }
        if let Some(chart) = self.chart
            && !places.plot.is_empty()
        {
            chart.draw(canvas, places.plot);
            if self.hits.is_empty() {
                canvas.hit(places.plot, (heads.hit)(places.plot));
            }
            for (column, hit) in self.hits {
                let x = places.plot.x + column;
                let bar = Rect {
                    x,
                    width: 1,
                    ..places.plot
                };
                canvas.hit(bar.intersection(places.plot), hit);
            }
        } else if !places.plot.is_empty() && !self.name.is_empty() {
            let gaps = NO_DATA.repeat(usize::from(places.plot.width));
            canvas.write(top(places.plot), &gaps, theme.border_style());
        }
    }
}

/// The bars of `recorded` against `top`, or its own peak.
pub(super) fn chart_of(
    recorded: &HistoryChartView,
    axis: &TimeAxis,
    color: impl Into<Ramp>,
    top: Option<f64>,
    theme: &ThemePalette,
) -> Chart {
    Bars::from(recorded)
        .chart(axis.came_ns, color, theme)
        .max(top.or(recorded.peak))
        .fading(theme.surface)
}

/// A name in the color of the part it is of.
pub(super) fn part_name(name: String, theme: &ThemePalette) -> Vec<Span<'static>> {
    let style = Style::new().fg(theme.part_color(&name));
    vec![Span::styled(name, style)]
}

/// `nvme0n1 busy`: a part, then what is told of it.
pub(super) fn told_of(
    part: Span<'static>,
    (word, style): (&'static str, Style),
) -> Vec<Span<'static>> {
    let mut name = vec![part];
    if !word.is_empty() {
        name.push(Span::styled(format!(" {word}"), style));
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;

    fn strips(count: usize) -> Vec<Strip> {
        let strip = |at: usize| Strip {
            name: vec![Span::raw(format!("part {at}"))],
            now: Span::raw("48°C"),
            most: Span::raw("61°C"),
            mean: Some(Span::raw("avg 50°C")),
            chart: Some(Chart::of_bars(&[Some(48.0); 40], None, Rgb::default())),
            ..Strip::default()
        };
        (1..=count).map(strip).collect()
    }

    fn group(title: &'static str, count: usize) -> Group {
        let group = Group::of((title, Subject::Cooling), strips(count)).unwrap();
        Group {
            fact: vec![Span::raw("hottest part 1")],
            ..group
        }
    }

    /// The borders name the columns over them, and every part of a row
    /// stands under its name; the last one ends one column before the
    /// corner, as the title begins one after it.
    #[test]
    fn a_panel_says_what_its_columns_are() {
        let heads = Heads::of_the_system();
        let area = Rect::new(0, 0, 80, 4);
        let screen = at_rest(area, |canvas| {
            let group = group("Temperature", 2);
            draw_group(canvas, area, group, &heads, ThemePalette::dark());
        });
        let (head, row) = (screen.row(0), screen.row(1));
        let ends = |text: &str, word: &str| {
            let before = text.split_once(word).unwrap().0;
            display_width(before) + display_width(word)
        };
        assert!(head.contains("hottest part 1"), "{head}");
        assert_eq!(ends(&head, "now"), ends(&row, "48°C"));
        assert_eq!(ends(&head, "max") + 1, ends(&row, "61°C"));
        assert!(row.contains("part 1"), "{row}");
        // In a narrow place the plot gives way before a word does.
        let narrow = Rect::new(0, 0, 30, 4);
        let screen = at_rest(narrow, |canvas| {
            let group = group("Temperature", 2);
            draw_group(canvas, narrow, group, &heads, ThemePalette::dark());
        });
        assert!(screen.row(1).contains("part 1"), "{}", screen.row(1));
        assert!(screen.row(1).contains("48°C"), "{}", screen.row(1));
    }

    /// The chart of a whole has all rows over the strips of its panel, whose
    /// rows are as high as those of its legend; none is left over.
    #[test]
    fn a_stack_stands_over_the_strips_of_its_panel() {
        let theme = ThemePalette::dark();
        let held = |holder: &str| Strip {
            name: vec![Span::raw(holder.to_owned())],
            ..Strip::default()
        };
        let stacked = || {
            let chart = Chart::of_bars(&[Some(1.0); 60], None, Rgb::default());
            let legend = ["free", "cache", "kernel"].map(held).into();
            Group::stacked(
                ("Memory", Subject::Memory),
                Stack { chart, legend },
                strips(2),
            )
        };
        assert_eq!(stacked().least(), 5 + BORDERS);
        assert!(stacked().split(4).1.is_none(), "it is never cut");
        let area = Rect::new(0, 0, 70, 11 + BORDERS);
        let heads = Heads::of_the_system();
        let screen = at_rest(area, |canvas| {
            draw_group(canvas, area, stacked(), &heads, theme);
        });
        let rows = ["free", "cache", "kernel", "part 1", "part 2"];
        let rows = rows.map(|name| screen.row_of(name).unwrap());
        assert_eq!(rows, [1, 3, 5, 8, 10], "{}", screen.text());
        let plot = Columns::SYSTEM.places(Rect::new(1, 1, 68, 11)).plot;
        for y in plot.top()..rows[3] {
            assert!(!screen[(plot.x, y)].symbol().trim().is_empty(), "{y}");
        }
        let hits = screen
            .scene
            .hits
            .iter()
            .map(|(place, _)| (place.y, place.height));
        assert_eq!(hits.collect::<Vec<_>>(), [(1, 7), (8, 2), (10, 2)]);
    }

    /// Where nothing new was read the reading before stands, a little paler:
    /// it is no gap, and what was read stays apart from it.
    #[test]
    fn a_reading_that_only_stood_is_paler() {
        let theme = ThemePalette::dark();
        let bars = Bars {
            shown: [Some(50.0), Some(50.0), None].repeat(2),
            standing: [None, Some(50.0), None].repeat(2),
        };
        let bars = Bars {
            shown: bars.shown.iter().flat_map(|bar| [*bar; 2]).collect(),
            standing: bars.standing.iter().flat_map(|bar| [*bar; 2]).collect(),
        };
        let color = Rgb(0, 200, 0);
        let area = Rect::new(0, 0, 6, 1);
        let screen = at_rest(area, |canvas| {
            let chart = bars.chart(None, color, theme);
            chart.max(Some(100.0)).draw(canvas, area);
        });
        let of = |column: u16| {
            let cell = &screen.cells[(column, 0)];
            (cell.symbol().to_owned(), cell.fg)
        };
        let (read, stood) = (of(0), of(1));
        assert_eq!(read.1, Color::from(color));
        assert_eq!(stood.0, read.0, "as high as the reading");
        assert_ne!(stood.1, read.1);
        assert_eq!(of(2).0, NO_DATA);
        assert_eq!([of(3), of(4)], [read, stood]);
    }

    /// Noise stays flat, a dip to where the standard ends reaches the foot.
    #[test]
    fn a_rail_is_drawn_against_what_it_may_be() {
        let scale = RailScale::of("+12 V", 11.98, 12.02);
        assert!((scale.share(12.0) - 0.5).abs() < 1e-9);
        assert!((scale.share(12.02) - scale.share(11.98)).abs() < 0.04);
        assert!((scale.share(12.6) - 1.0).abs() < 1e-9);
        assert!((scale.share(11.0) - RAIL_FOOT).abs() < 1e-9);
        // Further out than allowed: all of it is still told apart.
        let far = RailScale::of("+12 V", 10.8, 12.0);
        assert!(far.share(11.1) > far.share(10.9));
        // A rail without a nominal is drawn around where it stands.
        let core = RailScale::of("CPU core", 1.10, 1.30);
        assert!(core.share(1.10) < core.share(1.30));
        let nothing = RailScale::of("CPU core", 0.0, 0.0);
        assert!((nothing.share(0.0) - RAIL_FOOT).abs() < 1e-9);
    }
}
