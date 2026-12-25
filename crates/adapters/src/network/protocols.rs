//! What TCP and the sockets of the whole host do (`/proc/net`). Only the
//! System view shows it (D-167).

use std::num::ParseIntError;

use dgxtop_core::entity::{HOST, SCOPE_HOST};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use crate::files::{KeptFile, Root, missing};
use crate::rows::{Rows, numbers};
use crate::told::next_place;

/// How the two rows of TCP begin: the one that names its columns, then the
/// one that holds them.
const TCP: &str = "Tcp: ";

#[derive(Debug)]
pub(super) struct Protocols {
    counters: KeptFile,
    sockets: KeptFile,
    /// The place of the connections. The segments sent again follow, then
    /// the sockets.
    first: u32,
}

impl Protocols {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            counters: root.keep("/proc/net/snmp"),
            sockets: root.keep("/proc/net/sockstat"),
            first: 0,
        }
    }

    pub(super) fn discover(&mut self, found: &mut Catalog) {
        self.first = next_place(found);
        let source = |id: &str, metric| {
            let series = Series::new(metric, HOST, SCOPE_HOST);
            Source::new(format!("network:{id}"), series, ReadGroup::Protocols)
        };
        found.add(source("snmp:Tcp:CurrEstab", Metric::NetTcpConnections));
        found.add(source("snmp:Tcp:RetransSegs", Metric::NetTcpRetransmits).derived());
        found.add(source("sockstat:sockets:used", Metric::NetSockets));
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let level = |count| Sample::Level(Scalar::Whole(count));
        let (connections, again) = match self.counters.start(buffer) {
            Ok(text) => (column(text, "CurrEstab"), column(text, "RetransSegs")),
            Err(error) => (Err(missing(&error)), Err(missing(&error))),
        };
        let sockets = self.sockets.start(buffer).map_err(|error| missing(&error));
        let sockets = sockets.and_then(|text| {
            let row = Rows::new(text).after("sockets: used ");
            let [used] = numbers(row.ok_or(Missing::Unsupported)?)?;
            Ok(used)
        });
        let samples = [
            connections.map(level),
            again.map(Sample::Count),
            sockets.map(level),
        ];
        for (place, sample) in (self.first..).zip(samples) {
            readings.tell(place, sample);
        }
    }
}

/// What TCP says in its column called `name`.
fn column(text: &str, name: &str) -> Result<u64, Missing> {
    let mut rows = Rows::new(text);
    let mut words = || Some(rows.after(TCP)?.split_ascii_whitespace());
    let (names, values) = (words(), words());
    let mut columns = names
        .into_iter()
        .flatten()
        .zip(values.into_iter().flatten());
    let column = columns.find(|(called, _)| *called == name);
    let (_, value) = column.ok_or(Missing::Unsupported)?;
    value
        .parse()
        .map_err(|_error: ParseIntError| Missing::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    /// What is told of the connections, the segments sent again and the
    /// sockets.
    fn told(tree: &Tree) -> [Result<Sample, Missing>; 3] {
        let mut protocols = Protocols::new(&tree.root());
        let mut found = Catalog::default();
        protocols.discover(&mut found);
        let mut readings = Readings::new(ReadGroup::Protocols, 0);
        protocols.read(&mut Vec::new(), &mut readings);
        assert_eq!(readings.values.len(), found.sources.len(), "each once");
        let metrics = [
            Metric::NetTcpConnections,
            Metric::NetTcpRetransmits,
            Metric::NetSockets,
        ];
        metrics.map(|metric| {
            let mut sources = found.sources.iter();
            let place = sources.position(|source| source.series.metric == metric);
            readings.values[place.unwrap()].sample
        })
    }

    #[test]
    fn a_column_is_found_by_its_name() {
        let tree = Tree::new("protocols-columns");
        // One kernel puts its columns in another order than the next, and
        // one of them is below zero.
        let table = "Ip: Forwarding InReceives\nIp: 1 9\n\
            Tcp: RtoMin MaxConn CurrEstab InSegs RetransSegs\nTcp: 200 -1 41 7000 88\n\
            Udp: InDatagrams\nUdp: 5\n";
        tree.write("/proc/net/snmp", table);
        tree.write("/proc/net/sockstat", "sockets: used 871\nTCP: inuse 41\n");
        let level = |count| Ok(Sample::Level(Scalar::Whole(count)));
        assert_eq!(told(&tree), [level(41), Ok(Sample::Count(88)), level(871)]);
        // A kernel that does not count the one still tells the other.
        let fewer = table.replace("RetransSegs", "Renamed");
        tree.write("/proc/net/snmp", &fewer);
        assert_eq!(told(&tree)[..2], [level(41), Err(Missing::Unsupported)]);
        tree.write("/proc/net/snmp", &table.replace(" 41 ", " many "));
        assert_eq!(
            told(&tree)[..2],
            [Err(Missing::Invalid), Ok(Sample::Count(88))]
        );
    }

    #[test]
    fn a_table_without_tcp_tells_nothing_of_it() {
        let tree = Tree::new("protocols-none");
        assert_eq!(told(&tree), [Err(Missing::Removed); 3]);
        tree.write("/proc/net/snmp", "Ip: Forwarding\nIp: 1\n");
        tree.write("/proc/net/sockstat", "TCP: inuse 41\n");
        assert_eq!(told(&tree), [Err(Missing::Unsupported); 3]);
    }
}
