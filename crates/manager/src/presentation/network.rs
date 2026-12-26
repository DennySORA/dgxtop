//! The Network panel: the interfaces by what they did lately, without the
//! loopback, and the rates of the first of them for the chart.

use dgxtop_core::entity::{Entity, EntityKind, HOST, attributes};
use dgxtop_core::metric::Metric;
use dgxtop_core::view::{ConnectionsView, InterfaceView, NetworkView, Trend};

use super::cells::Cells;
use super::labels::label_text;
use super::ranking::busier;

const LOOPBACK: &str = "lo";
const RATES: [Metric; 2] = [Metric::NetRxBps, Metric::NetTxBps];

/// `rows`: interfaces shown at most, a matter of the layout.
pub(crate) fn network_view(cells: &Cells<'_>, rows: u32, width: usize) -> NetworkView {
    let at_most = usize::try_from(rows.max(1)).unwrap_or(usize::MAX);
    let ranked = ranked_interfaces(cells);
    let trend = |metric| {
        ranked.first().map_or_else(Trend::default, |busiest| {
            cells.trend(metric, busiest.id.as_str(), width)
        })
    };
    NetworkView {
        rx_trend: trend(Metric::NetRxBps),
        tx_trend: trend(Metric::NetTxBps),
        interfaces: ranked
            .iter()
            .take(at_most)
            .map(|interface| interface_view(cells, interface))
            .collect(),
        max_visible: rows,
        connections: connections(cells),
    }
}

/// The connections of the whole host.
pub(super) fn connections(cells: &Cells<'_>) -> ConnectionsView {
    let host = |metric| cells.cell(metric, HOST);
    ConnectionsView {
        tcp: host(Metric::NetTcpConnections),
        tcp_retransmits: host(Metric::NetTcpRetransmits),
        sockets: host(Metric::NetSockets),
    }
}

/// The interfaces, the lately busier first, then by name.
pub(crate) fn ranked_interfaces<'a>(cells: &Cells<'a>) -> Vec<&'a Entity> {
    let mut ranked: Vec<(Option<f64>, &Entity)> = cells
        .snapshot
        .entities
        .values()
        .filter(|entity| entity.kind == EntityKind::NetworkInterface && entity.name != LOOPBACK)
        .filter(|interface| cells.has_any(&RATES, interface.id.as_str()))
        .map(|interface| (cells.recent_rate(RATES, interface.id.as_str()), interface))
        .collect();
    ranked.sort_by(|(left_rate, left), (right_rate, right)| {
        busier(*left_rate, *right_rate).then_with(|| left.name.cmp(&right.name))
    });
    ranked.into_iter().map(|(_, interface)| interface).collect()
}

pub(super) fn interface_view(cells: &Cells<'_>, interface: &Entity) -> InterfaceView {
    let cell = |metric| cells.cell(metric, interface.id.as_str());
    InterfaceView {
        entity_id: interface.id.clone(),
        name: label_text(&interface.name),
        state: interface.attribute(attributes::OPERSTATE).map(label_text),
        link_speed: interface.number(attributes::LINK_SPEED),
        rx_bps: cell(Metric::NetRxBps),
        tx_bps: cell(Metric::NetTxBps),
        rx_packets: cell(Metric::NetRxPackets),
        tx_packets: cell(Metric::NetTxPackets),
        rx_errors: cell(Metric::NetRxErrors),
        tx_errors: cell(Metric::NetTxErrors),
        rx_drops: cell(Metric::NetRxDrops),
        tx_drops: cell(Metric::NetTxDrops),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::clock::NANOS_PER_SECOND;
    use dgxtop_core::entity::SCOPE_INTERFACE;
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::{Snapshot, Value};
    use dgxtop_core::testing::{add, measured, missing, put, snapshot};
    use dgxtop_core::view::CellState;
    use dgxtop_state::Trends;

    use super::*;

    /// A host with one reading of each interface for each of its rates.
    fn host(interfaces: &[(&str, &[f64])]) -> (Snapshot, Trends) {
        let mut snapshot = snapshot();
        let mut trends = Trends::default();
        for (name, _) in interfaces {
            let id = format!("netif:n:{name}");
            let interface = Entity::new(&*id, EntityKind::NetworkInterface, *name);
            add(&mut snapshot, interface.with(attributes::OPERSTATE, "up"));
            for metric in RATES {
                put(
                    &mut snapshot,
                    metric,
                    &*id,
                    SCOPE_INTERFACE,
                    missing(Missing::Warmup, 1),
                );
            }
        }
        let readings = interfaces.iter().map(|(_, rates)| rates.len()).max();
        for reading in 0..readings.unwrap_or(0) {
            let since_ns = reading as u64 * NANOS_PER_SECOND;
            let read_ns = since_ns + NANOS_PER_SECOND;
            for (name, rates) in interfaces {
                let id = format!("netif:n:{name}");
                if let Some(rate) = rates.get(reading) {
                    let rate = Value {
                        since_ns,
                        ..measured(*rate, read_ns)
                    };
                    put(&mut snapshot, Metric::NetRxBps, &*id, SCOPE_INTERFACE, rate);
                }
            }
            trends.record(&snapshot, read_ns);
        }
        (snapshot, trends)
    }

    fn view((snapshot, trends): &(Snapshot, Trends), rows: u32) -> NetworkView {
        let cells = Cells {
            snapshot,
            trends,
            now_ns: 9 * NANOS_PER_SECOND,
        };
        network_view(&cells, rows, 60)
    }

    fn names(view: &NetworkView) -> Vec<&str> {
        view.interfaces
            .iter()
            .map(|interface| &*interface.name)
            .collect()
    }

    #[test]
    fn the_busiest_interface_leads_and_is_charted() {
        let host = host(&[
            ("lo", &[9e9]),
            ("eth0", &[10.0]),
            ("ib0", &[4e9, 5e9]),
            ("eth1", &[]),
            ("docker0", &[0.0]),
        ]);
        let few = view(&host, 3);
        assert_eq!(names(&few), ["ib0", "eth0", "docker0"]);
        assert_eq!(few.interfaces[0].state.as_deref(), Some("up"));
        let drawn = [[Some(4e9); 4], [Some(5e9); 4]].concat();
        assert_eq!(few.rx_trend.steps, drawn);

        let all = view(&host, 20);
        assert_eq!(names(&all).last(), Some(&"eth1"), "it cannot be told idle");
        assert_eq!(all.interfaces[3].rx_bps.state, CellState::Warmup);
    }

    /// A row would jump with every burst if a single reading ranked it.
    #[test]
    fn a_quiet_second_costs_an_interface_no_place() {
        let host = host(&[("tap0", &[900.0; 3]), ("eth0", &[5e6, 5e6, 0.0])]);
        assert_eq!(names(&view(&host, 3)), ["eth0", "tap0"]);
    }
}
