//! What goes over the network interfaces (`/proc/net/dev`), and what the
//! host's connections do.

mod protocols;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::{fmt, io};

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{Entity, EntityKind, SCOPE_INTERFACE, attributes, network_interface};
use dgxtop_core::identity::{Pid, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Adapter, Catalog, Missing, ReadGroup, Readings, Sample, Source};

use self::protocols::Protocols;
use crate::files::{KeptFile, Root, missing};
use crate::rows::{Rows, numbers};
use crate::told::{Told, fail, lacks, next_place, with_facts};

const CLASS: &str = "/sys/class/net";
/// Whether a host reaches only itself by it.
const LOOPBACK: &str = "loopback";
/// The `type` sysfs gives such an interface.
const LOOPBACK_TYPE: &str = "772";
const SOURCES: [(&str, Metric); 8] = [
    ("rx_bytes", Metric::NetRxBps),
    ("tx_bytes", Metric::NetTxBps),
    ("rx_packets", Metric::NetRxPackets),
    ("tx_packets", Metric::NetTxPackets),
    ("rx_errors", Metric::NetRxErrors),
    ("tx_errors", Metric::NetTxErrors),
    ("rx_dropped", Metric::NetRxDrops),
    ("tx_dropped", Metric::NetTxDrops),
];

/// Reads the interfaces of this network namespace.
pub struct Network {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    /// `net:[4026531840]`: in another one the number of an interface is
    /// another's.
    namespace: String,
    table: KeptFile,
    interfaces: Vec<Interface>,
    /// The places of what the interfaces tell.
    places: Range<u32>,
    protocols: Protocols,
    told: Told,
    text: Vec<u8>,
    buffer: Vec<u8>,
}

#[derive(Debug)]
struct Interface {
    /// How its row begins, up to its name.
    head: String,
    /// Its number, which no other gets before the next boot, unlike its
    /// name.
    index: u32,
    /// What the kernel calls it, by both.
    identity: String,
    /// Says that now. An open file goes with its interface, whatever that
    /// is called by then.
    identity_file: KeptFile,
    entity: Entity,
    /// Whether hardware is behind it.
    has_device: bool,
    missed: Missed,
    /// The place of the first of its [`SOURCES`].
    first: u32,
}

/// The packets the hardware had no room for: the table has them among the
/// dropped ones, the kernel's own count of those does not.
#[derive(Debug)]
struct Missed {
    file: KeptFile,
    packets: u64,
    /// What the table said when they were read. None can be added without
    /// that growing.
    dropped: Option<u64>,
}

impl fmt::Debug for Network {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Network");
        let debug = debug.field("interfaces", &self.interfaces);
        debug.finish_non_exhaustive()
    }
}

impl Network {
    #[must_use]
    pub fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        let namespace = root.link("/proc/self/ns/net").unwrap_or_default();
        Self {
            namespace: namespace.display().to_string(),
            table: root.keep("/proc/net/dev"),
            interfaces: Vec::new(),
            places: 0..0,
            protocols: Protocols::new(&root),
            told: Told::default(),
            text: Vec::new(),
            buffer: Vec::new(),
            root,
            clock,
        }
    }

    /// Finds the interfaces there are now.
    fn look(&mut self) -> io::Result<()> {
        let table = self.table.text(&mut self.text)?;
        let known = std::mem::take(&mut self.interfaces).into_iter();
        let mut known: HashMap<String, Interface> = known.map(|it| (it.head.clone(), it)).collect();
        let buffer = &mut self.buffer;
        for (name, _) in table.lines().filter_map(|row| row.split_once(':')) {
            let head = format!("{name}:");
            let interface = known
                .remove(&head)
                .and_then(|mut same| same.is_there(buffer).is_ok().then_some(same))
                .or_else(|| Interface::new(&self.root, &self.namespace, head, buffer));
            self.interfaces.extend(interface);
        }
        Ok(())
    }

    fn read_interfaces(&mut self, readings: &mut Readings) {
        let table = match self.table.text(&mut self.text) {
            Ok(table) => table,
            Err(error) => return fail(readings, &self.places, &error),
        };
        let mut rows = Rows::new(table);
        for interface in &mut self.interfaces {
            let samples = interface.samples(rows.after(&interface.head), &mut self.buffer);
            for (source, sample) in (interface.first..).zip(samples) {
                readings.tell(source, sample);
            }
        }
    }
}

impl Adapter for Network {
    fn discover(&mut self) -> Option<Catalog> {
        let mut found = Catalog::default();
        if let Err(error) = self.look()
            && self.interfaces.is_empty()
        {
            lacks(&mut found, "network", &error);
        }
        for interface in &mut self.interfaces {
            interface.discover(&self.root, &mut found);
        }
        self.places = 0..next_place(&found);
        self.protocols.discover(&mut found);
        self.told.news(found)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        match group {
            ReadGroup::Interfaces => self.read_interfaces(&mut readings),
            ReadGroup::Protocols => self.protocols.read(&mut self.buffer, &mut readings),
            _ => {}
        }
        readings
    }
}

impl Interface {
    /// `None` for one that went meanwhile.
    fn new(root: &Root, namespace: &str, head: String, buffer: &mut Vec<u8>) -> Option<Self> {
        let name = head.trim_start().strip_suffix(':')?;
        if name.contains(char::is_control) {
            return None;
        }
        let file = |file: &str| format!("{CLASS}/{name}/{file}");
        let mut identity_file = root.keep(&file("uevent"));
        let identity = identity_file.start(buffer).ok()?.to_owned();
        let index = Rows::new(&identity).after("IFINDEX=")?.parse().ok()?;
        let is_loopback = root.word(&file("type")).as_deref() == Some(LOOPBACK_TYPE);
        let id = network_interface(namespace, index);
        let entity = Entity::new(id, EntityKind::NetworkInterface, name)
            .with(attributes::IFNAME, name)
            .with(LOOPBACK, is_loopback.to_string());
        let missed = Missed {
            file: root.keep(&file("statistics/rx_missed_errors")),
            packets: 0,
            dropped: None,
        };
        Some(Self {
            index,
            identity,
            identity_file,
            entity,
            has_device: root.exists(&file("device")),
            missed,
            first: 0,
            head,
        })
    }

    /// Whether its name is still its own.
    fn is_there(&mut self, buffer: &mut Vec<u8>) -> Result<(), Missing> {
        let identity = self.identity_file.start(buffer);
        if identity.map_err(|error| missing(&error))? == self.identity {
            Ok(())
        } else {
            Err(Missing::Removed)
        }
    }

    fn discover(&mut self, root: &Root, found: &mut Catalog) {
        let word = |file: &str| root.word(&format!("{CLASS}/{}/{file}", self.entity.name));
        let state = word("operstate").unwrap_or_else(|| "unknown".to_owned());
        // A bridge or a tap tells a speed as well, which means nothing, and
        // a link that went down may tell its last one.
        let has_link = self.has_device && state == "up";
        let speed = has_link.then(|| word("speed")).flatten();
        let speed = speed.and_then(|speed| speed.parse().ok());
        let speed = speed.filter(|megabits: &u32| *megabits > 0);
        let entity = self.entity.clone().with(attributes::OPERSTATE, state);
        let entity = with_facts(entity, [(attributes::LINK_SPEED, speed)]);
        found.entities.push(entity);
        let series = Series::new(SOURCES[0].1, self.entity.id.clone(), SCOPE_INTERFACE);
        let places = SOURCES.map(|(channel, metric)| {
            let id = format!("network:netif.{}:{channel}", self.index);
            let source = Source::new(id, series.of(metric), ReadGroup::Interfaces);
            let is_rate = matches!(metric, Metric::NetRxBps | Metric::NetTxBps);
            found.add(if is_rate { source.derived() } else { source })
        });
        self.first = places[0];
    }

    /// Its [`SOURCES`], by its row in the table.
    fn samples(
        &mut self,
        row: Option<&str>,
        buffer: &mut Vec<u8>,
    ) -> [Result<Sample, Missing>; SOURCES.len()] {
        let columns = row
            .ok_or(Missing::Removed)
            .and_then(numbers::<12>)
            // Looked at after the table: the row may be of the next one with
            // the name.
            .and_then(|columns| self.is_there(buffer).map(|()| columns));
        let columns = match columns {
            Ok(columns) => columns,
            Err(why) => return [Err(why); SOURCES.len()],
        };
        let [received, packets, errors, dropped, ..] = columns;
        let [.., sent, sent_packets, sent_errors, sent_dropped] = columns;
        let total = |count| Sample::Level(Scalar::Whole(count));
        [
            Ok(Sample::Count(received)),
            Ok(Sample::Count(sent)),
            Ok(total(packets)),
            Ok(total(sent_packets)),
            Ok(total(errors)),
            Ok(total(sent_errors)),
            self.missed.leaves_of(dropped, buffer).map(total),
            Ok(total(sent_dropped)),
        ]
    }
}

impl Missed {
    /// What is left of `dropped` packets without them.
    fn leaves_of(&mut self, dropped: u64, buffer: &mut Vec<u8>) -> Result<u64, Missing> {
        if self.dropped != Some(dropped) {
            self.packets = self.file.number(buffer)?;
            self.dropped = Some(dropped);
        }
        Ok(dropped.saturating_sub(self.packets))
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::files::tests::Tree;

    const HEADER: &str = "Inter-|   Receive  | Transmit\n face |bytes packets errs |bytes\n";
    const LO: &str = "    lo:     100       1    0    0    0     0          0         0      100       1    0    0    0     0       0          0\n";
    const ENO1: &str = "  eno1: 5000000    4000    3    7    0     0          0         9  6000000    5000    4    2    0     0       0          0\n";

    struct Rig {
        tree: Tree,
        network: Network,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let tree = Tree::new(&format!("network-{name}"));
            tree.say("/proc/self/ns/net", "net:[4026531840]");
            let network = Network::new(tree.root(), FakeClock::new(9));
            Self { tree, network }
        }

        fn table(&self, rows: &[&str]) {
            let table = format!("{HEADER}{}", rows.concat());
            self.tree.write("/proc/net/dev", &table);
        }

        fn interface(&self, name: &str, index: u32, kind: &str, missed: u64) {
            for (file, text) in [
                ("uevent", format!("INTERFACE={name}\nIFINDEX={index}")),
                ("type", kind.to_owned()),
                ("operstate", "up".to_owned()),
                ("statistics/rx_missed_errors", missed.to_string()),
            ] {
                let path = format!("{CLASS}/{name}/{file}");
                self.tree.write(&path, &format!("{text}\n"));
            }
        }

        /// What an interface says of the speed of its link.
        fn speed(&self, name: &str, speed: &str) {
            let path = format!("{CLASS}/{name}/speed");
            self.tree.write(&path, &format!("{speed}\n"));
        }

        /// The interfaces with the speed of their links.
        fn links(&mut self) -> Vec<(String, Option<u64>)> {
            self.network.discover();
            let interfaces = self.network.told.last().unwrap().entities.iter();
            let links = interfaces.map(|it| (it.name.clone(), it.number(attributes::LINK_SPEED)));
            links.collect()
        }

        fn samples(&mut self) -> Vec<Result<Sample, Missing>> {
            let readings = self.network.read(ReadGroup::Interfaces, &[]);
            readings
                .values
                .iter()
                .map(|reading| reading.sample)
                .collect()
        }
    }

    const fn total(count: u64) -> Sample {
        Sample::Level(Scalar::Whole(count))
    }

    #[test]
    fn one_table_tells_every_interface() {
        let mut rig = Rig::new("table");
        rig.interface("lo", 1, "772", 0);
        rig.interface("eno1", 2, "1", 5);
        rig.table(&[LO, ENO1]);
        let found = rig.network.discover().unwrap();
        assert_eq!(rig.network.discover(), None, "no news");
        let ids: Vec<&str> = found.entities.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(
            ids,
            ["netif:net:[4026531840]:1", "netif:net:[4026531840]:2"]
        );
        let told = |nth: usize, key| found.entities[nth].attribute(key);
        assert_eq!(told(0, LOOPBACK), Some("true"));
        assert_eq!(told(1, LOOPBACK), Some("false"));
        assert_eq!(told(1, attributes::OPERSTATE), Some("up"));
        assert_eq!(found.sources[8].id.as_str(), "network:netif.2:rx_bytes");
        let expected = [
            Ok(Sample::Count(5_000_000)),
            Ok(Sample::Count(6_000_000)),
            Ok(total(4_000)),
            Ok(total(5_000)),
            Ok(total(3)),
            Ok(total(4)),
            // Five of the seven are the ones the hardware missed.
            Ok(total(2)),
            Ok(total(2)),
        ];
        assert_eq!(rig.samples()[8..], expected);
    }

    #[test]
    fn the_missed_packets_are_read_when_more_were_dropped() {
        let mut rig = Rig::new("missed");
        rig.interface("eno1", 2, "1", 5);
        rig.table(&[ENO1]);
        rig.network.discover();
        assert_eq!(rig.samples()[6], Ok(total(2)));
        rig.interface("eno1", 2, "1", 6);
        assert_eq!(
            rig.samples()[6],
            Ok(total(2)),
            "nothing says there are more"
        );
        let dropped = ENO1.replace(" 3    7 ", " 3    8 ");
        rig.table(&[&dropped]);
        assert_eq!(rig.samples()[6], Ok(total(2)));
        assert_eq!(rig.samples()[7], Ok(total(2)));
    }

    #[test]
    fn an_interface_that_got_a_name_again_is_another() {
        let mut rig = Rig::new("again");
        rig.interface("eno1", 2, "1", 0);
        rig.table(&[ENO1]);
        rig.network.discover();
        rig.interface("eno1", 3, "1", 0);
        assert_eq!(rig.samples(), [Err(Missing::Removed); 8]);
        let found = rig.network.discover().unwrap();
        assert_eq!(found.entities[0].id.as_str(), "netif:net:[4026531840]:3");
        assert_eq!(rig.samples()[0], Ok(Sample::Count(5_000_000)));
        rig.table(&[LO]);
        assert_eq!(rig.samples(), [Err(Missing::Removed); 8]);
    }

    #[test]
    fn only_the_link_of_a_device_that_is_up_has_a_speed() {
        let mut rig = Rig::new("speed");
        let link = |name: &str, speed| (name.to_owned(), speed);
        rig.interface("eno1", 2, "1", 0);
        rig.table(&[ENO1]);
        assert_eq!(rig.links(), [link("eno1", None)]);
        // A bridge or a tap says this of a link that is not there.
        rig.speed("eno1", "10000");
        assert_eq!(rig.links(), [link("eno1", None)], "nothing is behind it");
        let device = format!("{CLASS}/eno1/device/vendor");
        rig.tree.write(&device, "0x8086\n");
        rig.interface("eno1", 3, "1", 0);
        rig.speed("eno1", "1000");
        assert_eq!(rig.links(), [link("eno1", Some(1_000))]);
        for no_speed in ["-1", "0", ""] {
            rig.speed("eno1", no_speed);
            assert_eq!(rig.links(), [link("eno1", None)], "{no_speed}");
        }
        rig.speed("eno1", "2500");
        assert_eq!(rig.links(), [link("eno1", Some(2_500))]);
        let state = format!("{CLASS}/eno1/operstate");
        rig.tree.write(&state, "down\n");
        assert_eq!(rig.links(), [link("eno1", None)], "its last speed");
    }

    /// The files of an interface that are open stay the same one's when its
    /// name goes to another.
    #[test]
    fn a_renamed_interface_leaves_nothing_to_the_next_with_its_name() {
        let mut rig = Rig::new("renamed");
        rig.interface("eno1", 2, "1", 0);
        rig.speed("eno1", "1000");
        let device = format!("{CLASS}/eno1/device/vendor");
        rig.tree.write(&device, "0x8086\n");
        rig.table(&[ENO1]);
        assert_eq!(rig.links(), [("eno1".to_owned(), Some(1_000))]);
        assert_eq!(rig.samples()[0], Ok(Sample::Count(5_000_000)));

        let uevent = format!("{CLASS}/eno1/uevent");
        rig.tree.write(&uevent, "INTERFACE=lan0\nIFINDEX=2\n");
        rig.tree
            .rename(&format!("{CLASS}/eno1"), &format!("{CLASS}/lan0"));
        // A tap that comes later gets the name.
        rig.interface("eno1", 7, "1", 0);
        rig.speed("eno1", "10000");
        rig.table(&[&ENO1.replace("eno1", "lan0"), ENO1]);
        assert_eq!(rig.samples(), [Err(Missing::Removed); 8], "not the tap's");
        let expected = [("lan0".to_owned(), Some(1_000)), ("eno1".to_owned(), None)];
        assert_eq!(rig.links(), expected);
        let entities = rig.network.told.last().unwrap().entities.iter();
        let ids: Vec<&str> = entities.map(|it| it.id.as_str()).collect();
        assert_eq!(
            ids,
            ["netif:net:[4026531840]:2", "netif:net:[4026531840]:7"]
        );
    }

    #[test]
    fn each_group_is_read_by_itself() {
        let mut rig = Rig::new("groups");
        rig.interface("eno1", 2, "1", 0);
        rig.table(&[ENO1]);
        let found = rig.network.discover().unwrap();
        let mut told = 0;
        for group in [ReadGroup::Interfaces, ReadGroup::Protocols] {
            // What the interfaces cannot tell says nothing of the rest.
            rig.tree.spoil("/proc/net/dev");
            let readings = rig.network.read(group, &[]);
            for reading in &readings.values {
                assert_eq!(found.sources[reading.source as usize].group, group);
            }
            told += readings.values.len();
        }
        assert_eq!((told, found.sources.len()), (11, 11));
    }

    #[test]
    fn a_table_that_cannot_be_read_takes_no_interface_away() {
        let mut rig = Rig::new("unreadable");
        assert_eq!(rig.network.discover().unwrap().absent.len(), 1);
        rig.interface("eno1", 2, "1", 0);
        rig.table(&[ENO1]);
        assert_eq!(rig.network.discover().unwrap().entities.len(), 1);
        rig.tree.spoil("/proc/net/dev");
        assert_eq!(rig.network.discover(), None);
        assert_eq!(rig.samples(), [Err(Missing::Invalid); 8]);
    }
}
