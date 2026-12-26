//! A table of devices over the rates of the busiest one: the disks and the
//! network interfaces (D-38, D-41). The title names that device and its row
//! is highlighted; the columns of its two rates have the colors of their
//! histories, each scaled to its own peak, which it names.

use dgxtop_core::metric::Unit;
use dgxtop_core::view::{MetricCell, Trend};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::Show;
use super::folds::{draw_folded, fold_keys};
use crate::color::Rgb;
use crate::format::{display_width, fitting_text, format_value, pad_left, value_text};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{
    Chart, Column, RowCursor, Table, TableCell, draw_panel, note_hidden_rows, say,
};

/// Rows of devices asked for before the rest is only counted on the border.
const DEVICE_ROWS: u16 = 4;
/// Rows of the histories under the table, one for each rate; they need the
/// table's header and a device above them.
const RATE_ROWS: u16 = 2;
const LEAST_ROWS: u16 = 2 + RATE_ROWS;
/// The rows of a panel with the busiest device and both its histories.
pub(crate) const CHARTED_RATE_ROWS: u16 = 2 + LEAST_ROWS;
/// Columns of a rate now (`1023.9 KiB/s`), and the fewest its history gets
/// beside its peak.
const VALUE_WIDTH: usize = 12;
const LEAST_HISTORY: u16 = 8;

/// One of the two ways a device moves data.
pub(super) struct Rate<'a> {
    /// `R` and `W`, or `↓` and `↑`.
    pub mark: &'static str,
    /// Its column of the table.
    pub column: usize,
    pub color: Color,
    pub now: &'a MetricCell,
    pub trend: &'a Trend,
}

/// A panel of devices, each a `D`.
pub(super) struct RatePanel<'a, D> {
    /// What it is folded by (D-114).
    pub id: &'static str,
    pub title: String,
    pub columns: &'static [Column],
    /// The busiest first, and how many there are with those left out.
    pub devices: &'a [D],
    pub count: usize,
    /// What stands in place of a table without devices.
    pub nothing: &'static str,
    pub rates: Option<[Rate<'a>; 2]>,
    /// A last line, where the histories leave it a row.
    pub foot: Option<Line<'static>>,
    /// The last line where a row would stay blank beside a taller panel.
    pub filler: Option<Line<'static>>,
}

/// The rows a panel of `devices` takes.
pub(super) fn rows(devices: usize, has_foot: bool) -> u16 {
    let devices = saturate_u16(devices).clamp(1, DEVICE_ROWS);
    3 + devices + RATE_ROWS + u16::from(has_foot)
}

impl<D> RatePanel<'_, D> {
    /// Draws it; `cells` gives a device's row in a table, and whether the
    /// rates are its own.
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        show: &Show<'_>,
        cells: impl Fn(&D, &Table<'_>) -> (Vec<TableCell>, bool),
    ) {
        let theme = show.theme;
        if show.ui.settings.folds(self.id) {
            draw_folded(canvas, area, &self.title, self.id, theme);
            return;
        }
        // Its fold key, where it acts (D-114).
        let inner = draw_panel(canvas, area, &self.title, &[&fold_keys(self.id)], theme);
        if self.devices.is_empty() {
            say(canvas, inner, self.nothing, theme);
            return;
        }
        let taken = 1 + saturate_u16(self.devices.len()) + RATE_ROWS;
        let filler = self.filler.as_ref().filter(|_| inner.height > taken);
        let foot = self.foot.as_ref().filter(|_| inner.height > LEAST_ROWS);
        let foot = foot.or(filler);
        let body = inner.height - u16::from(foot.is_some());
        let histories = if body >= LEAST_ROWS { RATE_ROWS } else { 0 };
        let mut rows = RowCursor::new(inner);
        if let Some(place) = rows.take(body - histories) {
            let shown = self.draw_table(canvas, place, cells, theme);
            note_hidden_rows(canvas, area, self.count - shown, theme);
        }
        let mut under = rows.take(histories).map(RowCursor::new);
        for rate in self.rates.iter().flatten() {
            if let Some(row) = under.as_mut().and_then(RowCursor::next_row) {
                draw_rate(canvas, row, rate, theme);
            }
        }
        if let (Some(foot), Some(row)) = (foot, rows.next_row()) {
            canvas.line(row, foot);
        }
    }

    /// The table of as many devices as fit; how many.
    fn draw_table(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        cells: impl Fn(&D, &Table<'_>) -> (Vec<TableCell>, bool),
        theme: &ThemePalette,
    ) -> usize {
        let table = Table::new(self.columns, area.width, theme);
        let mut rows = RowCursor::new(area);
        if let Some(header) = rows.next_row() {
            let rates = self.rates.iter().flatten();
            let legend: Vec<_> = rates.map(|rate| (rate.column, rate.color)).collect();
            table.draw_header(canvas, header, &legend);
        }
        let mut shown = 0;
        for device in self.devices {
            let Some(row) = rows.next_row() else { break };
            let (cells, charted) = cells(device, &table);
            let highlight = charted.then(|| Style::new().bg(theme.raised.into()));
            table.draw_row(canvas, row, &cells, highlight);
            shown += 1;
        }
        shown
    }
}

/// `R    1.0 MiB/s  ▁▃▆  peak 1.0 MiB/s`: what a rate is now, and its
/// history with the peak it is scaled to.
fn draw_rate(canvas: &mut Canvas<'_>, row: Rect, rate: &Rate<'_>, theme: &ThemePalette) {
    let now = pad_left(&value_text(rate.now), VALUE_WIDTH);
    let line = Line::from(vec![
        Span::styled(rate.mark, Style::new().fg(rate.color)),
        Span::styled(format!(" {now}"), theme.cell_style(rate.now)),
    ]);
    canvas.line(row, &line);
    let taken = (saturate_u16(line.width()) + 2).min(row.width);
    let mut place = Rect {
        x: row.x + taken,
        width: row.width - taken,
        ..row
    };
    let history = Chart::new(rate.trend, Rgb::from(rate.color));
    if let Some(peak) = history.peak(place.width) {
        let text = format!("  peak {}", format_value(peak, Unit::BytesPerSecond));
        let width = saturate_u16(display_width(&text));
        if place.width > width.saturating_add(LEAST_HISTORY) {
            place.width -= width;
            let beside = Rect {
                x: place.right(),
                width,
                ..row
            };
            canvas.write(beside, &text, theme.muted_style());
        }
    }
    history.draw_or_say(canvas, place, theme);
}

/// A reading, or its state in words that fit `width`.
pub(super) fn reading(cell: &MetricCell, width: usize, theme: &ThemePalette) -> TableCell {
    TableCell::new(fitting_text(cell, width), theme.cell_style(cell))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures::{missing, ok, trend};
    use dgxtop_core::view::CellState;

    #[test]
    fn a_rate_is_scaled_to_its_own_peak_and_names_it() {
        let theme = ThemePalette::dark();
        let mib = 1024.0 * 1024.0;
        let read = ok(mib, Unit::BytesPerSecond);
        let write = missing(Unit::BytesPerSecond, CellState::Warmup);
        let (known, unknown) = (
            trend([0.0, 0.5, 1.0].map(|part| Some(part * mib))),
            trend([]),
        );
        let rate = |mark, color, now, trend| Rate {
            mark,
            column: 0,
            color,
            now,
            trend,
        };
        let screen = at_rest(Rect::new(0, 0, 60, 2), |canvas| {
            let [first, second] = [0, 1].map(|y| Rect::new(0, y, 60, 1));
            draw_rate(
                canvas,
                first,
                &rate("R", theme.success, &read, &known),
                theme,
            );
            draw_rate(
                canvas,
                second,
                &rate("W", theme.warning, &write, &unknown),
                theme,
            );
        });
        let read_row = screen.row(0);
        assert!(read_row.starts_with("R    1.0 MiB/s  "), "{read_row:?}");
        assert!(read_row.ends_with("▁▂▅  peak 1.0 MiB/s"), "{read_row:?}");
        assert_eq!(screen[(43, 0)].fg, theme.success);
        let write_row = screen.row(1);
        assert!(write_row.contains("no trend data"), "{write_row:?}");
        assert!(!write_row.contains("peak"), "{write_row:?}");
    }
}
