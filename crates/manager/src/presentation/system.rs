//! The System view (D-167): the machine itself. Who holds its RAM, how warm
//! its parts are, what its fans, its drives, its connections and its kernel
//! do, and what it is.
//!
//! A part the machine does not tell of is not in the view.

use dgxtop_core::entity::{
    CPU, Entity, EntityKind, HOST, MEMORY, attributes, block_layer, gpu_with_model,
};
use dgxtop_core::metric::Metric;
use dgxtop_core::reading::SampleKind;
use dgxtop_core::snapshot::Entry;
use dgxtop_core::view::{
    DriveView, FanView, InterfaceView, KernelView, MemoryCounters, MemoryHolder, MemoryPart,
    MetricCell, PartTemperature, SystemView,
};

use super::cells::Cells;
use super::cpu::rows_of;
use super::disk::drive_temperature;
use super::fans::{card_fans, fastest, machine_fans};
use super::gpus::{gpus, unified_gpus};
use super::labels::label_text;
use super::network::{connections, interface_view, ranked_interfaces};

/// What an adapter calls a pin of the board that nobody names.
const UNNAMED_PIN: &str = "voltage pin";
/// Rows kept of each list.
const MAX_ROWS: usize = 32;
/// Who holds the RAM, in the order they are drawn in: together all of it.
const HOLDERS: [(MemoryHolder, Metric); 6] = [
    (MemoryHolder::Kernel, Metric::MemoryKernel),
    (MemoryHolder::Devices, Metric::MemoryDevices),
    (MemoryHolder::Programs, Metric::MemoryPrograms),
    (MemoryHolder::Shared, Metric::MemoryShared),
    (MemoryHolder::Cache, Metric::MemoryFiles),
    (MemoryHolder::Free, Metric::MemoryFree),
];
const HOST_KEYS: [&str; 8] = [
    attributes::PRODUCT,
    attributes::FIRMWARE,
    attributes::OPERATING_SYSTEM,
    attributes::DGX_RELEASE,
    attributes::CPU_MODEL,
    attributes::CPU_GOVERNOR,
    attributes::CPU_FREQUENCY_DRIVER,
    attributes::RESTART_REQUIRED,
];

/// The view, with charts of so many `points`.
pub(crate) fn system_view(cells: &Cells<'_>, points: usize) -> SystemView {
    let memory = |metric| cells.cell(metric, MEMORY);
    let host = |metric| cells.cell(metric, HOST);
    let all = |metric| cells.cell(metric, CPU);
    SystemView {
        memory_total: memory(Metric::MemoryTotal),
        memory_parts: memory_parts(cells, points),
        unified_memory: !unified_gpus(cells.snapshot).is_empty(),
        memory: MemoryCounters {
            huge_pages: memory(Metric::MemoryHugePages),
            dirty: memory(Metric::MemoryDirty),
            writeback: memory(Metric::MemoryWriteback),
            committed: memory(Metric::MemoryCommitted),
            commit_limit: memory(Metric::MemoryCommitLimit),
            major_faults: memory(Metric::MemoryMajorFaults),
        },
        temperatures: part_temperatures(cells, points),
        fans: fans(cells),
        voltages: voltages(cells),
        drives: drives(cells),
        links: links(cells),
        connections: connections(cells),
        kernel: KernelView {
            context_switches: all(Metric::CpuContextSwitches),
            interrupts: all(Metric::CpuInterrupts),
            tasks_started: host(Metric::CpuTasksStarted),
            tasks_running: host(Metric::CpuTasksRunning),
            tasks_blocked: host(Metric::CpuTasksBlocked),
            tasks_total: host(Metric::CpuTasksTotal),
            throttle_time: rows_of(cells, Metric::CpuThrottleTime),
            cpus_held_back: all(Metric::CpuHeldBack),
        },
        attributes: attributes(cells),
    }
}

/// The rails that have a name: what a pin without one measures only its
/// maker knows.
fn voltages(cells: &Cells<'_>) -> Vec<(String, MetricCell)> {
    let rails = cells.each(EntityKind::Sensor, Metric::BoardVoltage);
    let rails = rails.into_iter();
    let named = rails.filter(|(label, _)| !label.starts_with(UNNAMED_PIN));
    named
        .map(|(label, entry)| (label, cells.cell_of(entry)))
        .collect()
}

/// Who holds the RAM; nobody while one of the parts is not known.
fn memory_parts(cells: &Cells<'_>, points: usize) -> Vec<MemoryPart> {
    let parts = HOLDERS.map(|(holder, metric)| {
        Some(MemoryPart {
            holder,
            bytes: cells.cell(metric, MEMORY).value?.whole()?,
            trend: cells.trend(metric, MEMORY, points),
        })
    });
    parts.into_iter().collect::<Option<_>>().unwrap_or_default()
}

/// Every part with a sensor: the CPU, the GPUs, the drives, the rest of the
/// board.
fn part_temperatures(cells: &Cells<'_>, points: usize) -> Vec<PartTemperature> {
    let soc = cells.snapshot.values.of(Metric::SocTemperature).iter();
    let soc = soc.map(|entry| ("SoC".to_owned(), entry));
    let gpus = gpus(cells.snapshot).into_iter().filter_map(|gpu| {
        let entry = cells.entry(Metric::GpuTemperature, gpu.id.as_str())?;
        Some((name_of(gpu), entry))
    });
    let drives = whole_drives(cells).into_iter().filter_map(|drive| {
        let entry = drive_temperature(cells, drive)?;
        Some((label_text(&drive.name), entry))
    });
    let board = cells.each(EntityKind::Sensor, Metric::BoardTemperature);
    let parts = cpu_temperatures(cells).chain(soc).chain(gpus);
    let parts = parts.chain(drives).chain(board);
    let parts = parts.map(|(label, entry)| PartTemperature {
        label,
        cell: cells.cell_of(entry),
        trend: cells.trends.trend(&entry.series, points),
    });
    let told = parts.filter(|part| part.cell.is_reported());
    told.take(MAX_ROWS).collect()
}

/// Each CPU package, and the clusters of one that has no sensor of its own
/// and only the hottest of theirs (D-137).
fn cpu_temperatures<'a>(cells: &Cells<'a>) -> impl Iterator<Item = (String, &'a Entry)> + use<'a> {
    let packages = cells
        .snapshot
        .values
        .of(Metric::CpuTemperaturePackage)
        .iter();
    let packages = packages.filter(|package| package.kind != SampleKind::Derived);
    let is_only = packages.clone().count() == 1;
    let clusters = cells
        .snapshot
        .values
        .of(Metric::CpuTemperatureCluster)
        .iter();
    packages.chain(clusters).map(move |entry| {
        let scope = entry.series.scope.as_str();
        let label = match scope.split_once(':') {
            Some(("package", _)) if is_only => "CPU".to_owned(),
            Some((_, name)) => format!("CPU {}", label_text(name)),
            None => label_text(scope),
        };
        (label, entry)
    })
}

/// The machine's own fans, then the fastest on each GPU's card.
fn fans(cells: &Cells<'_>) -> Vec<FanView> {
    let cards = gpus(cells.snapshot).into_iter().filter_map(|gpu| {
        let fastest = fastest(card_fans(cells, gpu))?;
        Some(FanView {
            label: name_of(gpu),
            ..fastest
        })
    });
    let fans = machine_fans(cells).into_iter().chain(cards);
    fans.take(MAX_ROWS).collect()
}

/// `GPU 0 · RTX 5080`.
fn name_of(gpu: &Entity) -> String {
    gpu_with_model(&gpu.gpu_label(), &label_text(&gpu.name))
}

/// The drives themselves, not what is built on them.
fn whole_drives<'a>(cells: &Cells<'a>) -> Vec<&'a Entity> {
    let entities = cells.snapshot.entities.values();
    let is_drive = |entity: &&Entity| {
        entity.kind == EntityKind::BlockDevice
            && entity.attribute(attributes::BLOCK_LAYER) == Some(block_layer::DISK)
    };
    let mut drives: Vec<&Entity> = entities.filter(is_drive).collect();
    drives.sort_by(|left, right| left.name.cmp(&right.name));
    drives.truncate(MAX_ROWS);
    drives
}

fn drives(cells: &Cells<'_>) -> Vec<DriveView> {
    let view = |drive: &Entity| {
        let cell = |metric| cells.cell(metric, drive.id.as_str());
        let text = |key| drive.attribute(key).map(label_text);
        DriveView {
            entity_id: drive.id.clone(),
            name: label_text(&drive.name),
            model: text(attributes::MODEL),
            link: text(attributes::PCIE_LINK),
            read_bps: cell(Metric::DiskReadBps),
            write_bps: cell(Metric::DiskWriteBps),
            busy: cell(Metric::DiskBusy),
            queue: cell(Metric::DiskQueue),
            await_ms: cell(Metric::DiskAwait),
            temperature: cells
                .cell_or_nothing(Metric::DiskTemperature, drive_temperature(cells, drive)),
        }
    };
    whole_drives(cells).into_iter().map(view).collect()
}

/// The interfaces with a link, the lately busier first.
fn links(cells: &Cells<'_>) -> Vec<InterfaceView> {
    let interfaces = ranked_interfaces(cells).into_iter();
    let linked = interfaces.filter(|interface| interface.number(attributes::LINK_SPEED).is_some());
    let views = linked.map(|interface| interface_view(cells, interface));
    views.take(MAX_ROWS).collect()
}

fn attributes(cells: &Cells<'_>) -> Vec<(String, String)> {
    let host = cells.snapshot.entity(&HOST.into());
    let told = |key: &&str| Some(((*key).to_owned(), label_text(host?.attribute(key)?)));
    HOST_KEYS.iter().filter_map(told).collect()
}

#[cfg(test)]
mod tests {
    use crate::presentation::testkit::a_second_of;
    use dgxtop_core::entity::{
        CPU, SCOPE_DEVICE, SCOPE_GPU, SCOPE_INTERFACE, SCOPE_SOC, SCOPE_SYSTEM, SOC, block_device,
        network_interface,
    };
    use dgxtop_core::identity::EntityId;
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::{Snapshot, Value};
    use dgxtop_core::testing::{add, counted, measured, missing, put, snapshot};
    use dgxtop_core::view::MetricCell;

    use super::*;

    const GIB: u64 = 1 << 30;
    const GPU: &str = "gpu:GPU-aaaa1111";

    fn view(snapshot: &Snapshot) -> SystemView {
        let trends = a_second_of(snapshot);
        let cells = Cells {
            snapshot,
            trends: &trends,
            now_ns: 2,
        };
        system_view(&cells, 60)
    }

    /// A part of the machine with one reading.
    fn part(snapshot: &mut Snapshot, part: Entity, metric: Metric, scope: &str, value: Value) {
        put(snapshot, metric, part.id.clone(), scope, value);
        add(snapshot, part);
    }

    fn gpu(model: &str) -> Entity {
        Entity::new(GPU, EntityKind::Gpu, model).with(attributes::NVML_INDEX, "0")
    }

    fn holders(snapshot: &mut Snapshot, gibibytes: [u64; 6]) {
        for ((_, metric), size) in HOLDERS.into_iter().zip(gibibytes) {
            let size = counted(size * GIB, 1);
            put(snapshot, metric, MEMORY, SCOPE_SYSTEM, size);
        }
    }

    /// The bar and the chart add the parts up: with one unknown they would
    /// tell too little.
    #[test]
    fn the_ram_is_told_whole_or_not_at_all() {
        let mut snapshot = snapshot();
        assert_eq!(view(&snapshot).memory_parts, []);
        holders(&mut snapshot, [1, 88, 4, 1, 24, 4]);
        let told = view(&snapshot);
        let parts = told.memory_parts.iter();
        let parts: Vec<(MemoryHolder, u64)> =
            parts.map(|part| (part.holder, part.bytes / GIB)).collect();
        let expected = [
            (MemoryHolder::Kernel, 1),
            (MemoryHolder::Devices, 88),
            (MemoryHolder::Programs, 4),
            (MemoryHolder::Shared, 1),
            (MemoryHolder::Cache, 24),
            (MemoryHolder::Free, 4),
        ];
        assert_eq!(parts, expected);
        let trends = told.memory_parts.iter().map(|part| part.trend.steps.len());
        assert!(trends.eq([4; 6]), "each has its chart");

        let gone = missing(Missing::Failed, 1);
        let shared = Metric::MemoryShared;
        put(&mut snapshot, shared, MEMORY, SCOPE_SYSTEM, gone);
        assert_eq!(view(&snapshot).memory_parts, []);
    }

    /// On a DGX Spark no sensor is the CPU's own: its clusters have one each
    /// and the package only repeats the hottest (D-137).
    #[test]
    fn every_part_with_a_sensor_is_named_once() {
        let mut snapshot = snapshot();
        let package = Metric::CpuTemperaturePackage;
        let cluster = Metric::CpuTemperatureCluster;
        let hottest = Value {
            kind: SampleKind::Derived,
            ..measured(48.0, 1)
        };
        put(
            &mut snapshot,
            package,
            "cpu.package.0",
            "package:0",
            hottest,
        );
        for (name, celsius) in [("cluster:0e", 42.0), ("cluster:0p", 48.0)] {
            let celsius = measured(celsius, 1);
            put(&mut snapshot, cluster, "cpu.package.0", name, celsius);
        }
        let soc = measured(43.0, 1);
        put(&mut snapshot, Metric::SocTemperature, SOC, SCOPE_SOC, soc);
        let warm = measured(41.0, 1);
        part(
            &mut snapshot,
            gpu("NVIDIA GB10"),
            Metric::GpuTemperature,
            SCOPE_GPU,
            warm,
        );
        let unread = missing(Missing::Unsupported, 1);
        for (name, answer) in [
            ("Wi-Fi", measured(40.0, 1)),
            ("chipset", measured(45.0, 1)),
            ("RAM module 1", unread),
        ] {
            let sensor = Entity::new(name, EntityKind::Sensor, name);
            let warm = Metric::BoardTemperature;
            part(&mut snapshot, sensor, warm, SCOPE_DEVICE, answer);
        }

        let told = view(&snapshot).temperatures;
        let labels: Vec<&str> = told.iter().map(|part| part.label.as_str()).collect();
        let expected = [
            "CPU 0e",
            "CPU 0p",
            "SoC",
            "GPU 0 · GB10",
            "Wi-Fi",
            "chipset",
        ];
        assert_eq!(labels, expected, "and nothing without a value");
        assert_eq!(told[1].cell.value_f64(), Some(48.0));
        assert_eq!(told[3].trend.steps, [Some(41.0); 4]);

        // A package with a sensor of its own is the CPU.
        put(
            &mut snapshot,
            package,
            "cpu.package.0",
            "package:0",
            measured(48.0, 1),
        );
        assert_eq!(view(&snapshot).temperatures[0].label, "CPU");
    }

    /// `GPU 0 · RTX 5080` for the fans of its card: `fan 0` of two cards
    /// would be one name for two.
    #[test]
    fn the_fans_are_the_machines_and_one_for_each_card() {
        let mut snapshot = snapshot();
        for (name, turns) in [("fan 2", 1_065.0), ("fan 1", 1_181.0)] {
            let fan = Entity::new(name, EntityKind::Fan, name);
            let turns = measured(turns, 1);
            part(&mut snapshot, fan, Metric::FanSpeed, SCOPE_DEVICE, turns);
        }
        let card = gpu("NVIDIA GeForce RTX 5080");
        let slow = measured(40.0, 1);
        part(&mut snapshot, card, Metric::GpuFanSpeed, "fan:0", slow);
        let fast = measured(45.0, 1);
        put(&mut snapshot, Metric::GpuFanSpeed, GPU, "fan:1", fast);
        let told = view(&snapshot).fans;
        let told = told.iter().map(|fan| {
            let turns = [&fan.rpm, &fan.speed].map(MetricCell::value_f64);
            (fan.label.as_str(), turns)
        });
        let expected = [
            ("fan 1", [Some(1_181.0), None]),
            ("fan 2", [Some(1_065.0), None]),
            ("GPU 0 · RTX 5080", [None, Some(45.0)]),
        ];
        assert_eq!(told.collect::<Vec<_>>(), expected);
    }

    /// Not the partitions of a drive, and no interface that is no cable.
    #[test]
    fn drives_and_links_are_the_things_themselves() {
        let mut snapshot = snapshot();
        let device = |minor, name: &str, layer| {
            Entity::new(block_device(259, minor), EntityKind::BlockDevice, name)
                .with(attributes::BLOCK_LAYER, layer)
        };
        let drive = device(0, "nvme0n1", block_layer::DISK)
            .with(attributes::MODEL, "SAMSUNG MZALC4T0HBL1")
            .with(attributes::PCIE_LINK, "Gen5 x4");
        add(&mut snapshot, device(1, "nvme0n1p1", "partition"));
        add(&mut snapshot, drive);
        for minor in 0..2 {
            let id = block_device(259, minor);
            let busy = measured(2.7, 1);
            put(&mut snapshot, Metric::DiskBusy, id, SCOPE_DEVICE, busy);
        }
        let mut link = |index, name: &str, speed: Option<&str>| {
            let id: EntityId = network_interface("net:1", index);
            let link = Entity::new(id.clone(), EntityKind::NetworkInterface, name);
            let link = match speed {
                Some(speed) => link.with(attributes::LINK_SPEED, speed),
                None => link,
            };
            add(&mut snapshot, link);
            let rate = measured(660.0, 1);
            put(&mut snapshot, Metric::NetRxBps, id, SCOPE_INTERFACE, rate);
        };
        link(2, "enP7s7", Some("1000"));
        link(3, "wlP9s9", None);
        let host = Entity::new(HOST, EntityKind::Host, "spark");
        let host = host.with(attributes::PRODUCT, "NVIDIA DGX Spark");
        add(&mut snapshot, host);
        let held_back = Metric::CpuHeldBack;
        put(&mut snapshot, held_back, CPU, SCOPE_SYSTEM, counted(0, 1));

        let told = view(&snapshot);
        let [drive] = &told.drives[..] else {
            panic!("one drive: {:?}", told.drives)
        };
        assert_eq!(drive.model.as_deref(), Some("SAMSUNG MZALC4T0HBL1"));
        assert_eq!(drive.link.as_deref(), Some("Gen5 x4"));
        assert_eq!(drive.busy.value_f64(), Some(2.7));
        let [link] = &told.links[..] else {
            panic!("one link: {:?}", told.links)
        };
        assert_eq!(
            (link.name.as_str(), link.link_speed),
            ("enP7s7", Some(1_000))
        );
        assert_eq!(told.kernel.cpus_held_back.value_f64(), Some(0.0));
        let product = (
            attributes::PRODUCT.to_owned(),
            "NVIDIA DGX Spark".to_owned(),
        );
        assert_eq!(told.attributes, [product]);
    }
}
