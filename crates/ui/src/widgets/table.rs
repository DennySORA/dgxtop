//! A table: columns in the room there is, a header over them and rows of
//! cells.
//!
//! A column that does not fit is left out, the lowest priority first. The
//! others grow to the width they prefer, one after the other, and the
//! flexible ones share what is left.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use crate::format::{display_width, pad_left, pad_right, truncate_to_width};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// Columns below this priority are optional: they give way when a more
/// important column cannot reach the width it prefers.
const OPTIONAL_PRIORITY: u8 = 50;
/// The gap between two columns, and the one with a `│` in its middle.
const SPACE: u16 = 1;
const RULED_SPACE: u16 = 3;
const RULE: &str = "│";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Right,
}

/// A column as a table declares it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Column {
    title: &'static str,
    /// The least it can be read in, and what it grows to.
    least: u16,
    preferred: u16,
    /// The lowest gives way first.
    priority: u8,
    flexible: bool,
    align: Align,
    attached: bool,
    withdrawn: bool,
}

impl Column {
    pub(crate) const fn left(title: &'static str, least: u16, priority: u8) -> Self {
        Self {
            title,
            least,
            preferred: least,
            priority,
            flexible: false,
            align: Align::Left,
            attached: false,
            withdrawn: false,
        }
    }

    pub(crate) const fn right(title: &'static str, least: u16, priority: u8) -> Self {
        Self {
            align: Align::Right,
            ..Self::left(title, least, priority)
        }
    }

    /// Never a rule before it, only a space: what the column before it
    /// marks.
    pub(crate) const fn attached(self) -> Self {
        Self {
            attached: true,
            ..self
        }
    }

    /// Takes what the others leave.
    pub(crate) const fn flexible(self) -> Self {
        Self {
            flexible: true,
            ..self
        }
    }

    pub(crate) const fn prefer(self, width: u16) -> Self {
        Self {
            preferred: width,
            ..self
        }
    }

    /// Left out at any width: its rows hold nothing to show now. The cells
    /// keep their places.
    pub(crate) const fn withdrawn(self, withdrawn: bool) -> Self {
        Self { withdrawn, ..self }
    }

    /// Prefers at least as much as its title and `rows` need, whose cell
    /// `index` it shows.
    pub(crate) fn widened<'a>(
        self,
        index: usize,
        rows: impl Iterator<Item = &'a [TableCell]>,
    ) -> Self {
        let cells = rows.filter_map(|cells| cells.get(index));
        let widths = cells.map(|cell| display_width(&cell.text));
        let widest = widths.fold(display_width(self.title), usize::max);
        self.prefer(self.preferred.max(saturate_u16(widest)))
    }

    /// Left out rather than shown narrower than it prefers.
    pub(crate) const fn whole(self) -> Self {
        Self {
            least: self.preferred,
            ..self
        }
    }

    /// The gap before it when another stands there.
    const fn gap(&self, ruled: bool) -> u16 {
        if ruled && !self.attached {
            RULED_SPACE
        } else {
            SPACE
        }
    }
}

/// A column in its place.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// Its position among the table's columns, and so its cell's in a row.
    column: usize,
    of: Column,
    x: u16,
    width: u16,
    /// A `│` stands before it.
    ruled: bool,
}

/// The columns a width has room for, in their places.
#[derive(Debug, Clone)]
pub(crate) struct Table<'a> {
    places: Vec<Place>,
    theme: &'a ThemePalette,
}

impl<'a> Table<'a> {
    /// `columns` in `width`, a space between two.
    pub(crate) fn new(columns: &[Column], width: u16, theme: &'a ThemePalette) -> Self {
        let places = fit(columns, width, false);
        Self { places, theme }
    }

    /// `columns` in `width`, ` │ ` between two.
    pub(crate) fn ruled(columns: &[Column], width: u16, theme: &'a ThemePalette) -> Self {
        let places = fit(columns, width, true);
        Self { places, theme }
    }

    /// The width of a column; none for one left out.
    pub(crate) fn width_of(&self, column: usize) -> Option<u16> {
        let mut places = self.places.iter();
        let place = places.find(|place| place.column == column);
        place.map(|place| place.width)
    }

    /// Whether every column of `other` is here too, with as much room as it
    /// has there or as it prefers.
    pub(crate) fn keeps(&self, other: &Self) -> bool {
        other.places.iter().all(|place| {
            let needed = place.width.min(place.of.preferred);
            let width = self.width_of(place.column);
            width.is_some_and(|width| width >= needed)
        })
    }

    /// Whether this column has all the room it prefers.
    pub(crate) fn is_whole(&self, column: usize) -> bool {
        let mut places = self.places.iter();
        places.any(|place| place.column == column && place.width >= place.of.preferred)
    }

    /// The titles; a column named in `legend` takes the color of what it
    /// counts in the chart under the table.
    pub(crate) fn draw_header(
        &self,
        canvas: &mut Canvas<'_>,
        row: Rect,
        legend: &[(usize, Color)],
    ) {
        let cells = canvas.buffer_mut();
        for place in &self.places {
            let color = legend.iter().find(|(column, _)| *column == place.column);
            let style = self.theme.header_style();
            let style = color.map_or(style, |(_, color)| style.fg(*color));
            draw_text(cells, row, place, place.of.title, style);
        }
        self.draw_rules(cells, row, RULE);
    }

    /// `────┼────`, between the header and the rows.
    pub(crate) fn draw_divider(&self, canvas: &mut Canvas<'_>, row: Rect) {
        let line = "─".repeat(usize::from(row.width));
        canvas.write(row, &line, self.theme.border_style());
        self.draw_rules(canvas.buffer_mut(), row, "┼");
    }

    /// A row of `cells`, one for each of the table's columns, all in
    /// `highlight` if there is one.
    pub(crate) fn draw_row(
        &self,
        canvas: &mut Canvas<'_>,
        row: Rect,
        cells: &[TableCell],
        highlight: Option<Style>,
    ) {
        let buffer = canvas.buffer_mut();
        if let Some(style) = highlight {
            buffer.set_style(row, style);
        }
        for place in &self.places {
            let Some(cell) = cells.get(place.column) else {
                continue;
            };
            let style = highlight.map_or(cell.style, |over| cell.style.patch(over));
            draw_text(buffer, row, place, &cell.text, style);
            draw_tints(buffer, row, place, cell);
        }
        self.draw_rules(buffer, row, RULE);
    }

    fn draw_rules(&self, cells: &mut Buffer, row: Rect, rule: &str) {
        for place in self.places.iter().filter(|place| place.ruled) {
            let x = row.x.saturating_add(place.x).saturating_sub(2);
            if x < row.right() && row.height > 0 {
                cells.set_stringn(x, row.y, rule, 1, self.theme.border_style());
            }
        }
    }
}

/// A table without its least important column until all that matter have
/// what they prefer.
fn fit(columns: &[Column], width: u16, ruled: bool) -> Vec<Place> {
    let mut chosen = choose(columns, width, ruled);
    loop {
        grow(&mut chosen, width, ruled);
        let starved = chosen.iter().any(|place| {
            place.of.priority >= OPTIONAL_PRIORITY && place.width < place.of.preferred
        });
        let optional = (0..chosen.len())
            .filter(|at| chosen[*at].of.priority < OPTIONAL_PRIORITY)
            .min_by_key(|at| chosen[*at].of.priority);
        let Some(optional) = optional.filter(|_| starved) else {
            return line_up(chosen, ruled);
        };
        chosen.remove(optional);
    }
}

/// The columns whose least widths fit, the most important first, in their
/// order.
fn choose(columns: &[Column], width: u16, ruled: bool) -> Vec<Place> {
    let mut places: Vec<Place> = (0..)
        .zip(columns)
        .filter(|(_, of)| !of.withdrawn)
        .map(|(column, of)| Place {
            column,
            of: *of,
            x: 0,
            width: of.least,
            ruled: false,
        })
        .collect();
    places.sort_by_key(|place| std::cmp::Reverse(place.of.priority));
    let mut used = 0_u16;
    places.retain(|place| {
        let gap = if used == 0 { 0 } else { place.of.gap(ruled) };
        let needed = used.saturating_add(gap).saturating_add(place.of.least);
        let fits = needed <= width;
        if fits {
            used = needed;
        }
        fits
    });
    places.sort_by_key(|place| place.column);
    places
}

/// Shares `width` among the places: each its least, then what it prefers,
/// the flexible ones after the others, then the rest to the flexible ones
/// or, without one, to the last.
fn grow(places: &mut [Place], width: u16, ruled: bool) {
    let mut left = width;
    for (at, place) in places.iter_mut().enumerate() {
        let gap = if at == 0 { 0 } else { place.of.gap(ruled) };
        place.width = place.of.least;
        left = left.saturating_sub(gap.saturating_add(place.width));
    }
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_by_key(|at| {
        let of = &places[*at].of;
        (of.flexible, std::cmp::Reverse(of.priority))
    });
    for at in order {
        let place = &mut places[at];
        let more = place.of.preferred.saturating_sub(place.width).min(left);
        place.width += more;
        left -= more;
    }
    let flexible = places.iter().filter(|place| place.of.flexible).count();
    let last = places.len().saturating_sub(1);
    let mut takers: Vec<&mut Place> = places
        .iter_mut()
        .enumerate()
        .filter(|(at, place)| place.of.flexible || (flexible == 0 && *at == last))
        .map(|(_, place)| place)
        .collect();
    let count = saturate_u16(takers.len()).max(1);
    let (share, odd) = (left / count, left % count);
    for place in &mut takers {
        place.width = place.width.saturating_add(share);
    }
    if let Some(place) = takers.last_mut() {
        place.width = place.width.saturating_add(odd);
    }
}

fn line_up(mut places: Vec<Place>, ruled: bool) -> Vec<Place> {
    let mut x = 0_u16;
    for (at, place) in places.iter_mut().enumerate() {
        if at > 0 {
            let gap = place.of.gap(ruled);
            place.ruled = gap == RULED_SPACE;
            x = x.saturating_add(gap);
        }
        place.x = x;
        x = x.saturating_add(place.width);
    }
    places
}

/// What a row shows in a column.
#[derive(Debug, Clone)]
pub(crate) struct TableCell {
    pub text: String,
    pub style: Style,
    /// Parts of the text in a color of their own, which a highlighted row
    /// leaves them: each GPU the cell names in its color (D-123), a
    /// process's swatch in the process's.
    tints: Vec<(Range<usize>, Color)>,
}

impl TableCell {
    pub(crate) fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
            tints: Vec::new(),
        }
    }

    /// `■` in the color of the process that holds `slot`, also on a
    /// highlighted row (D-64); blank without one.
    pub(crate) fn swatch(slot: Option<u8>, theme: &ThemePalette) -> Self {
        slot.map_or_else(
            || Self::new(" ", theme.text_style()),
            |slot| {
                let color = theme.process_color(slot);
                Self::of_parts([("■".to_owned(), Some(color))], Style::new().fg(color))
            },
        )
    }

    /// `parts` one after the other, each in its own color, else in `style`.
    pub(crate) fn of_parts(
        parts: impl IntoIterator<Item = (String, Option<Color>)>,
        style: Style,
    ) -> Self {
        let mut cell = Self::new(String::new(), style);
        for (part, color) in parts {
            let start = display_width(&cell.text);
            cell.text.push_str(&part);
            if let Some(color) = color {
                let columns = start..display_width(&cell.text);
                cell.tints.push((columns, color));
            }
        }
        cell
    }

    /// The colors of its parts, from the left.
    #[cfg(test)]
    pub(crate) fn colors(&self) -> Vec<Color> {
        self.tints.iter().map(|(_, color)| *color).collect()
    }
}

fn draw_text(cells: &mut Buffer, row: Rect, place: &Place, text: &str, style: Style) {
    let x = row.x.saturating_add(place.x);
    if x >= row.right() || row.height == 0 {
        return;
    }
    let width = usize::from(place.width.min(row.right() - x));
    let text = match place.of.align {
        Align::Left => pad_right(text, width),
        Align::Right => pad_left(text, width),
    };
    cells.set_stringn(x, row.y, text, width, style);
}

/// Colors the parts of `cell` that have a color of their own where the
/// column shows them.
fn draw_tints(cells: &mut Buffer, row: Rect, place: &Place, cell: &TableCell) {
    let x = row.x.saturating_add(place.x);
    if cell.tints.is_empty() || x >= row.right() || row.height == 0 {
        return;
    }
    let width = usize::from(place.width.min(row.right() - x));
    let fitted = truncate_to_width(&cell.text, width);
    let fitted_width = display_width(&fitted);
    // A cut text ends with the ellipsis, which no part owns.
    let cut = usize::from(fitted != cell.text);
    let shown = fitted_width.saturating_sub(cut);
    let start = match place.of.align {
        Align::Left => 0,
        Align::Right => width.saturating_sub(fitted_width),
    };
    for (columns, color) in &cell.tints {
        for offset in columns.start..columns.end.min(shown) {
            let at = x.saturating_add(saturate_u16(start + offset));
            // Like the text, what lies past the buffer is not drawn.
            if let Some(drawn) = cells.cell_mut((at, row.y)) {
                drawn.set_fg(*color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Screen, at_rest};

    /// What `draw` leaves on `width` x `height` cells.
    fn drawn(width: u16, height: u16, draw: impl FnOnce(&mut Canvas<'_>)) -> Screen {
        at_rest(Rect::new(0, 0, width, height), draw)
    }

    /// Where the columns stand: their left edge and width.
    fn places(table: &Table<'_>) -> Vec<(u16, u16)> {
        let places = table.places.iter();
        places.map(|place| (place.x, place.width)).collect()
    }

    /// Ruled columns sit ` │ ` apart, an attached one a space after the
    /// column before it, and the header's divider crosses each rule.
    #[test]
    fn ruled_columns_are_set_apart_by_a_bar() {
        let theme = ThemePalette::dark();
        let columns = [
            Column::left("", 1, 90),
            Column::left("ab", 2, 80).attached(),
            Column::right("cde", 3, 70),
            Column::left("f", 1, 60).flexible(),
        ];
        let table = Table::ruled(&columns, 20, theme);
        assert_eq!(places(&table), [(0, 1), (2, 2), (7, 3), (13, 7)]);
        let screen = drawn(20, 2, |canvas| {
            table.draw_header(canvas, Rect::new(0, 0, 20, 1), &[]);
            table.draw_divider(canvas, Rect::new(0, 1, 20, 1));
        });
        assert_eq!(screen.row(0), "  ab │ cde │ f      ");
        assert_eq!(screen.row(1), "─────┼─────┼────────");
        let plain = Table::new(&columns, 20, theme);
        assert_eq!(places(&plain)[2].0, 5, "one space apart");
    }

    /// The least important column goes first, and one that is optional goes
    /// too when an important one would not have what it prefers.
    #[test]
    fn columns_give_way_by_priority() {
        let theme = ThemePalette::dark();
        let columns = [
            Column::left("name", 4, 100).flexible().prefer(10),
            Column::right("some", 4, 20),
            Column::right("most", 4, 80),
        ];
        let shown = |width: u16| -> Vec<usize> {
            let table = Table::new(&columns, width, theme);
            (0..3)
                .filter(|column| table.width_of(*column).is_some())
                .collect()
        };
        assert_eq!(shown(20), [0, 1, 2]);
        assert_eq!(shown(19), [0, 2], "the name comes before an extra");
        assert_eq!(shown(8), [0]);
        assert_eq!(shown(3), [0_usize; 0]);
    }

    /// A withdrawn column is left out however wide the table is, and the
    /// others stand where they would without it; its cell keeps its place
    /// among the row's cells, so the columns after it still show theirs.
    #[test]
    fn a_withdrawn_column_is_left_out_at_any_width() {
        let theme = ThemePalette::dark();
        let [first, second, third] = [
            Column::left("abc", 3, 80),
            Column::right("def", 3, 70),
            Column::left("g", 1, 60).flexible(),
        ];
        let with = [first, second.withdrawn(true), third];
        let table = Table::ruled(&with, 200, theme);
        let without = Table::ruled(&[first, third], 200, theme);
        assert_eq!(places(&table), places(&without));
        let cells = ["one", "two", "three"].map(|text| TableCell::new(text, Style::new()));
        let screen = drawn(20, 1, |canvas| {
            let table = Table::ruled(&with, 20, theme);
            table.draw_row(canvas, canvas.area(), &cells, None);
        });
        assert_eq!(screen.row(0).trim_end(), "one │ three");
    }

    /// A cell's tinted parts keep their colors where its column shows them,
    /// right- or left-aligned and on a highlighted row; what the column
    /// cuts off and the ellipsis keep the cell's style, and a row narrower
    /// than its columns or reaching past the buffer draws what fits (D-123).
    #[test]
    fn tinted_parts_keep_their_colors_where_they_show() {
        let theme = ThemePalette::dark();
        let (blue, pink) = (Color::Rgb(0, 0, 255), Color::Rgb(255, 0, 255));
        let gray = Style::new().fg(Color::Gray);
        let part = |text: &str, color| (text.to_owned(), color);
        let gpus = TableCell::of_parts(
            [
                part("0", Some(blue)),
                part(",", None),
                part("1", Some(pink)),
            ],
            gray,
        );
        assert_eq!(gpus.text, "0,1");
        let cut = TableCell::of_parts([part("ab", Some(blue)), part("cd", Some(pink))], gray);
        let columns = [Column::right("GPU", 5, 90), Column::left("x", 3, 80)];
        let table = Table::new(&columns, 9, theme);
        let highlight = Style::new().fg(Color::White).bg(Color::DarkGray);
        let cells = [gpus, cut];
        let screen = drawn(9, 4, |canvas| {
            table.draw_row(canvas, Rect::new(0, 0, 9, 1), &cells, None);
            table.draw_row(canvas, Rect::new(0, 1, 9, 1), &cells, Some(highlight));
            table.draw_row(canvas, Rect::new(0, 2, 4, 1), &cells, None);
            table.draw_row(canvas, Rect::new(6, 3, 9, 1), &cells, None);
        });
        assert_eq!(screen.row(0), "  0,1 ab…");
        let colors =
            |y: u16, at: &[u16]| -> Vec<Color> { at.iter().map(|x| screen[(*x, y)].fg).collect() };
        let (gray, white) = (Color::Gray, Color::White);
        let shown = [2, 3, 4, 6, 7, 8];
        assert_eq!(colors(0, &shown), [blue, gray, pink, blue, blue, gray]);
        assert_eq!(colors(1, &shown), [blue, white, pink, blue, blue, white]);
        assert_eq!(screen[(2, 1)].bg, Color::DarkGray);
        assert_eq!(screen.row(2), " 0,1     ");
        assert_eq!(colors(2, &[1, 2, 3]), [blue, gray, pink]);
        assert_eq!(screen.row(3), "        0");
        assert_eq!(colors(3, &[8]), [blue]);
    }
}
