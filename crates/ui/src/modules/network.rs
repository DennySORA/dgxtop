//! Network module in the reference layout (D-38): interfaces (busiest first,
//! `●` up, `○` otherwise) with receive and transmit rates, errors, drops and
//! packet totals, then the rates of the busiest interface, the one the title
//! names. A narrow panel gives up the packets, then the drops.

use dgxtop_core::view::{ConnectionsView, InterfaceView, MetricCell, NetworkView};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::figures::{NOT_READ, flow, glance, named, separator};
use super::rates::{Rate, RatePanel, reading};
use super::{Show, rates};
use crate::format::{clean, format_compact_count, format_link_speed, state_label_for_width};
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{Column, EMPTY_PANEL_ROWS, TableCell, draw_empty_panel};

/// Operational state of an interface that carries traffic.
const UP: &str = "up";

const COLUMNS: [Column; 6] = [
    Column::left("Interface", 10, 100).flexible().prefer(14),
    Column::right("RX/s", 11, 95),
    Column::right("TX/s", 11, 95),
    Column::right("Errors", 7, 60),
    Column::right("Drops", 8, 40),
    Column::right("Packets RX/TX", 13, 30),
];
const ERRORS_WIDTH: usize = 7;
const DROPS_WIDTH: usize = 8;
/// The columns of the two rates.
const RECEIVED: usize = 1;
const SENT: usize = 2;

/// The rows it takes.
pub(crate) fn rows(show: &Show<'_>) -> u16 {
    let network = show.model.modules.network.as_deref();
    network.map_or(EMPTY_PANEL_ROWS, |network| {
        rates::rows(listed(network).len(), false)
    })
}

/// The interfaces the configuration lets the table show.
fn listed(network: &NetworkView) -> &[InterfaceView] {
    let most = usize::try_from(network.max_visible.max(1)).unwrap_or(usize::MAX);
    let interfaces = &network.interfaces;
    interfaces.get(..most).unwrap_or(interfaces)
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(network) = show.model.modules.network.as_deref() else {
        draw_empty_panel(canvas, area, "Network", NOT_READ, theme);
        return;
    };
    let busiest = network.interfaces.first();
    let title = busiest.map_or_else(|| "Network".to_owned(), title_of);
    let panel = RatePanel {
        id: "network",
        title,
        columns: &COLUMNS,
        devices: listed(network),
        count: network.interfaces.len(),
        nothing: "no network interfaces reported",
        rates: busiest.map(|busiest| {
            [
                Rate {
                    mark: "↓",
                    column: RECEIVED,
                    color: theme.success,
                    now: &busiest.rx_bps,
                    points: &network.rx_trend.points,
                },
                Rate {
                    mark: "↑",
                    column: SENT,
                    color: theme.accent,
                    now: &busiest.tx_bps,
                    points: &network.tx_trend.points,
                },
            ]
        }),
        foot: None,
        filler: connections_line(&network.connections, theme),
    };
    panel.draw(canvas, area, show, |interface, _| {
        let is_busiest = busiest.is_some_and(|busiest| busiest.entity_id == interface.entity_id);
        (interface_cells(interface, theme).into(), is_busiest)
    });
}

/// `Network [eno2 · 1 Gb/s]`: the interface the rates are of, and its link.
fn title_of(busiest: &InterfaceView) -> String {
    let speed = busiest.link_speed.map(format_link_speed);
    let speed = speed.map_or_else(String::new, |speed| format!(" · {speed}"));
    format!("Network [{}{speed}]", clean(&busiest.name))
}

/// `TCP 16 │ sent again 0/s │ sockets 883` of the whole host.
fn connections_line(connections: &ConnectionsView, theme: &ThemePalette) -> Option<Line<'static>> {
    let told = [
        ("TCP", &connections.tcp),
        ("sent again", &connections.tcp_retransmits),
        ("sockets", &connections.sockets),
    ];
    let told = told.into_iter().filter(|(_, cell)| cell.value.is_some());
    let parts: Vec<Vec<Span<'static>>> = told
        .map(|(name, cell)| {
            let mut part = vec![named(name, theme)];
            part.extend(glance(cell, theme.cell_style(cell), theme));
            part
        })
        .collect();
    let mut lines = flow(Span::default(), parts, &separator(theme), u16::MAX).into_iter();
    lines.next().filter(|line| line.width() > 0)
}

fn interface_cells(interface: &InterfaceView, theme: &ThemePalette) -> [TableCell; 6] {
    let (dot, dot_style) = if interface.state.as_deref() == Some(UP) {
        ("●", Style::new().fg(theme.success))
    } else {
        ("○", theme.muted_style())
    };
    let name = TableCell::new(format!("{dot} {}", clean(&interface.name)), dot_style);
    [
        name,
        reading(&interface.rx_bps, 11, theme),
        reading(&interface.tx_bps, 11, theme),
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
    match (rx.value_f64(), tx.value_f64()) {
        (Some(rx), Some(tx)) => {
            let total = rx + tx;
            let style = if total > 0.0 {
                Style::new().fg(alarm)
            } else {
                theme.label_style()
            };
            TableCell::new(format!("{total:.0}"), style)
        }
        (received, _) => {
            let missing = if received.is_none() { rx } else { tx };
            let text = state_label_for_width(missing.state, width);
            TableCell::new(text, theme.muted_style())
        }
    }
}

/// Packets received and sent since the interface came up (`123k/654k`);
/// each side without a value shows its state.
fn packets_cell(rx: &MetricCell, tx: &MetricCell, theme: &ThemePalette) -> TableCell {
    let side = |cell: &MetricCell| {
        cell.value_f64().map_or_else(
            || state_label_for_width(cell.state, 4).to_owned(),
            format_compact_count,
        )
    };
    TableCell::new(format!("{}/{}", side(rx), side(tx)), theme.label_style())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, exact, missing, view_model};
    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::metric::Unit;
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
        assert!(row.contains(" –  "), "{row}");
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

    /// The panel asks for no row for the connections: they fill the one a
    /// taller neighbor leaves it.
    #[test]
    fn the_connections_fill_a_row_that_would_stay_blank() {
        let model = view_model(ViewKind::Overview, 1);
        let ui = UiState::default();
        let show = Show {
            model: &model,
            ui: &ui,
            theme: ThemePalette::dark(),
        };
        let own = rows(&show);
        let last = |rows: u16| drawn(&model, &ui, (80, rows), draw).row(rows - 2);
        assert!(last(own).contains("↑"), "{}", last(own));
        let told = "TCP 17 │ sent again 0/s │ sockets 207";
        assert!(last(own + 1).contains(told), "{}", last(own + 1));
    }

    #[test]
    fn drops_add_both_directions_in_amber() {
        let theme = ThemePalette::dark();
        let count = |value: u64| exact(value, Unit::Count);
        let none = drops_cell(&count(0), &count(0), theme);
        assert_eq!(none.text, "0");
        let some = drops_cell(&count(1), &count(2), theme);
        assert_eq!(some.text, "3");
        assert_eq!(some.style.fg, Some(theme.warning));
    }

    #[test]
    fn packets_show_each_direction_or_its_state() {
        let theme = ThemePalette::dark();
        let count = |value: u64| exact(value, Unit::Count);
        assert_eq!(
            packets_cell(&count(412), &count(12_345), theme).text,
            "412/12.3k"
        );
        let unknown = missing(Unit::Count, CellState::Unavailable);
        assert_eq!(packets_cell(&unknown, &count(0), theme).text, "–/0");
    }

    #[test]
    fn errors_add_both_directions_and_never_hide_a_missing_side() {
        let theme = ThemePalette::dark();
        let count = |value: u64| exact(value, Unit::Count);
        assert_eq!(errors_cell(&count(0), &count(0), theme).text, "0");
        assert_eq!(errors_cell(&count(2), &count(3), theme).text, "5");
        let unknown = missing(Unit::Count, CellState::Unavailable);
        assert_eq!(errors_cell(&count(2), &unknown, theme).text, "–");
        assert_eq!(errors_cell(&unknown, &count(2), theme).text, "–");
    }
}
