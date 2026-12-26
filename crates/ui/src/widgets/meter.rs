//! A bar between its name and its figure, `util ▆▆▆▆▆▆▆▆▆ 45.3%`, and
//! under the bar the history of that figure (D-43).

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

use super::bar::{Fill, Segment, draw_bar};
use super::chart::Chart;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// Columns before the bar: `util `, `VRAM `.
const INDENT: u16 = 5;
/// The shortest bar beside a figure with its whole, `1.3 GiB / 16 GiB`; a
/// narrower meter tells the figure alone.
const LEAST_BAR: u16 = 4;
/// Between a figure and the whole it is of.
const OF: &str = " / ";

/// A bar with all that belongs to it.
#[derive(Debug, Clone)]
pub(crate) struct Meter<'a> {
    name: Span<'a>,
    indent: u16,
    value: &'a str,
    /// The columns its value is right-aligned in, and those kept for it.
    value_end: u16,
    value_room: u16,
    ratio: Option<f64>,
    level: Option<f64>,
    shares: Option<Vec<Segment>>,
    history: Option<Chart>,
}

impl<'a> Meter<'a> {
    /// `ratio` is how full the bar is, 0 to 1, and what colors it and the
    /// `value`; `None` when the value is missing, which `value` tells.
    pub(crate) const fn new(name: Span<'a>, value: &'a str, ratio: Option<f64>) -> Self {
        Self {
            name,
            indent: INDENT,
            value,
            value_end: 0,
            value_room: 0,
            ratio,
            level: ratio,
            shares: None,
            history: None,
        }
    }

    /// Starts the bar, and its history under it, after `indent` columns.
    pub(crate) const fn indent(mut self, indent: u16) -> Self {
        self.indent = indent;
        self
    }

    /// Right-aligns the value in `width` columns, so figures of one kind
    /// stand under each other. A wider value is never cut.
    pub(crate) const fn value_end(mut self, width: u16) -> Self {
        self.value_end = width;
        self
    }

    /// Keeps `width` columns for the value, so the bars of meters with
    /// figures of other kinds end on one column.
    pub(crate) const fn value_room(mut self, width: u16) -> Self {
        self.value_room = width;
        self
    }

    /// Colors the bar and the value by `level` rather than by how full the
    /// bar is: a temperature stays green up to 50 °C (D-126).
    pub(crate) const fn level(mut self, level: Option<f64>) -> Self {
        self.level = level;
        self
    }

    /// Divides the bar among `shares`, if there are any, instead of filling
    /// it.
    pub(crate) fn shares(mut self, shares: Option<Vec<Segment>>) -> Self {
        self.shares = shares;
        self
    }

    /// What the rows under the bar show, if there are any.
    pub(crate) fn history(mut self, history: Option<Chart>) -> Self {
        self.history = history;
        self
    }

    pub(crate) fn draw(self, canvas: &mut Canvas<'_>, area: Rect, theme: &ThemePalette) {
        let indent = self.indent.min(area.width);
        let left = area.width - indent;
        let taken = |text: &str| saturate_u16(display_width(text)) + 1;
        let own = self.value.split_once(OF).map(|(figure, _)| figure);
        let whole = taken(self.value).max(self.value_end + 1);
        let own = own.filter(|_| left < whole + LEAST_BAR);
        let (value, kept) = own.map_or((self.value, self.value_end), |own| (own, 0));
        let wide = saturate_u16(display_width(value));
        let end = kept.max(wide);
        let kept = if own.is_some() { 0 } else { self.value_room };
        let room = kept.max(end).saturating_add(1);
        let row = Rect {
            height: area.height.min(1),
            ..area
        };
        let bar = Rect {
            x: area.x + indent,
            width: left.saturating_sub(room),
            ..row
        };
        let value_x = (bar.right() + 1 + end - wide).min(area.right());
        let place = Rect {
            x: value_x,
            width: area.right() - value_x,
            ..row
        };
        let style = self.level.map_or_else(
            || theme.muted_style(),
            |level| Style::new().fg(theme.level_color(level)),
        );
        let name = Rect {
            width: indent,
            ..row
        };
        canvas.write(name, &self.name.content, self.name.style);
        canvas.write(place, value, style);
        let fill = self
            .shares
            .map_or_else(|| Fill::up_to(self.ratio, self.level), Fill::Shares);
        draw_bar(canvas, bar, &fill, theme);
        if let Some(history) = self.history {
            let under = Rect {
                x: area.x + indent,
                y: area.y + row.height,
                width: area.width - indent,
                height: area.height - row.height,
            };
            history.draw_or_say(canvas, under, theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Screen, at_rest};
    use crate::test_fixtures::is_shade;
    use crate::theme::LevelScale;

    fn drawn(meter: Meter<'_>, (width, height): (u16, u16)) -> Screen {
        at_rest(Rect::new(0, 0, width, height), |canvas| {
            meter.draw(canvas, canvas.area(), ThemePalette::dark());
        })
    }

    #[test]
    fn a_meter_reads_from_its_name_over_its_bar_to_its_figure() {
        let theme = ThemePalette::dark();
        let name = Span::styled("used", theme.label_style());
        let half = drawn(Meter::new(name.clone(), "50.0%", Some(0.5)), (21, 1));
        assert_eq!(half.row(0), "used ▆▆▆▆▆▆▆▆▆▆ 50.0%");
        assert_eq!(half[(16, 0)].fg, theme.level_color(0.5));
        // Figures of one kind end on one column, bars of several kinds too.
        let low = Meter::new(name.clone(), "5.0%", Some(0.05)).value_end(5);
        assert_eq!(drawn(low.clone(), (21, 1)).row(0), "used ▆▆▆▆▆▆▆▆▆▆  5.0%");
        let beside_wider = drawn(low.value_room(8), (21, 1));
        assert_eq!(beside_wider.row(0), "used ▆▆▆▆▆▆▆  5.0%   ");
        // A missing value has dots for a bar and is told in words, however
        // wide they are.
        let missing = Meter::new(name, "12.3 GiB", None).value_end(6);
        let missing = drawn(missing, (20, 1));
        assert_eq!(missing.row(0), "used ······ 12.3 GiB");
        assert_eq!(missing[(12, 0)].fg, theme.muted_style().fg.unwrap());
    }

    /// The top of each column of the history has the color of its level, a
    /// gap stays blank, and a history without a value says so.
    #[test]
    fn the_history_stands_under_the_bar() {
        let theme = ThemePalette::dark();
        let halves = [Some(10.0), None, Some(95.0)].map(|value| [value; 2]);
        let meter = |halves: &[Option<f64>]| {
            let history = Chart::of_bars(halves, None, theme.ramp(LevelScale::PERCENT));
            let history = history.max(Some(100.0));
            Meter::new(Span::raw("util"), "95.0%", Some(0.95))
                .history(Some(history.fading(theme.surface)))
        };
        let screen = drawn(meter(&halves.concat()), (15, 3));
        // Two rows less the headroom give 14 levels: the newest sample
        // (95 %) at the right edge fills the bottom row and most of the top
        // one; 10 % is a low step on the bottom row.
        let symbol = |x: u16, y: u16| screen[(x, y)].symbol();
        let is = |x: u16, y: u16, level: f64| {
            is_shade(screen[(x, y)].fg, theme.level_color(level), theme.surface)
        };
        assert_eq!((symbol(14, 2), symbol(14, 1)), ("▄", "▅"), "two shades");
        assert!(is(14, 1, 0.95) && !is(14, 1, 0.1));
        assert_eq!((symbol(13, 1), symbol(13, 2)), (" ", " "));
        assert_eq!((symbol(12, 1), symbol(12, 2)), (" ", "▁"));
        assert!(is(12, 2, 0.1) && !is(12, 2, 0.95));
        let empty = drawn(meter(&[None]), (25, 4));
        assert_eq!(empty.row(3).trim_end(), "     no trend data");
    }
}
