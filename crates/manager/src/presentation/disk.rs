//! The Disk panel: the devices that hold a filesystem with the temperature
//! of their drive, the mounted filesystems, the busiest whole disk for the
//! chart, and the host's I/O stall pressure (D-135).

use std::collections::BTreeMap;

use dgxtop_core::entity::{Entity, EntityKind, HOST, attributes, block_layer};
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::Metric;
use dgxtop_core::pressure::PressureResource;
use dgxtop_core::snapshot::{Entry, Snapshot};
use dgxtop_core::view::{DiskDeviceView, DiskView, FilesystemView, Trend};

use super::cells::Cells;
use super::labels::label_text;
use super::pressure::pressure_view;
use super::ranking::{busier, larger};

/// Rows of devices, and of filesystems, kept.
const MAX_ROWS: usize = 32;
/// Devices a drive's temperature is looked for through: a volume on an
/// encrypted mapping on a partition of a disk is four.
const MAX_STACK_DEPTH: usize = 8;
const UNKNOWN: &str = "unknown";
const RATES: [Metric; 2] = [Metric::DiskReadBps, Metric::DiskWriteBps];

pub(crate) fn disk_view(cells: &Cells<'_>, width: usize) -> DiskView {
    let filesystems = filesystems(cells);
    let listed = listed_devices(cells, &filesystems);
    let charted = busiest_disk(cells, &listed);
    let trend = |metric| {
        charted.map_or_else(Trend::default, |disk| {
            cells.trend(metric, disk.id.as_str(), width)
        })
    };
    DiskView {
        read_trend: trend(Metric::DiskReadBps),
        write_trend: trend(Metric::DiskWriteBps),
        pressure: pressure_view(cells, PressureResource::Io, HOST),
        devices: listed
            .iter()
            .take(MAX_ROWS)
            .map(|device| device_view(cells, device))
            .collect(),
        filesystems: filesystems
            .iter()
            .take(MAX_ROWS)
            .map(|filesystem| filesystem_view(cells, filesystem))
            .collect(),
        charted: charted.map(|disk| device_view(cells, disk)),
    }
}

/// The device the panel charts.
pub(crate) fn charted_disk<'a>(cells: &Cells<'a>) -> Option<&'a Entity> {
    busiest_disk(cells, &listed_devices(cells, &filesystems(cells)))
}

/// The lately busiest whole disk (D-124): the bottom of its stack, so its
/// rates count every partition and volume on it. Where the system names no
/// whole disk, the busiest of the `listed` devices.
fn busiest_disk<'a>(cells: &Cells<'a>, listed: &[&'a Entity]) -> Option<&'a Entity> {
    let is_whole =
        |device: &Entity| device.attribute(attributes::BLOCK_LAYER) == Some(block_layer::DISK);
    let is_listed = |device: &Entity| listed.iter().any(|other| other.id == device.id);
    let busiest = ranked_devices(cells, is_whole).into_iter().next();
    busiest.or_else(|| ranked_devices(cells, is_listed).into_iter().next())
}

/// The devices the panel lists (D-124), the one with the largest filesystem
/// first, so a row keeps its place.
///
/// A device without a filesystem repeats what others tell (a whole disk
/// counts its partitions, an encrypted or LVM container the volumes on it)
/// or has no size to show (swap, an unused partition). Every device is
/// listed while none is known to hold a filesystem, and while the device
/// number of one is anonymous (btrfs, ZFS, bcachefs): its disks could
/// otherwise be the hidden ones.
fn listed_devices<'a>(cells: &Cells<'a>, filesystems: &[&'a Entity]) -> Vec<&'a Entity> {
    let mut sizes: BTreeMap<&EntityId, Option<f64>> = BTreeMap::new();
    let mut is_one_unplaced = false;
    for filesystem in filesystems {
        if let Some(device) = device_of(cells.snapshot, filesystem) {
            let size = cells.cell(Metric::FsTotal, filesystem.id.as_str());
            sizes.insert(&device.id, size.value_f64());
        } else {
            is_one_unplaced |= has_anonymous_device(filesystem);
        }
    }
    let is_every = sizes.is_empty() || is_one_unplaced;
    let size_of = |device: &Entity| sizes.get(&device.id).copied().flatten();
    let is_listed = |device: &Entity| is_every || sizes.contains_key(&device.id);
    let mut listed = ranked_devices(cells, is_listed);
    listed.sort_by(|left, right| larger(size_of(left), size_of(right)));
    listed
}

/// The block devices with rates that `include` keeps, the lately busier
/// first, then by name.
fn ranked_devices<'a>(cells: &Cells<'a>, include: impl Fn(&Entity) -> bool) -> Vec<&'a Entity> {
    let mut ranked: Vec<(Option<f64>, &Entity)> = cells
        .snapshot
        .entities
        .values()
        .filter(|entity| entity.kind == EntityKind::BlockDevice && include(entity))
        .filter(|device| cells.has_any(&RATES, device.id.as_str()))
        .map(|device| (cells.recent_rate(RATES, device.id.as_str()), device))
        .collect();
    ranked.sort_by(|(left_rate, left), (right_rate, right)| {
        busier(*left_rate, *right_rate).then_with(|| left.name.cmp(&right.name))
    });
    ranked.into_iter().map(|(_, device)| device).collect()
}

/// The block device a filesystem is on, by the number both have.
fn device_of<'a>(snapshot: &'a Snapshot, filesystem: &Entity) -> Option<&'a Entity> {
    let number = filesystem.attribute(attributes::MAJOR_MINOR)?;
    snapshot.entity(&format!("blockdev:{number}").into())
}

/// Whether the system gives it a device number of no disk (major 0).
fn has_anonymous_device(filesystem: &Entity) -> bool {
    let number = filesystem.attribute(attributes::MAJOR_MINOR);
    number.is_some_and(|number| number.starts_with("0:"))
}

fn device_view(cells: &Cells<'_>, device: &Entity) -> DiskDeviceView {
    let cell = |metric| cells.cell(metric, device.id.as_str());
    DiskDeviceView {
        entity_id: device.id.clone(),
        name: label_text(&device.name),
        read_bps: cell(Metric::DiskReadBps),
        write_bps: cell(Metric::DiskWriteBps),
        read_iops: cell(Metric::DiskReadIops),
        write_iops: cell(Metric::DiskWriteIops),
        await_ms: cell(Metric::DiskAwait),
        temperature: cells
            .cell_or_nothing(Metric::DiskTemperature, drive_temperature(cells, device)),
        busy: cell(Metric::DiskBusy),
    }
}

/// The temperature of the drive a device is on (D-92, D-124): its own, or
/// that of the first device below it with a sensor.
pub(super) fn drive_temperature<'a>(cells: &Cells<'a>, device: &'a Entity) -> Option<&'a Entry> {
    let mut device = device;
    for _ in 0..MAX_STACK_DEPTH {
        let told = cells.entry(Metric::DiskTemperature, device.id.as_str());
        if told.is_some() {
            return told;
        }
        device = cells.snapshot.entity(device.parent.as_ref()?)?;
        if device.kind != EntityKind::BlockDevice {
            return None;
        }
    }
    None
}

/// The mounted filesystems with a size, by where they are mounted.
fn filesystems<'a>(cells: &Cells<'a>) -> Vec<&'a Entity> {
    let mut filesystems: Vec<&Entity> = cells
        .snapshot
        .entities
        .values()
        .filter(|entity| entity.kind == EntityKind::Filesystem)
        .filter(|filesystem| cells.has_any(&[Metric::FsTotal], filesystem.id.as_str()))
        .collect();
    filesystems.sort_by_key(|filesystem| filesystem.attribute(attributes::MOUNT_POINT));
    filesystems
}

fn filesystem_view(cells: &Cells<'_>, filesystem: &Entity) -> FilesystemView {
    let cell = |metric| cells.cell(metric, filesystem.id.as_str());
    let text = |key| label_text(filesystem.attribute(key).unwrap_or(UNKNOWN));
    FilesystemView {
        mount_point: text(attributes::MOUNT_POINT),
        block_device: device_of(cells.snapshot, filesystem).map(|device| device.id.clone()),
        fs_type: text(attributes::FS_TYPE),
        used: cell(Metric::FsUsed),
        free: cell(Metric::FsFree),
        available: cell(Metric::FsAvailable),
        use_percent: cell(Metric::FsUsePercent),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{SCOPE_DEVICE, SCOPE_FILESYSTEM, SOC};
    use dgxtop_core::reading::Missing;
    use dgxtop_core::testing::{add, measured, missing, put, snapshot};
    use dgxtop_core::view::CellState;
    use dgxtop_state::Trends;

    use super::*;

    fn view(snapshot: &Snapshot) -> DiskView {
        let mut trends = Trends::default();
        trends.record(snapshot, 0);
        let cells = Cells {
            snapshot,
            trends: &trends,
            now_ns: 2,
        };
        let view = disk_view(&cells, 60);
        assert_eq!(
            charted_disk(&cells).map(|disk| &disk.id),
            view.charted.as_ref().map(|disk| &disk.entity_id)
        );
        view
    }

    fn names(view: &DiskView) -> Vec<&str> {
        view.devices.iter().map(|device| &*device.name).collect()
    }

    /// A device of a layer of the stack, on `parent`, with its read and
    /// write rates.
    fn device(
        snapshot: &mut Snapshot,
        (number, name): (&str, &str),
        layer: &str,
        parent: &str,
        rates: [f64; 2],
    ) {
        let id = format!("blockdev:{number}");
        let device = Entity::new(&*id, EntityKind::BlockDevice, name).within(parent);
        add(snapshot, device.with(attributes::BLOCK_LAYER, layer));
        for (metric, rate) in RATES.into_iter().zip(rates) {
            put(snapshot, metric, &*id, SCOPE_DEVICE, measured(rate, 1));
        }
    }

    fn mount(snapshot: &mut Snapshot, mount_point: &str, number: &str, size: f64) {
        let id = format!("fs:mnt:{mount_point}");
        let filesystem = Entity::new(&*id, EntityKind::Filesystem, mount_point)
            .with(attributes::MOUNT_POINT, mount_point)
            .with(attributes::MAJOR_MINOR, number);
        add(snapshot, filesystem);
        put(
            snapshot,
            Metric::FsTotal,
            &*id,
            SCOPE_FILESYSTEM,
            measured(size, 1),
        );
    }

    fn heat(snapshot: &mut Snapshot, entity: &str, celsius: f64) {
        let metric = Metric::DiskTemperature;
        put(snapshot, metric, entity, SCOPE_DEVICE, measured(celsius, 1));
    }

    /// nvme0n1 = p2 + p3 + p5; p5 = dm-0 = dm-1 (/) + dm-2 (swap).
    fn encrypted_disk() -> Snapshot {
        let mut snapshot = snapshot();
        let disk = "blockdev:259:0";
        for (named, layer, parent, rates) in [
            (("259:0", "nvme0n1"), "disk", HOST, [300.0, 80.0]),
            (("8:0", "sda"), "disk", HOST, [0.0, 0.0]),
            (("259:2", "nvme0n1p2"), "partition", disk, [0.0, 0.0]),
            (("259:3", "nvme0n1p3"), "partition", disk, [200.0, 0.0]),
            (("259:5", "nvme0n1p5"), "partition", disk, [100.0, 80.0]),
            (
                ("254:0", "dm-0"),
                "stacked",
                "blockdev:259:5",
                [100.0, 80.0],
            ),
            (
                ("254:1", "dm-1"),
                "stacked",
                "blockdev:254:0",
                [100.0, 76.0],
            ),
            (("254:2", "dm-2"), "stacked", "blockdev:254:0", [0.0, 4.0]),
        ] {
            device(&mut snapshot, named, layer, parent, rates);
        }
        mount(&mut snapshot, "/", "254:1", 1000.0);
        mount(&mut snapshot, "/mnt/data", "259:3", 1000.0);
        mount(&mut snapshot, "/mnt/image", "7:0", 1000.0);
        snapshot
    }

    /// Only devices with a filesystem are listed; the chart follows the
    /// busiest whole disk, which counts them all though it is no row. A
    /// filesystem on a device that is never listed (a loop image) changes
    /// neither.
    #[test]
    fn devices_with_a_filesystem_are_listed_and_the_whole_disk_is_charted() {
        let view = view(&encrypted_disk());
        assert_eq!(names(&view), ["dm-1", "nvme0n1p3"]);
        let links: Vec<Option<&str>> = view
            .filesystems
            .iter()
            .map(|filesystem| filesystem.block_device.as_ref().map(EntityId::as_str))
            .collect();
        assert_eq!(
            links,
            [Some("blockdev:254:1"), Some("blockdev:259:3"), None]
        );
        let charted = view.charted.unwrap();
        assert_eq!(charted.name, "nvme0n1");
        assert_eq!(charted.write_bps.value_f64(), Some(80.0));
        assert_eq!(view.read_trend.points, [Some(300.0)]);
    }

    /// The device number of a btrfs root names none of its disks, whose I/O
    /// would otherwise be hidden; and without any filesystem (a container's
    /// overlay root) there is nothing to choose by.
    #[test]
    fn every_device_is_listed_while_a_filesystem_has_no_place() {
        let mut snapshot = encrypted_disk();
        mount(&mut snapshot, "/pool", "0:45", 9.0);
        assert_eq!(view(&snapshot).devices.len(), 8);
        snapshot
            .entities
            .retain(|_, entity| entity.kind != EntityKind::Filesystem);
        assert_eq!(view(&snapshot).devices.len(), 8);
    }

    #[test]
    fn a_row_keeps_its_place_whatever_the_device_does() {
        let at = |efi_rate| {
            let mut snapshot = snapshot();
            for (named, rate) in [
                (("259:1", "nvme0n1p1"), efi_rate),
                (("259:2", "nvme0n1p2"), 1.0),
                (("0:9", "zram0"), 5e6),
            ] {
                device(&mut snapshot, named, "partition", HOST, [rate, 0.0]);
            }
            mount(&mut snapshot, "/boot/efi", "259:1", 500.0);
            mount(&mut snapshot, "/", "259:2", 9_000.0);
            mount(&mut snapshot, "/pool", "0:45", 100.0);
            names(&view(&snapshot)).join(" ")
        };
        assert_eq!(at(0.0), "nvme0n1p2 nvme0n1p1 zram0");
        assert_eq!(at(1e9), at(0.0));
    }

    /// Without the layers of the stack the busiest device is charted, and
    /// one that cannot be read is no idle one.
    #[test]
    fn the_busiest_device_is_charted_where_no_whole_disk_is_known() {
        let mut snapshot = snapshot();
        for (named, rates) in [
            (("8:0", "sda"), [10.0, 0.0]),
            (("259:0", "nvme0n1"), [1.0, 500.0]),
            (("8:16", "sdb"), [0.0, 0.0]),
        ] {
            device(&mut snapshot, named, "", HOST, rates);
        }
        for metric in RATES {
            let failed = missing(Missing::TimedOut, 1);
            put(&mut snapshot, metric, "blockdev:8:16", SCOPE_DEVICE, failed);
        }
        let view = view(&snapshot);
        assert_eq!(names(&view), ["nvme0n1", "sda", "sdb"]);
        assert_eq!(view.devices[2].read_bps.state, CellState::ReadFailed);
        assert_eq!(view.charted.as_ref(), view.devices.first());
    }

    /// A drive's temperature is that of its partitions and of the volumes
    /// on them (D-92, D-124); a device on no drive with a sensor has none.
    #[test]
    fn devices_show_the_temperature_of_their_drive() {
        let mut snapshot = encrypted_disk();
        add(&mut snapshot, Entity::new(SOC, EntityKind::Soc, "SoC"));
        device(&mut snapshot, ("253:0", "vda"), "disk", SOC, [0.0, 0.0]);
        heat(&mut snapshot, "blockdev:259:0", 58.85);
        heat(&mut snapshot, SOC, 90.0);
        snapshot
            .entities
            .retain(|_, entity| entity.kind != EntityKind::Filesystem);
        let view = view(&snapshot);
        let heat_of = |name: &str| {
            let device = view.devices.iter().find(|device| device.name == name);
            device.unwrap().temperature.value_f64()
        };
        for on_the_drive in ["nvme0n1", "nvme0n1p5", "dm-2"] {
            assert_eq!(heat_of(on_the_drive), Some(58.85), "{on_the_drive}");
        }
        assert_eq!((heat_of("sda"), heat_of("vda")), (None, None));
    }
}
