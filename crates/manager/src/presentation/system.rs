//! The System view (D-167): the machine itself. How busy it is and what it
//! draws (D-192), who holds its RAM and who waits for it, how warm its parts
//! are, what its fans, its drives, its network and its kernel do, and what
//! it is. How a GPU does stands in its own views (D-187).
//!
//! A part the machine does not tell of is not in the view.

use dgxtop_core::entity::{
    CPU, Entity, EntityKind, HOST, MEMORY, PACKAGE_PREFIX, attributes, block_layer, gpu_with_model,
};
use dgxtop_core::metric::Metric;
use dgxtop_core::pressure::PressureResource;
use dgxtop_core::reading::SampleKind;
use dgxtop_core::snapshot::Entry;
use dgxtop_core::view::{
    DriveView, FanView, HistoryChartKind, InterfaceView, KernelView, MemoryCounters, MemoryHolder,
    MemoryPart, MetricCell, PartTemperature, PowerPart, SystemView,
};

use super::cells::Cells;
use super::cpu::rows_of;
use super::disk::drive_temperature;
use super::fans::machine_fans;
use super::gpus::{gpus, unified_gpus};
use super::history_charts::MAX_GPUS;
use super::labels::label_text;
use super::network::{connections, interface_view, ranked_interfaces};
use super::pressure::pressure_view;

/// What an adapter calls a pin of the board that nobody names.
const UNNAMED_PIN: &str = "voltage pin";
/// Rows kept of each list.
const MAX_ROWS: usize = 32;
/// CPU packages whose power is told, the first by number: a host has one or
/// two.
const MAX_PACKAGES: usize = 2;
/// Who holds the RAM, in the order they are drawn in: together all of it.
pub(super) const HOLDERS: [(MemoryHolder, Metric); 6] = [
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
        cpu: all(Metric::CpuUtilizationTotal),
        power: power(cells),
        memory_total: memory(Metric::MemoryTotal),
        memory_used: memory(Metric::MemoryUsed),
        memory_parts: memory_parts(cells, points),
        memory_pressure: pressure_view(cells, PressureResource::Memory, MEMORY),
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
        interfaces: interfaces(cells),
        connections: connections(cells),
        kernel: KernelView {
            context_switches: all(Metric::CpuContextSwitches),
            interrupts: all(Metric::CpuInterrupts),
            tasks_started: host(Metric::CpuTasksStarted),
            tasks_blocked: host(Metric::CpuTasksBlocked),
            throttle_time: rows_of(cells, Metric::CpuThrottleTime),
            cpus_held_back: all(Metric::CpuHeldBack),
        },
        attributes: attributes(cells),
    }
}

/// One thing that draws power and tells how much.
pub(super) struct PowerSource<'a> {
    pub kind: HistoryChartKind,
    /// Of its chart and of its row alike.
    pub name: String,
    pub entry: &'a Entry,
    /// The most it may draw, where it tells.
    pub limit: Option<f64>,
}

/// The whole machine, its first CPU packages and its GPUs.
pub(super) fn power_sources<'a>(cells: &Cells<'a>) -> Vec<PowerSource<'a>> {
    let machine = cells.entry(Metric::HostPowerTotal, HOST);
    let machine = machine.map(|entry| PowerSource {
        kind: HistoryChartKind::TotalPower,
        name: String::new(),
        entry,
        limit: None,
    });
    let packages = cells.snapshot.values.of(Metric::CpuPowerPackage).iter();
    let mut packages: Vec<(u32, &Entry)> = packages
        .filter_map(|entry| {
            let number = entry.series.entity.as_str().strip_prefix(PACKAGE_PREFIX)?;
            Some((number.parse().ok()?, entry))
        })
        .collect();
    packages.sort_by_key(|(number, _)| *number);
    let packages = packages.into_iter().take(MAX_PACKAGES);
    let packages = packages.map(|(number, entry)| PowerSource {
        kind: HistoryChartKind::CpuPower,
        name: format!("CPU {number}"),
        entry,
        limit: None,
    });
    let gpus = gpus(cells.snapshot).into_iter().take(MAX_GPUS);
    let gpus = gpus.filter_map(|gpu| {
        let id = gpu.id.as_str();
        Some(PowerSource {
            kind: HistoryChartKind::GpuPower,
            name: name_of(gpu),
            entry: cells.entry(Metric::GpuPowerDraw, id)?,
            limit: cells.cell(Metric::GpuPowerLimit, id).value_f64(),
        })
    });
    machine.into_iter().chain(packages).chain(gpus).collect()
}

fn power(cells: &Cells<'_>) -> Vec<PowerPart> {
    let sources = power_sources(cells).into_iter();
    let parts = sources.map(|source| PowerPart {
        kind: source.kind,
        name: source.name,
        cell: cells.cell_of(source.entry),
    });
    parts.collect()
}

fn voltages(cells: &Cells<'_>) -> Vec<(String, MetricCell)> {
    let rails = named_rails(cells).into_iter();
    rails
        .map(|(label, entry)| (label, cells.cell_of(entry)))
        .collect()
}

/// The rails that have a name: what a pin without one measures only its
/// maker knows.
pub(super) fn named_rails<'a>(cells: &Cells<'a>) -> Vec<(String, &'a Entry)> {
    let mut rails = cells.each(EntityKind::Sensor, Metric::BoardVoltage);
    rails.retain(|(label, _)| !label.starts_with(UNNAMED_PIN));
    rails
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

/// How warm each part is, now and lately.
fn part_temperatures(cells: &Cells<'_>, points: usize) -> Vec<PartTemperature> {
    let parts = warm_parts(cells).into_iter();
    let parts = parts.map(|(label, entry)| PartTemperature {
        label,
        cell: cells.cell_of(entry),
        trend: cells.trends.trend(&entry.series, points),
    });
    parts.collect()
}

/// Every part with a sensor that tells something: the CPU, the drives, the
/// rest of the board.
pub(super) fn warm_parts<'a>(cells: &Cells<'a>) -> Vec<(String, &'a Entry)> {
    let soc = cells.snapshot.values.of(Metric::SocTemperature).iter();
    let soc = soc.map(|entry| ("SoC".to_owned(), entry));
    let drives = whole_drives(cells).into_iter().filter_map(|drive| {
        let entry = drive_temperature(cells, drive)?;
        Some((label_text(&drive.name), entry))
    });
    let board = cells.each(EntityKind::Sensor, Metric::BoardTemperature);
    let parts = cpu_temperatures(cells).chain(soc);
    let parts = parts.chain(drives).chain(board);
    let told = parts.filter(|(_, entry)| cells.cell_of(entry).is_reported());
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

fn fans(cells: &Cells<'_>) -> Vec<FanView> {
    machine_fans(cells).into_iter().take(MAX_ROWS).collect()
}

/// `GPU 0 · RTX 5080`.
pub(super) fn name_of(gpu: &Entity) -> String {
    gpu_with_model(&gpu.gpu_label(), &label_text(&gpu.name))
}

/// The drives themselves, not what is built on them.
pub(super) fn whole_drives<'a>(cells: &Cells<'a>) -> Vec<&'a Entity> {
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

fn interfaces(cells: &Cells<'_>) -> Vec<InterfaceView> {
    let ranked = ranked_interfaces(cells).into_iter().take(MAX_ROWS);
    let views = ranked.map(|interface| interface_view(cells, interface));
    views.collect()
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
        CPU, SCOPE_DEVICE, SCOPE_GPU, SCOPE_HOST, SCOPE_SOC, SCOPE_SYSTEM, SOC, block_device,
    };
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::{Snapshot, Value};
    use dgxtop_core::testing::{add, counted, measured, missing, put, snapshot};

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

    /// The machine, its packages by number and its GPUs, each under the name
    /// its chart has, so its row finds it (D-192).
    #[test]
    fn what_draws_power_is_told_in_its_order() {
        let mut snapshot = snapshot();
        assert_eq!(view(&snapshot).power, []);
        let watts = |value| measured(value, 1);
        for (package, value) in [("10", 9.0), ("2", 8.0), ("1", 7.0)] {
            let id = format!("{PACKAGE_PREFIX}{package}");
            let metric = Metric::CpuPowerPackage;
            put(&mut snapshot, metric, &*id, "package", watts(value));
        }
        let (chip, draws) = (gpu("NVIDIA GB10"), watts(40.0));
        part(&mut snapshot, chip, Metric::GpuPowerDraw, SCOPE_GPU, draws);
        let total = Metric::HostPowerTotal;
        put(&mut snapshot, total, HOST, SCOPE_HOST, watts(56.0));
        let told = view(&snapshot).power;
        let told = told.iter();
        let told = told.map(|part| (part.kind, part.name.as_str(), part.cell.value_f64()));
        assert_eq!(
            told.collect::<Vec<_>>(),
            [
                (HistoryChartKind::TotalPower, "", Some(56.0)),
                (HistoryChartKind::CpuPower, "CPU 1", Some(7.0)),
                (HistoryChartKind::CpuPower, "CPU 2", Some(8.0)),
                (HistoryChartKind::GpuPower, "GPU 0 · GB10", Some(40.0)),
            ]
        );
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
        let (chip, warm) = (gpu("NVIDIA GB10"), measured(41.0, 1));
        part(&mut snapshot, chip, Metric::GpuTemperature, SCOPE_GPU, warm);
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
        let expected = ["CPU 0e", "CPU 0p", "SoC", "Wi-Fi", "chipset"];
        assert_eq!(labels, expected, "no GPU and nothing without a value");
        assert_eq!(told[1].cell.value_f64(), Some(48.0));
        assert_eq!(told[3].trend.steps, [Some(40.0); 4]);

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

    /// Those on a GPU's card stand in the GPU view.
    #[test]
    fn the_fans_are_the_machines_own() {
        let mut snapshot = snapshot();
        for (name, turns) in [("fan 2", 1_065.0), ("fan 1", 1_181.0)] {
            let fan = Entity::new(name, EntityKind::Fan, name);
            let turns = measured(turns, 1);
            part(&mut snapshot, fan, Metric::FanSpeed, SCOPE_DEVICE, turns);
        }
        let card = gpu("NVIDIA GeForce RTX 5080");
        let asked = measured(40.0, 1);
        part(&mut snapshot, card, Metric::GpuFanSpeed, "fan:0", asked);
        let told = view(&snapshot).fans;
        let told = told.iter();
        let told = told.map(|fan| (fan.label.as_str(), fan.rpm.value_f64()));
        let expected = [("fan 1", Some(1_181.0)), ("fan 2", Some(1_065.0))];
        assert_eq!(told.collect::<Vec<_>>(), expected);
    }

    /// Not the partitions of a drive.
    #[test]
    fn a_drive_is_the_thing_itself() {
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
        assert_eq!(told.kernel.cpus_held_back.value_f64(), Some(0.0));
        let product = (
            attributes::PRODUCT.to_owned(),
            "NVIDIA DGX Spark".to_owned(),
        );
        assert_eq!(told.attributes, [product]);
    }
}
