//! Which series the history is drawn of: on the history view what the
//! Overview shows, over a longer time (D-46, D-50), on the System view what
//! only a look inside the machine tells (D-187), on the GPU view the power of
//! the GPUs whose bar needs the highest draw recorded (D-118).

use std::collections::BTreeSet;

use dgxtop_core::entity::{CPU, Entity, HOST, MEMORY, PACKAGE_PREFIX, SOC};
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::Metric;
use dgxtop_core::snapshot::Entry;
use dgxtop_core::view::{HistoryChartKind, TEMPERATURE_SCALE_C};

use super::cells::Cells;
use super::disk::charted_disk;
use super::fans::turning;
use super::gpus::{gpus, has_unified_memory, model_of};
use super::labels::label_text;
use super::network::ranked_interfaces;
use super::system::{HOLDERS, name_of, named_rails, warm_parts, whole_drives};
use crate::history::ChartSpec;

/// GPUs charted at most.
const MAX_GPUS: usize = 8;
/// CPU packages charted, the first by number: a host has one or two.
const MAX_PACKAGES: usize = 2;
const PERCENT: Option<f64> = Some(100.0);
const CELSIUS: Option<f64> = Some(TEMPERATURE_SCALE_C);

/// The charts of the history view, each of a series that is told now. The
/// disk and the interface are the busiest ones when the view opens and stay
/// while they are told: `shown` are the charts it has.
pub(crate) fn history_charts(cells: &Cells<'_>, shown: &[ChartSpec]) -> Vec<ChartSpec> {
    let mut charts = Charts::of(cells);
    charts.add_host();
    for gpu in gpus(cells.snapshot).into_iter().take(MAX_GPUS) {
        charts.add_gpu(gpu);
    }
    let kept = |kind| {
        let spec = shown.iter().find(|spec| spec.kind == kind)?;
        let entity = &spec.series.entity;
        cells.entry(spec.series.metric, entity.as_str())?;
        cells.snapshot.entity(entity)
    };
    if let Some(disk) = kept(HistoryChartKind::DiskRead).or_else(|| charted_disk(cells)) {
        charts.add_disk(disk);
    }
    let busiest = || ranked_interfaces(cells).into_iter().next();
    if let Some(interface) = kept(HistoryChartKind::NetworkReceive).or_else(busiest) {
        charts.add_interface(interface);
    }
    charts.specs
}

/// The charts of the System view (D-187), each with the name its row has
/// there: who holds the RAM, then every temperature, fan and drive, and what
/// the machine draws of which rail.
pub(crate) fn system_charts(cells: &Cells<'_>) -> Vec<ChartSpec> {
    use HistoryChartKind as Kind;
    let mut charts = Charts::of(cells);
    let ram = ram_total(cells);
    for (holder, metric) in HOLDERS {
        charts.add(Kind::MemoryHeld(holder), "", metric, MEMORY, ram);
    }
    for (label, entry) in warm_parts(cells) {
        charts.add_entry(Kind::PartTemperature, &label, entry, CELSIUS);
    }
    for (label, entry) in turning(cells) {
        charts.add_entry(Kind::FanSpeed, &label, entry, None);
    }
    for drive in whole_drives(cells) {
        let (id, name) = (drive.id.as_str(), label_text(&drive.name));
        charts.add(Kind::DriveBusy, &name, Metric::DiskBusy, id, PERCENT);
    }
    for (label, entry) in named_rails(cells) {
        charts.add_entry(Kind::BoardVoltage, &label, entry, None);
    }
    charts.add(Kind::TotalPower, "", Metric::HostPowerTotal, HOST, None);
    charts.add_packages(Kind::CpuPower, Metric::CpuPowerPackage, None);
    for gpu in gpus(cells.snapshot).into_iter().take(MAX_GPUS) {
        let (id, name) = (gpu.id.as_str(), name_of(gpu));
        let limit = cells.cell(Metric::GpuPowerLimit, id).value_f64();
        charts.add(Kind::GpuPower, &name, Metric::GpuPowerDraw, id, limit);
    }
    charts.specs
}

/// The power of each GPU that tells no limit of it.
pub(crate) fn unlimited_power(cells: &Cells<'_>) -> Vec<ChartSpec> {
    let mut charts = Charts::of(cells);
    for gpu in gpus(cells.snapshot) {
        let id = gpu.id.as_str();
        if cells.cell(Metric::GpuPowerLimit, id).value_f64().is_none() {
            let kind = HistoryChartKind::GpuPower;
            charts.add(kind, &subject_of(gpu), Metric::GpuPowerDraw, id, None);
        }
    }
    charts.specs
}

/// The power and the temperature of the GPUs that `labels` name (D-175): a
/// run's, in the order it used them.
pub(crate) fn power_and_heat(cells: &Cells<'_>, labels: &[String]) -> Vec<ChartSpec> {
    use HistoryChartKind as Kind;
    let mut charts = Charts::of(cells);
    let known = gpus(cells.snapshot);
    for label in labels {
        if let Some(gpu) = known.iter().find(|gpu| gpu.gpu_label() == *label) {
            charts.add_gpu(gpu);
        }
    }
    charts
        .specs
        .retain(|spec| matches!(spec.kind, Kind::GpuPower | Kind::GpuTemperature));
    charts.specs
}

/// `GPU 0 · NVIDIA GB10`: what a GPU's charts are of.
fn subject_of(gpu: &Entity) -> String {
    format!("{} · {}", gpu.gpu_label(), model_of(gpu))
}

pub(crate) fn ram_total(cells: &Cells<'_>) -> Option<f64> {
    cells.cell(Metric::MemoryTotal, MEMORY).value_f64()
}

/// The memory a GPU has, or on unified memory allocates from.
pub(crate) fn gpu_memory_total(cells: &Cells<'_>, gpu: &Entity) -> Option<f64> {
    if has_unified_memory(gpu) {
        ram_total(cells)
    } else {
        cells
            .cell(Metric::GpuMemoryFbTotal, gpu.id.as_str())
            .value_f64()
    }
}

struct Charts<'c, 'a> {
    cells: &'c Cells<'a>,
    specs: Vec<ChartSpec>,
}

impl<'c, 'a> Charts<'c, 'a> {
    const fn of(cells: &'c Cells<'a>) -> Self {
        Self {
            cells,
            specs: Vec::new(),
        }
    }

    /// Adds the chart of `metric` of `entity` where something is known of
    /// it, against `scale_max` or else its own peak.
    fn add(
        &mut self,
        kind: HistoryChartKind,
        subject: &str,
        metric: Metric,
        entity: &str,
        scale_max: Option<f64>,
    ) {
        if let Some(entry) = self.cells.entry(metric, entity) {
            self.add_entry(kind, subject, entry, scale_max);
        }
    }

    fn add_entry(
        &mut self,
        kind: HistoryChartKind,
        subject: &str,
        entry: &Entry,
        scale_max: Option<f64>,
    ) {
        let series = entry.series.clone();
        self.specs.push(ChartSpec {
            kind,
            subject: subject.to_owned(),
            scale_max,
            parts_of: self.gpus_under(kind, &series.entity),
            series,
        });
    }

    /// The labels of the GPUs whose processes a chart of `entity` stacks.
    fn gpus_under(&self, kind: HistoryChartKind, entity: &EntityId) -> BTreeSet<String> {
        let all = gpus(self.cells.snapshot).into_iter();
        let under = all.filter(|gpu| match kind {
            HistoryChartKind::GpuMemory => gpu.id == *entity,
            HistoryChartKind::MemoryUsed => has_unified_memory(gpu),
            _ => false,
        });
        under.map(Entity::gpu_label).collect()
    }

    /// The CPU, the RAM and its stall pressure (D-135), the power of all
    /// parts together and of the CPU (D-106), and the temperatures of the
    /// CPU and the `SoC` (D-137).
    fn add_host(&mut self) {
        use HistoryChartKind as Kind;
        let ram = ram_total(self.cells);
        self.add(
            Kind::CpuUtilization,
            "",
            Metric::CpuUtilizationTotal,
            CPU,
            PERCENT,
        );
        self.add(Kind::MemoryUsed, "", Metric::MemoryUsed, MEMORY, ram);
        for (kind, metric) in [
            (Kind::MemoryPressureSome, Metric::MemoryPressureSomeAvg10),
            (Kind::MemoryPressureFull, Metric::MemoryPressureFullAvg10),
        ] {
            self.add(kind, "", metric, MEMORY, None);
        }
        self.add(Kind::TotalPower, "", Metric::HostPowerTotal, HOST, None);
        self.add_packages(Kind::CpuPower, Metric::CpuPowerPackage, None);
        self.add_packages(Kind::CpuTemperature, Metric::CpuTemperaturePackage, CELSIUS);
        self.add(
            Kind::SocTemperature,
            "",
            Metric::SocTemperature,
            SOC,
            CELSIUS,
        );
    }

    /// One chart for each of the first CPU packages: `CPU 0`.
    fn add_packages(&mut self, kind: HistoryChartKind, metric: Metric, scale_max: Option<f64>) {
        let told = self.cells.snapshot.values.of(metric).iter();
        let mut packages: Vec<(u32, &str)> = told
            .filter_map(|entry| {
                let id = entry.series.entity.as_str();
                Some((id.strip_prefix(PACKAGE_PREFIX)?.parse().ok()?, id))
            })
            .collect();
        packages.sort_unstable();
        for (number, id) in packages.into_iter().take(MAX_PACKAGES) {
            self.add(kind, &format!("CPU {number}"), metric, id, scale_max);
        }
    }

    /// A GPU's utilization, the time its memory was used, the memory it
    /// holds, its temperature, its first fan (the fans of a card follow one
    /// curve) and its power against its limit (D-50, D-148).
    fn add_gpu(&mut self, gpu: &Entity) {
        use HistoryChartKind as Kind;
        let id = gpu.id.as_str();
        let subject = subject_of(gpu);
        let memory = if has_unified_memory(gpu) {
            Metric::GpuMemoryProcessAllocated
        } else {
            Metric::GpuMemoryFbUsed
        };
        let memory_total = gpu_memory_total(self.cells, gpu);
        let power_limit = self.cells.cell(Metric::GpuPowerLimit, id).value_f64();
        for (kind, metric, scale_max) in [
            (Kind::GpuUtilization, Metric::GpuUtilizationCompute, PERCENT),
            (
                Kind::GpuMemoryActivity,
                Metric::GpuUtilizationMemoryBusy,
                PERCENT,
            ),
            (Kind::GpuMemory, memory, memory_total),
            (Kind::GpuTemperature, Metric::GpuTemperature, CELSIUS),
            (Kind::GpuFanSpeed, Metric::GpuFanSpeed, PERCENT),
            (Kind::GpuPower, Metric::GpuPowerDraw, power_limit),
        ] {
            self.add(kind, &subject, metric, id, scale_max);
        }
    }

    /// What a disk reads and writes, and its temperature (D-148).
    fn add_disk(&mut self, disk: &Entity) {
        use HistoryChartKind as Kind;
        let (id, name) = (disk.id.as_str(), label_text(&disk.name));
        self.add(Kind::DiskRead, &name, Metric::DiskReadBps, id, None);
        self.add(Kind::DiskWrite, &name, Metric::DiskWriteBps, id, None);
        self.add(
            Kind::DiskTemperature,
            &name,
            Metric::DiskTemperature,
            id,
            CELSIUS,
        );
    }

    fn add_interface(&mut self, interface: &Entity) {
        use HistoryChartKind as Kind;
        let (id, name) = (interface.id.as_str(), label_text(&interface.name));
        self.add(Kind::NetworkReceive, &name, Metric::NetRxBps, id, None);
        self.add(Kind::NetworkTransmit, &name, Metric::NetTxBps, id, None);
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{
        EntityKind, SCOPE_DEVICE, SCOPE_GPU, SCOPE_HOST, SCOPE_INTERFACE, SCOPE_SOC, SCOPE_SYSTEM,
        attributes, block_layer,
    };
    use dgxtop_core::recorded::is_charted;
    use dgxtop_core::snapshot::Snapshot;
    use dgxtop_core::testing::{self, add, measured, put, snapshot};
    use dgxtop_core::view::MemoryHolder;
    use dgxtop_state::Trends;

    use super::*;
    use HistoryChartKind as Kind;

    const RTX: &str = "gpu:GPU-rtx";
    const GB10: &str = "gpu:GPU-gb10";
    const NVME: &str = "blockdev:259:0";
    const SATA: &str = "blockdev:8:0";

    fn charts_beside(snapshot: &Snapshot, shown: &[ChartSpec]) -> Vec<ChartSpec> {
        history_charts(&cells(snapshot, &Trends::default()), shown)
    }

    fn charts(snapshot: &Snapshot) -> Vec<ChartSpec> {
        charts_beside(snapshot, &[])
    }

    const fn cells<'a>(snapshot: &'a Snapshot, trends: &'a Trends) -> Cells<'a> {
        Cells {
            snapshot,
            trends,
            now_ns: 2,
        }
    }

    fn tell(snapshot: &mut Snapshot, metric: Metric, entity: &str, scope: &str, value: f64) {
        put(snapshot, metric, entity, scope, measured(value, 1));
    }

    fn rates(snapshot: &mut Snapshot, id: &str, kind: EntityKind, name: &str, rate: f64) {
        add(snapshot, Entity::new(id, kind, name));
        let (metrics, scope) = if kind == EntityKind::BlockDevice {
            ([Metric::DiskReadBps, Metric::DiskWriteBps], SCOPE_DEVICE)
        } else {
            ([Metric::NetRxBps, Metric::NetTxBps], SCOPE_INTERFACE)
        };
        for metric in metrics {
            tell(snapshot, metric, id, scope, rate);
        }
    }

    fn gpu(snapshot: &mut Snapshot, id: &str, index: &str, name: &str, memory_model: &str) {
        let gpu = Entity::new(id, EntityKind::Gpu, name)
            .with(attributes::NVML_INDEX, index)
            .with(attributes::MEMORY_MODEL, memory_model);
        add(snapshot, gpu);
        tell(snapshot, Metric::GpuUtilizationCompute, id, SCOPE_GPU, 50.0);
        tell(snapshot, Metric::GpuPowerDraw, id, SCOPE_GPU, 70.0);
    }

    /// A host that tells everything there is to chart, with two packages.
    fn everything() -> Snapshot {
        let mut snapshot = snapshot();
        for (metric, entity, scope, value) in [
            (Metric::CpuUtilizationTotal, CPU, SCOPE_HOST, 12.0),
            (Metric::MemoryUsed, MEMORY, SCOPE_SYSTEM, 4e9),
            (Metric::MemoryTotal, MEMORY, SCOPE_SYSTEM, 64e9),
            (Metric::MemoryPressureSomeAvg10, MEMORY, SCOPE_SYSTEM, 2.4),
            (Metric::MemoryPressureFullAvg10, MEMORY, SCOPE_SYSTEM, 0.8),
            (Metric::MemoryPressureSomeAvg60, MEMORY, SCOPE_SYSTEM, 0.9),
            (Metric::HostPowerTotal, HOST, SCOPE_HOST, 152.0),
            (Metric::CpuPowerPackage, "cpu.package.2", "package:2", 20.0),
            (Metric::CpuPowerPackage, "cpu.package.0", "package:0", 20.0),
            (Metric::CpuPowerPackage, "cpu.package.1", "package:1", 20.0),
            (
                Metric::CpuTemperaturePackage,
                "cpu.package.0",
                "package:0",
                88.0,
            ),
            (
                Metric::CpuTemperatureCluster,
                "cpu.package.0",
                "cluster:0p",
                88.0,
            ),
            (Metric::SocTemperature, SOC, SCOPE_SOC, 93.0),
        ] {
            tell(&mut snapshot, metric, entity, scope, value);
        }
        gpu(&mut snapshot, RTX, "1", "NVIDIA RTX", "dedicated");
        for (metric, scope, value) in [
            (Metric::GpuUtilizationMemoryBusy, SCOPE_GPU, 12.0),
            (Metric::GpuMemoryFbUsed, SCOPE_GPU, 1e9),
            (Metric::GpuMemoryFbTotal, SCOPE_GPU, 24e9),
            (Metric::GpuTemperature, SCOPE_GPU, 41.0),
            (Metric::GpuPowerLimit, SCOPE_GPU, 72.0),
            (Metric::GpuFanSpeed, "fan:1", 47.0),
            (Metric::GpuFanSpeed, "fan:0", 45.0),
        ] {
            tell(&mut snapshot, metric, RTX, scope, value);
        }
        gpu(&mut snapshot, GB10, "0", "NVIDIA GB10", "unified");
        let held = Metric::GpuMemoryProcessAllocated;
        tell(&mut snapshot, held, GB10, SCOPE_GPU, 2e9);
        rates(&mut snapshot, NVME, EntityKind::BlockDevice, "nvme0n1", 9e6);
        rates(&mut snapshot, SATA, EntityKind::BlockDevice, "sda", 1.0);
        tell(
            &mut snapshot,
            Metric::DiskTemperature,
            NVME,
            SCOPE_DEVICE,
            41.0,
        );
        rates(
            &mut snapshot,
            "netif:n:2",
            EntityKind::NetworkInterface,
            "eth0",
            5e6,
        );
        snapshot
    }

    /// Every chart the owner sees, in its order, with what it is of and the
    /// top of its scale; and each is of a series the history keeps in every
    /// bar size (D-82).
    #[test]
    fn the_history_view_charts_what_the_overview_shows() {
        let charts = charts(&everything());
        let shown: Vec<(Kind, &str, Option<f64>)> = charts
            .iter()
            .map(|chart| (chart.kind, chart.subject.as_str(), chart.scale_max))
            .collect();
        let (gb10, rtx) = ("GPU 0 · NVIDIA GB10", "GPU 1 · NVIDIA RTX");
        assert_eq!(
            shown,
            [
                (Kind::CpuUtilization, "", PERCENT),
                (Kind::MemoryUsed, "", Some(64e9)),
                (Kind::MemoryPressureSome, "", None),
                (Kind::MemoryPressureFull, "", None),
                (Kind::TotalPower, "", None),
                (Kind::CpuPower, "CPU 0", None),
                (Kind::CpuPower, "CPU 1", None),
                (Kind::CpuTemperature, "CPU 0", CELSIUS),
                (Kind::SocTemperature, "", CELSIUS),
                (Kind::GpuUtilization, gb10, PERCENT),
                (Kind::GpuMemory, gb10, Some(64e9)),
                (Kind::GpuPower, gb10, None),
                (Kind::GpuUtilization, rtx, PERCENT),
                (Kind::GpuMemoryActivity, rtx, PERCENT),
                (Kind::GpuMemory, rtx, Some(24e9)),
                (Kind::GpuTemperature, rtx, CELSIUS),
                (Kind::GpuFanSpeed, rtx, PERCENT),
                (Kind::GpuPower, rtx, Some(72.0)),
                (Kind::DiskRead, "nvme0n1", None),
                (Kind::DiskWrite, "nvme0n1", None),
                (Kind::DiskTemperature, "nvme0n1", CELSIUS),
                (Kind::NetworkReceive, "eth0", None),
                (Kind::NetworkTransmit, "eth0", None),
            ]
        );
        for chart in &charts {
            assert!(is_charted(&chart.series), "{:?}", chart.series);
        }
        let fan = charts.iter().find(|chart| chart.kind == Kind::GpuFanSpeed);
        assert_eq!(fan.unwrap().series.scope.as_str(), "fan:0");
    }

    #[test]
    fn a_host_that_tells_nothing_has_no_charts() {
        assert_eq!(charts(&snapshot()), []);
    }

    /// The chart of a GPU's memory is parted by its processes, that of the
    /// RAM by those of the GPUs that take from it (D-64, D-99).
    #[test]
    fn memory_charts_name_the_gpus_whose_processes_part_them() {
        let charts = charts(&everything());
        for chart in &charts {
            let gpus: Vec<&str> = chart.parts_of.iter().map(String::as_str).collect();
            match chart.kind {
                Kind::MemoryUsed => assert_eq!(gpus, ["GPU 0"]),
                Kind::GpuMemory => assert!(chart.subject.starts_with(gpus[0])),
                kind => assert_eq!(gpus, [""; 0], "{kind:?}"),
            }
        }
    }

    /// A device that gets busier takes no chart over while the one that is
    /// drawn is still there.
    #[test]
    fn the_charts_keep_their_disk_while_it_is_told() {
        let mut snapshot = everything();
        let shown = charts(&snapshot);
        rates(&mut snapshot, SATA, EntityKind::BlockDevice, "sda", 9e9);
        let disk = |charts: &[ChartSpec]| {
            let read = charts.iter().find(|chart| chart.kind == Kind::DiskRead);
            read.unwrap().subject.clone()
        };
        assert_eq!(disk(&charts_beside(&snapshot, &shown)), "nvme0n1");
        assert_eq!(disk(&charts(&snapshot)), "sda");
        snapshot.entities.remove(&NVME.into());
        snapshot
            .values
            .retain(|entry| entry.series.entity.as_str() != NVME);
        assert_eq!(disk(&charts_beside(&snapshot, &shown)), "sda");
    }

    /// The System view names every part as its row does, and all it draws is
    /// kept, so its charts go back in time as the history's do.
    #[test]
    fn the_system_view_charts_the_inside_of_the_machine() {
        let mut snapshot = everything();
        for (_, metric) in HOLDERS {
            tell(&mut snapshot, metric, MEMORY, SCOPE_SYSTEM, 8e9);
        }
        for (id, kind, name, metric, value) in [
            (
                "sensor:in0",
                EntityKind::Sensor,
                "+12 V",
                Metric::BoardVoltage,
                12.1,
            ),
            (
                "sensor:in7",
                EntityKind::Sensor,
                "voltage pin 7",
                Metric::BoardVoltage,
                0.9,
            ),
            (
                "sensor:temp1",
                EntityKind::Sensor,
                "chipset",
                Metric::BoardTemperature,
                48.0,
            ),
            ("fan:1", EntityKind::Fan, "fan 1", Metric::FanSpeed, 1_160.0),
        ] {
            add(&mut snapshot, Entity::new(id, kind, name));
            tell(&mut snapshot, metric, id, SCOPE_DEVICE, value);
        }
        let disk = Entity::new(NVME, EntityKind::BlockDevice, "nvme0n1");
        let whole = disk.with(attributes::BLOCK_LAYER, block_layer::DISK);
        add(&mut snapshot, whole);
        tell(&mut snapshot, Metric::DiskBusy, NVME, SCOPE_DEVICE, 3.0);

        let charts = system_charts(&cells(&snapshot, &Trends::default()));
        let shown = charts.iter();
        let shown = shown.map(|chart| (chart.kind, chart.subject.as_str(), chart.scale_max));
        let shown: Vec<(Kind, &str, Option<f64>)> = shown.collect();
        let ram = Some(64e9);
        assert_eq!(
            shown,
            [
                (Kind::MemoryHeld(MemoryHolder::Kernel), "", ram),
                (Kind::MemoryHeld(MemoryHolder::Devices), "", ram),
                (Kind::MemoryHeld(MemoryHolder::Programs), "", ram),
                (Kind::MemoryHeld(MemoryHolder::Shared), "", ram),
                (Kind::MemoryHeld(MemoryHolder::Cache), "", ram),
                (Kind::MemoryHeld(MemoryHolder::Free), "", ram),
                (Kind::PartTemperature, "CPU", CELSIUS),
                (Kind::PartTemperature, "CPU 0p", CELSIUS),
                (Kind::PartTemperature, "SoC", CELSIUS),
                (Kind::PartTemperature, "nvme0n1", CELSIUS),
                (Kind::PartTemperature, "chipset", CELSIUS),
                (Kind::FanSpeed, "fan 1", None),
                (Kind::DriveBusy, "nvme0n1", PERCENT),
                (Kind::BoardVoltage, "+12 V", None),
                (Kind::TotalPower, "", None),
                (Kind::CpuPower, "CPU 0", None),
                (Kind::CpuPower, "CPU 1", None),
                (Kind::GpuPower, "GPU 0 · GB10", None),
                (Kind::GpuPower, "GPU 1 · RTX", Some(72.0)),
            ]
        );
        for chart in &charts {
            assert!(is_charted(&chart.series), "{:?}", chart.series);
        }
        let nothing = system_charts(&cells(&testing::snapshot(), &Trends::default()));
        assert_eq!(nothing, []);
    }

    #[test]
    fn the_gpu_view_needs_the_power_of_gpus_without_a_limit() {
        let snapshot = everything();
        let power = unlimited_power(&cells(&snapshot, &Trends::default()));
        let shown: Vec<(Kind, &str)> = power
            .iter()
            .map(|chart| (chart.kind, chart.series.entity.as_str()))
            .collect();
        assert_eq!(shown, [(Kind::GpuPower, GB10)]);
    }
}
