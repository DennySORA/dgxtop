//! Network module in the reference layout (D-38): interfaces (busiest first,
//! `●` up, `○` otherwise) with receive and transmit rates, errors, drops and
//! packet totals, then the rates of the busiest interface, the one the title
//! names. A narrow panel gives up the packets, then the drops.

use dgxtop_core::view::{InterfaceView, MetricCell, NetworkView};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::Show;
use super::common::{
    ColumnSpec, NO_DATA_ROWS, RATE_ROWS, RateHistory, RowCursor, TableCell, draw_colored_header,
    draw_table_row, fit_columns, message, metric_table_cell, no_data, panel, panel_with_keys,
    rate_rows, render_rate_rows,
};
use super::folds::{draw_folded, fold_keys};
use crate::format::{clean, format_compact_count, state_label_for_width};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::note_hidden_rows;

/// Table rows asked for before the rest is only counted on the border.
const PREFERRED_TABLE_ROWS: u16 = 4;
/// Operational state of an interface that carries traffic.
const UP: &str = "up";

const COLUMNS: [ColumnSpec; 6] = [
    ColumnSpec::left("Interface", 10, 100).flexible().prefer(14),
    ColumnSpec::right("RX/s", 11, 95),
    ColumnSpec::right("TX/s", 11, 95),
    ColumnSpec::right("Errors", 7, 60),
    ColumnSpec::right("Drops", 8, 40),
    ColumnSpec::right("Packets RX/TX", 13, 30),
];
const ERRORS_WIDTH: usize = 7;
const DROPS_WIDTH: usize = 8;
/// Spec indexes of the receive and transmit columns (the chart legend).
const RX_COLUMN: usize = 1;
const TX_COLUMN: usize = 2;

/// The rows it takes.
pub(crate) fn rows(show: &Show<'_>) -> u16 {
    let Some(network) = show.model.modules.network.as_deref() else {
        return NO_DATA_ROWS;
    };
    let rows = saturate_u16(visible_count(network)).clamp(1, PREFERRED_TABLE_ROWS);
    2 + 1 + rows + RATE_ROWS
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(network) = show.model.modules.network.as_deref() else {
        let inner = panel(canvas, area, "Network", theme);
        message(canvas, inner, &no_data("network"), theme.muted_style());
        return;
    };
    let title = network.interfaces.first().map_or_else(
        || "Network".to_owned(),
        |busiest| format!("Network [{}]", clean(&busiest.name)),
    );
    if show.ui.folds.contains("network") {
        draw_folded(canvas, area, &title, "network", theme);
        return;
    }
    // Its fold key, where it acts (D-114).
    let inner = panel_with_keys(canvas, area, &title, &fold_keys("network"), theme);
    if network.interfaces.is_empty() {
        message(
            canvas,
            inner,
            "no network interfaces reported",
            theme.muted_style(),
        );
        return;
    }
    // Receive and transmit histories of the busiest interface (D-41)
    // below the table, which keeps every other row.
    let history_rows = rate_rows(inner.height);
    let mut cursor = RowCursor::new(inner);
    if let Some(table) = cursor.take(inner.height - history_rows) {
        let hidden = render_table(canvas, table, network, theme);
        note_hidden_rows(canvas, area, hidden, theme);
    }
    if let (Some(history), Some(busiest)) = (cursor.rest(), network.interfaces.first()) {
        let rates = [
            RateHistory {
                label: "↓",
                color: theme.success,
                current: &busiest.rx_bps,
                points: &network.rx_trend.points,
            },
            RateHistory {
                label: "↑",
                color: theme.accent,
                current: &busiest.tx_bps,
                points: &network.tx_trend.points,
            },
        ];
        render_rate_rows(canvas, history, &rates, theme);
    }
}

/// Interfaces the configuration lets the table show.
fn visible_count(network: &NetworkView) -> usize {
    let configured = usize::try_from(network.max_visible.max(1)).unwrap_or(usize::MAX);
    network.interfaces.len().min(configured)
}

/// The table of as many interfaces as `area` holds; how many it leaves out.
fn render_table(
    canvas: &mut Canvas<'_>,
    area: Rect,
    network: &NetworkView,
    theme: &ThemePalette,
) -> usize {
    let palette = theme;
    let columns = fit_columns(&COLUMNS, area.width);
    let mut cursor = RowCursor::new(area);
    if let Some(header) = cursor.next_row() {
        draw_colored_header(
            canvas.buffer_mut(),
            header,
            &COLUMNS,
            &columns,
            |spec| match spec {
                RX_COLUMN => palette.header_style().fg(palette.success),
                TX_COLUMN => palette.header_style().fg(palette.accent),
                _ => palette.header_style(),
            },
        );
    }
    let shown = usize::from(cursor.remaining()).min(visible_count(network));
    for (position, interface) in network.interfaces.iter().take(shown).enumerate() {
        let Some(row) = cursor.next_row() else { break };
        // The first interface is the one the chart draws.
        let highlight = (position == 0).then(|| Style::new().bg(palette.raised.into()));
        draw_table_row(
            canvas.buffer_mut(),
            row,
            &columns,
            &interface_cells(interface, theme),
            highlight,
        );
    }
    network.interfaces.len() - shown
}

fn interface_cells(interface: &InterfaceView, theme: &ThemePalette) -> [TableCell; 6] {
    let palette = theme;
    let up = interface.state.as_deref() == Some(UP);
    let (dot, dot_style) = if up {
        ("●", Style::new().fg(palette.success))
    } else {
        ("○", palette.muted_style())
    };
    let name = TableCell::new(format!("{dot} {}", clean(&interface.name)), dot_style);
    [
        name,
        metric_table_cell(&interface.rx_bps, palette, 11),
        metric_table_cell(&interface.tx_bps, palette, 11),
        errors_cell(&interface.rx_errors, &interface.tx_errors, theme),
        drops_cell(&interface.rx_drops, &interface.tx_drops, theme),
        packets_cell(&interface.rx_packets, &interface.tx_packets, theme),
    ]
}

/// Receive plus transmit errors, red when any.
fn errors_cell(rx: &MetricCell, tx: &MetricCell, theme: &ThemePalette) -> TableCell {
    let alarm = theme.danger;
    counter_sum_cell((rx, tx), alarm, ERRORS_WIDTH, theme)
}

/// Receive plus transmit drops, amber when any: a full queue, not a fault.
fn drops_cell(rx: &MetricCell, tx: &MetricCell, theme: &ThemePalette) -> TableCell {
    let alarm = theme.warning;
    counter_sum_cell((rx, tx), alarm, DROPS_WIDTH, theme)
}

/// The sum of both directions' totals, in `alarm` when any; a side without
/// a value shows its state instead of being counted as zero.
fn counter_sum_cell(
    (rx, tx): (&MetricCell, &MetricCell),
    alarm: Color,
    width: usize,
    theme: &ThemePalette,
) -> TableCell {
    let palette = theme;
    match (counter_value(rx), counter_value(tx)) {
        (Some(rx), Some(tx)) => {
            let total = rx + tx;
            let style = if total > 0.0 {
                Style::new().fg(alarm)
            } else {
                palette.label_style()
            };
            TableCell::new(format!("{total:.0}"), style)
        }
        (None, _) => TableCell::new(
            state_label_for_width(rx.state, width),
            palette.muted_style(),
        ),
        (_, None) => TableCell::new(
            state_label_for_width(tx.state, width),
            palette.muted_style(),
        ),
    }
}

/// Packets received and sent since the interface came up (`123k/654k`);
/// each side without a value shows its state.
fn packets_cell(rx: &MetricCell, tx: &MetricCell, theme: &ThemePalette) -> TableCell {
    let side = |cell: &MetricCell| {
        counter_value(cell).map_or_else(
            || state_label_for_width(cell.state, 4).to_owned(),
            format_compact_count,
        )
    };
    TableCell::new(format!("{}/{}", side(rx), side(tx)), theme.label_style())
}

fn counter_value(cell: &MetricCell) -> Option<f64> {
    cell.value_f64().filter(|_| cell.state.has_value())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, exact, missing, view_model};
    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::metric::CanonicalUnit;
    use dgxtop_core::view::CellState;

    fn header_and_first_row(width: u16) -> (String, String) {
        let model = view_model(ViewKind::Overview, 1);
        let screen = drawn(&model, &UiState::default(), (width, 10), draw);
        (screen.row(1), screen.row(2))
    }

    /// A wide panel shows the drops and the packet totals beside the
    /// rates and errors.
    #[test]
    fn a_wide_panel_shows_drops_and_packets() {
        let (header, row) = header_and_first_row(100);
        for title in ["Errors", "Drops", "Packets RX/TX"] {
            assert!(header.contains(title), "{header}");
        }
        // The fixture's receive drops are unavailable: shown, not counted.
        assert!(row.contains("unavail."), "{row}");
        assert!(row.contains("123k/654k"), "{row}");
    }

    /// A narrow panel gives up the packets, then the drops, and keeps the
    /// rates and errors.
    #[test]
    fn a_narrow_panel_drops_packets_then_drops() {
        let (header, _) = header_and_first_row(66);
        assert!(
            header.contains("Drops") && !header.contains("Packets"),
            "{header}"
        );
        let (header, _) = header_and_first_row(50);
        assert!(
            header.contains("Errors") && !header.contains("Drops"),
            "{header}"
        );
    }

    #[test]
    fn drops_add_both_directions_in_amber() {
        let theme = ThemePalette::dark();
        let count = |value: u64| exact(value, CanonicalUnit::Count);
        let none = drops_cell(&count(0), &count(0), theme);
        assert_eq!(none.text, "0");
        let some = drops_cell(&count(1), &count(2), theme);
        assert_eq!(some.text, "3");
        assert_eq!(some.style.fg, Some(theme.warning));
    }

    #[test]
    fn packets_show_each_direction_or_its_state() {
        let theme = ThemePalette::dark();
        let count = |value: u64| exact(value, CanonicalUnit::Count);
        assert_eq!(
            packets_cell(&count(412), &count(12_345), theme).text,
            "412/12.3k"
        );
        let unknown = missing(CanonicalUnit::Count, CellState::Unavailable);
        assert_eq!(packets_cell(&unknown, &count(0), theme).text, "unavail./0");
    }

    #[test]
    fn errors_add_both_directions_and_never_hide_a_missing_side() {
        let theme = ThemePalette::dark();
        let count = |value: u64| exact(value, CanonicalUnit::Count);
        assert_eq!(errors_cell(&count(0), &count(0), theme).text, "0");
        assert_eq!(errors_cell(&count(2), &count(3), theme).text, "5");
        let unknown = missing(CanonicalUnit::Count, CellState::Unavailable);
        assert_eq!(errors_cell(&count(2), &unknown, theme).text, "unavail.");
        assert_eq!(errors_cell(&unknown, &count(2), theme).text, "unavail.");
    }
}
