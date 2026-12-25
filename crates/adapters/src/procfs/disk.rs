//! What the block devices do (`/proc/diskstats`) and how they are stacked on
//! each other (`/sys/class/block`, D-124).

use std::collections::HashMap;
use std::ops::Range;

use dgxtop_core::entity::{
    Entity, EntityKind, SCOPE_DEVICE, SCOPE_PARTITION, attributes, block_device, block_layer,
};
use dgxtop_core::identity::{EntityId, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use crate::files::{KeptFile, Root};
use crate::rows::{Rows, numbers};
use crate::told::{fail, lacks, next_place, tell_row};

const CLASS: &str = "/sys/class/block";
/// Where the kernel keeps the devices no hardware is behind.
const VIRTUAL: &str = "/sys/devices/virtual/block";
/// The kernel counts in sectors of this size whatever the device's own is.
const SECTOR_BYTES: u64 = 512;
/// The longest name of a device; the kernel's own limit is half of it.
const MAX_NAME_BYTES: usize = 64;
const SOURCES: [(&str, Metric); 5] = [
    ("sectors_read", Metric::DiskReadBps),
    ("sectors_written", Metric::DiskWriteBps),
    ("reads_completed", Metric::DiskReadIops),
    ("writes_completed", Metric::DiskWriteIops),
    ("read_time_ms", Metric::DiskAwait),
];

#[derive(Debug)]
pub(super) struct Disks {
    file: KeptFile,
    devices: Vec<Device>,
    places: Range<u32>,
}

#[derive(Debug)]
struct Device {
    /// How its row begins, up to its name: another device that gets its
    /// number has another row.
    head: String,
    /// `8.0`, in the ids of its sources.
    number: String,
    entity: Entity,
    scope: &'static str,
    /// The place of the first of its [`SOURCES`].
    first: u32,
}

impl Disks {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            file: root.keep("/proc/diskstats"),
            devices: Vec::new(),
            places: 0..0,
        }
    }

    pub(super) fn discover(&mut self, root: &Root, buffer: &mut Vec<u8>, found: &mut Catalog) {
        match self.file.text(buffer) {
            Ok(text) => {
                let known = std::mem::take(&mut self.devices).into_iter();
                let mut known: HashMap<String, Device> =
                    known.map(|device| (device.head.clone(), device)).collect();
                let device = |row| {
                    let (head, _) = split_head(row)?;
                    // What a disk is built on can change while it runs.
                    let same = known.remove(head).filter(Device::is_partition);
                    same.or_else(|| Device::new(root, head))
                };
                self.devices = text.lines().filter_map(device).collect();
            }
            Err(error) if self.devices.is_empty() => return lacks(found, "disk", &error),
            // They are the ones of the last look.
            Err(_) => {}
        }
        let first = next_place(found);
        for device in &mut self.devices {
            device.discover(found);
        }
        self.places = first..next_place(found);
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let text = match self.file.text(buffer) {
            Ok(text) => text,
            Err(error) => return fail(readings, &self.places, &error),
        };
        let mut rows = Rows::new(text);
        for device in &self.devices {
            tell_row(readings, device.first, samples(rows.after(&device.head)));
        }
    }
}

/// `   8       0 sda ` and what follows it.
fn split_head(row: &str) -> Option<(&str, &str)> {
    let mut rest = row;
    for _ in 0..3 {
        (_, rest) = rest.trim_ascii_start().split_once(' ')?;
    }
    Some((row.strip_suffix(rest)?, rest))
}

/// The [`SOURCES`] of a device.
fn samples(row: Option<&str>) -> Result<[Sample; SOURCES.len()], Missing> {
    let counters = numbers::<8>(row.ok_or(Missing::Removed)?)?;
    let [
        reads,
        _merged,
        sectors_read,
        read_ms,
        writes,
        _merged_too,
        sectors_written,
        write_ms,
    ] = counters;
    let bytes = |sectors: u64| Sample::Count(sectors.saturating_mul(SECTOR_BYTES));
    Ok([
        bytes(sectors_read),
        bytes(sectors_written),
        Sample::Count(reads),
        Sample::Count(writes),
        Sample::Share {
            part: read_ms.saturating_add(write_ms),
            whole: reads.saturating_add(writes),
        },
    ])
}

impl Device {
    /// The device whose row begins with `head`; `None` for one in memory or
    /// on a file, whose I/O is none or counted elsewhere already.
    fn new(root: &Root, head: &str) -> Option<Self> {
        let mut columns = head.split_ascii_whitespace();
        let (major, minor, name) = (columns.next()?, columns.next()?, columns.next()?);
        if name.starts_with("ram") || name.starts_with("loop") {
            return None;
        }
        let layer = Layer::of(root, &sysfs_name(name)?);
        let id = block_device(major.parse().ok()?, minor.parse().ok()?);
        let mut entity = Entity::new(id, EntityKind::BlockDevice, name)
            .with(attributes::MAJOR_MINOR, format!("{major}:{minor}"))
            .with(attributes::DEVICE, name);
        if let Some(name) = layer.name {
            entity = entity.with(attributes::BLOCK_LAYER, name);
        }
        if let Some(below) = layer.below {
            entity = entity.within(below);
        }
        Some(Self {
            head: head.to_owned(),
            number: format!("{major}.{minor}"),
            entity,
            scope: match layer.name {
                Some(block_layer::PARTITION) => SCOPE_PARTITION,
                _ => SCOPE_DEVICE,
            },
            first: 0,
        })
    }

    fn is_partition(&self) -> bool {
        self.scope == SCOPE_PARTITION
    }

    fn discover(&mut self, found: &mut Catalog) {
        found.entities.push(self.entity.clone());
        let series = Series::new(SOURCES[0].1, self.entity.id.clone(), self.scope);
        let places = SOURCES.map(|(channel, metric)| {
            let id = format!("procfs:blockdev.{}:{channel}", self.number);
            found.add(Source::new(id, series.of(metric), ReadGroup::Disk).derived())
        });
        self.first = places[0];
    }
}

/// What sysfs calls a device: a name may hold `/`, a folder's cannot.
fn sysfs_name(name: &str) -> Option<String> {
    let is_plain = name.len() <= MAX_NAME_BYTES
        && !matches!(name, "." | "..")
        && !name.contains(char::is_control);
    is_plain.then(|| name.replace('/', "!"))
}

/// Where a device sits in its stack.
struct Layer {
    /// One of [`block_layer`]; `None` when sysfs cannot tell.
    name: Option<&'static str>,
    /// A partition's disk, or the one device it is built on: what is known
    /// of that one, its temperature for one, holds for it too.
    below: Option<EntityId>,
}

impl Layer {
    fn of(root: &Root, name: &str) -> Self {
        let folder = format!("{CLASS}/{name}");
        let place = root.real_path(&folder).ok();
        if root.exists(&format!("{folder}/partition")) {
            let disk = place.as_deref().and_then(|place| place.parent()?.to_str());
            return Self {
                name: Some(block_layer::PARTITION),
                below: disk.and_then(|disk| device_at(root, disk)),
            };
        }
        let slaves = root.names(&format!("{folder}/slaves")).unwrap_or_default();
        if !slaves.is_empty() {
            let below = match slaves.as_slice() {
                [slave] => device_at(root, &format!("{folder}/slaves/{slave}")),
                _ => None,
            };
            return Self {
                name: Some(block_layer::STACKED),
                below,
            };
        }
        let layer = |is_virtual| {
            if is_virtual {
                block_layer::VIRTUAL
            } else {
                block_layer::DISK
            }
        };
        Self {
            name: place.map(|place| layer(place.starts_with(VIRTUAL))),
            below: None,
        }
    }
}

/// The device whose sysfs folder is `folder`.
fn device_at(root: &Root, folder: &str) -> Option<EntityId> {
    let number = root.word(&format!("{folder}/dev"))?;
    let (major, minor) = number.split_once(':')?;
    Some(block_device(major.parse().ok()?, minor.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    const DISK: &str = "/sys/devices/pci0000:00/nvme/nvme0/nvme0n1";

    struct Rig {
        tree: Tree,
        disks: Disks,
    }

    impl Rig {
        /// A disk with a partition, and what is built on them.
        fn new(name: &str) -> Self {
            let tree = Tree::new(&format!("disk-{name}"));
            let partition = format!("{DISK}/nvme0n1p1");
            tree.write(&format!("{DISK}/dev"), "259:0\n");
            tree.write(&format!("{partition}/dev"), "259:1\n");
            tree.write(&format!("{partition}/partition"), "1\n");
            tree.link(&format!("{CLASS}/nvme0n1"), DISK);
            tree.link(&format!("{CLASS}/nvme0n1p1"), &partition);
            let rig = Self {
                disks: Disks::new(&tree.root()),
                tree,
            };
            rig.on("dm-0", "254:0", &[("nvme0n1p1", &partition)]);
            rig.on("dm-1", "254:1", &[("dm-0", &format!("{VIRTUAL}/dm-0"))]);
            let both = [("nvme0n1", DISK), ("sda", "/sys/class/block/sda")];
            rig.on("md0", "9:0", &both);
            rig.on("zram0", "252:0", &[]);
            rig
        }

        /// A device without hardware, on others.
        fn on(&self, name: &str, number: &str, slaves: &[(&str, &str)]) {
            let folder = format!("{VIRTUAL}/{name}");
            self.tree.write(&format!("{folder}/dev"), number);
            self.tree.link(&format!("{CLASS}/{name}"), &folder);
            for (slave, place) in slaves {
                self.tree.link(&format!("{folder}/slaves/{slave}"), place);
            }
        }

        fn rows(&self, devices: &[&str]) {
            let row = |device: &&str| format!(" {device} 10 0 80 1 20 0 160 2 0 3 3 0 0\n");
            let rows: String = devices.iter().map(row).collect();
            self.tree.write("/proc/diskstats", &rows);
        }

        fn discover(&mut self) -> Catalog {
            let mut found = Catalog::default();
            let root = self.tree.root();
            self.disks.discover(&root, &mut Vec::new(), &mut found);
            found
        }

        fn samples(&mut self) -> Vec<Result<Sample, Missing>> {
            let mut readings = Readings::new(ReadGroup::Disk, 0);
            self.disks.read(&mut Vec::new(), &mut readings);
            readings.values.iter().map(|it| it.sample).collect()
        }
    }

    #[test]
    fn a_device_hangs_below_the_one_it_is_built_on() {
        let mut rig = Rig::new("stack");
        rig.rows(&[
            "259       0 nvme0n1",
            "259       1 nvme0n1p1",
            "  7       0 loop0",
            "  1       0 ram0",
            "254       0 dm-0",
            "254       1 dm-1",
            "  9       0 md0",
            "252       0 zram0",
            "  8       0 sda",
        ]);
        let found = rig.discover();
        let told: Vec<_> = found
            .entities
            .iter()
            .map(|it| {
                let layer = it.attribute(attributes::BLOCK_LAYER);
                (
                    it.name.as_str(),
                    layer,
                    it.parent.as_ref().unwrap().as_str(),
                )
            })
            .collect();
        let expected = [
            ("nvme0n1", Some(block_layer::DISK), "host"),
            ("nvme0n1p1", Some(block_layer::PARTITION), "blockdev:259:0"),
            ("dm-0", Some(block_layer::STACKED), "blockdev:259:1"),
            ("dm-1", Some(block_layer::STACKED), "blockdev:254:0"),
            // On several, so on none of them.
            ("md0", Some(block_layer::STACKED), "host"),
            ("zram0", Some(block_layer::VIRTUAL), "host"),
            ("sda", None, "host"),
        ];
        assert_eq!(told, expected);
        let scope = |nth: usize| found.sources[nth * SOURCES.len()].series.scope.as_str();
        assert_eq!([0, 1, 2].map(scope), ["device", "partition", "device"]);
        let id = found.sources[SOURCES.len()].id.as_str();
        assert_eq!(id, "procfs:blockdev.259.1:sectors_read");
        assert_eq!(rig.discover(), found);
        // The mirror loses a disk.
        rig.tree.remove(&format!("{VIRTUAL}/md0/slaves/sda"));
        let parent = rig.discover().entities[4].parent.clone();
        assert_eq!(parent, Some(block_device(259, 0)));
    }

    #[test]
    fn a_device_that_went_takes_only_its_own_with_it() {
        let mut rig = Rig::new("went");
        assert_eq!(rig.discover().absent[0].what, "disk");
        rig.rows(&["259       0 nvme0n1", "  8       0 sda"]);
        assert_eq!(rig.discover().sources.len(), 10);
        let there = [
            Ok(Sample::Count(80 * SECTOR_BYTES)),
            Ok(Sample::Count(160 * SECTOR_BYTES)),
            Ok(Sample::Count(10)),
            Ok(Sample::Count(20)),
            Ok(Sample::Share { part: 3, whole: 30 }),
        ];
        assert_eq!(rig.samples()[5..], there);
        // Another disk got the number of the one that went.
        rig.rows(&["259       0 nvme0n1", "  8       0 sdb"]);
        let samples = rig.samples();
        assert_eq!(samples[..5], there);
        assert_eq!(samples[5..], [Err(Missing::Removed); 5]);
        rig.tree.spoil("/proc/diskstats");
        assert_eq!(rig.discover().sources.len(), 10, "the last ones stay");
        assert_eq!(rig.samples(), [Err(Missing::Invalid); 10]);
    }

    #[test]
    fn a_name_never_leads_out_of_its_folder() {
        assert_eq!(sysfs_name("cciss/c0d0").as_deref(), Some("cciss!c0d0"));
        assert_eq!(sysfs_name("../../etc").as_deref(), Some("..!..!etc"));
        for name in ["..", ".", "bad\u{1b}name", "x".repeat(65).as_str()] {
            assert_eq!(sysfs_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_head_is_what_the_kernel_wrote() {
        let row = "   8       1 sda1 12 0 96 4 1 0 8 0";
        assert_eq!(
            split_head(row),
            Some(("   8       1 sda1 ", "12 0 96 4 1 0 8 0"))
        );
        assert_eq!(split_head("   8       1 sda1"), None);
        assert_eq!(split_head(""), None);
    }
}
