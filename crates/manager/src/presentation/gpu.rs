//! The GPU cards: of every GPU what the Overview shows, and for the GPU view
//! everything else its driver tells (D-48).
//!
//! What a GPU does not have stays "unsupported" and is never 0; the view
//! leaves it out (D-52).

use dgxtop_core::entity::{
    Entity, MEMORY, SCOPE_ERROR_CORRECTABLE, SCOPE_ERROR_FATAL, SCOPE_ERROR_NON_FATAL,
    SCOPE_LINK_GENERATION, SCOPE_LINK_WIDTH, SCOPE_MAX_OPERATING, SCOPE_SHUTDOWN, SCOPE_SLOWDOWN,
    SCOPE_TARGET, SCOPE_THROTTLE_BOARD_LIMIT, SCOPE_THROTTLE_HARDWARE_THERMAL,
    SCOPE_THROTTLE_POWER, SCOPE_THROTTLE_POWER_BRAKE, SCOPE_THROTTLE_RELIABILITY,
    SCOPE_THROTTLE_SYNC_BOOST, SCOPE_THROTTLE_THERMAL, attributes, gpu_uuid,
};
use dgxtop_core::gpu_bandwidth::{memory_peak_bytes_per_second, pcie_bytes_per_second};
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::pressure::PressureResource;
use dgxtop_core::view::{
    CellState, DiskHistory, GpuActivity, GpuCard, GpuDetails, GpuView, HistoryChartKind,
    HistoryView, LabeledCell, MetricCell, ReaderState, ReaderStatus, Trend, UnifiedMemoryView,
};

use super::cells::{Cells, nothing, worked_out};
use super::fans::{cooling_fans, fastest};
use super::gpus::{gpus, has_unified_memory, model_of};
use super::labels::{label_text, reader_text};
use super::pressure::pressure_view;

const TURNED_OFF: &str = "the GPUs are not read: turned off in the Settings";
const SEARCHING: &str = "looking for GPUs";
const NONE_FOUND: &str = "no NVIDIA GPU found";

/// Each clock, and the scope its maximum has.
const CLOCKS: [(Metric, &str); 4] = [
    (Metric::GpuClockGraphics, "graphics"),
    (Metric::GpuClockMemory, "memory"),
    (Metric::GpuClockSm, "sm"),
    (Metric::GpuClockVideo, "video"),
];
const CARD_KEYS: [&str; 7] = [
    attributes::UUID,
    attributes::PCI_BUS_ID,
    attributes::DRIVER_VERSION,
    attributes::SERIAL,
    attributes::COMPUTE_MODE,
    attributes::PERSISTENCE_MODE,
    attributes::MEMORY_MODEL,
];
/// Identity, firmware, topology (D-54), C2C links (D-56) and software.
const DETAIL_KEYS: [&str; 22] = [
    attributes::ARCHITECTURE,
    attributes::BRAND,
    attributes::COMPUTE_CAPABILITY,
    attributes::VBIOS_VERSION,
    attributes::INFOROM_IMAGE,
    attributes::GSP_FIRMWARE,
    attributes::BOARD_PART_NUMBER,
    attributes::MINOR_NUMBER,
    attributes::PCI_DEVICE_ID,
    attributes::PCI_SUBSYSTEM_ID,
    attributes::NVML_VERSION,
    attributes::CUDA_DRIVER_VERSION,
    attributes::KERNEL_MODULE,
    attributes::CUDA_TOOLKIT,
    attributes::CUDA_TOOLKIT_PATH,
    attributes::NVCC_VERSION,
    attributes::CUDA_TOOLKITS,
    attributes::NUMA_NODES,
    attributes::CPU_AFFINITY,
    attributes::GPU_PEERS,
    attributes::C2C_LINKS,
    attributes::C2C_LINK_BANDWIDTH,
];
/// Why clocks were held back, in the order the view lists it.
const THROTTLE_CAUSES: [(&str, &str); 7] = [
    (SCOPE_THROTTLE_POWER, "power"),
    (SCOPE_THROTTLE_THERMAL, "thermal"),
    (SCOPE_THROTTLE_SYNC_BOOST, "sync boost"),
    (SCOPE_THROTTLE_BOARD_LIMIT, "board limit"),
    (SCOPE_THROTTLE_RELIABILITY, "reliability"),
    (SCOPE_THROTTLE_HARDWARE_THERMAL, "too hot"),
    (SCOPE_THROTTLE_POWER_BRAKE, "power brake"),
];

/// The errors on its link, the mildest first.
const PCIE_ERRORS: [(&str, &str); 3] = [
    (SCOPE_ERROR_CORRECTABLE, "corrected"),
    (SCOPE_ERROR_NON_FATAL, "not corrected"),
    (SCOPE_ERROR_FATAL, "fatal"),
];

/// How much of each GPU a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Depth {
    /// The Overview's card, its utilization charted over so many points.
    Card { points: usize },
    /// The GPU view, with so many points of the power, whose peak its bar
    /// may need (D-118).
    Everything { points: usize },
}

/// Every GPU, and why there is none or why their values stand still.
pub(crate) fn gpu_view(cells: &Cells<'_>, nvml: Option<&ReaderStatus>, depth: Depth) -> GpuView {
    let cards: Vec<GpuCard> = gpus(cells.snapshot)
        .into_iter()
        .map(|gpu| card(cells, gpu, depth))
        .collect();
    GpuView {
        unavailable_reason: trouble(cards.is_empty(), nvml),
        cards,
    }
}

/// The view of a run that leaves the GPUs alone.
pub(crate) fn gpus_not_read() -> GpuView {
    GpuView {
        cards: Vec::new(),
        unavailable_reason: Some(TURNED_OFF.to_owned()),
    }
}

fn trouble(has_no_gpu: bool, nvml: Option<&ReaderStatus>) -> Option<String> {
    match nvml {
        Some(reader) if matches!(reader.state, ReaderState::Restarting | ReaderState::Stuck) => {
            Some(reader_text("NVML", reader))
        }
        // Off: its reader has not heard yet that the GPUs are turned on.
        Some(reader)
            if has_no_gpu && matches!(reader.state, ReaderState::Off | ReaderState::Starting) =>
        {
            Some(SEARCHING.to_owned())
        }
        _ => has_no_gpu.then(|| NONE_FOUND.to_owned()),
    }
}

/// Gives a GPU without a power limit the highest draw the history recorded,
/// which its power bar is scaled to (D-118).
///
/// Only a record that reaches back before today counts: a history kept in
/// memory starts with dgxtop, and one bar of today may hold only the minutes
/// since a start, whose peak would be an idle draw.
pub(crate) fn add_recorded_power(view: &mut GpuView, history: &HistoryView) {
    if history.disk != DiskHistory::On {
        return;
    }
    let recorded = history.charts.iter().filter(|chart| {
        let days = chart.means.iter().flatten().count();
        chart.kind == HistoryChartKind::GpuPower && days > 1
    });
    for chart in recorded {
        let mut cards = view.cards.iter_mut();
        if let Some(card) = cards.find(|card| card.entity_id == chart.series.entity) {
            card.recorded_power_peak = chart.peak;
        }
    }
}

fn card(cells: &Cells<'_>, gpu: &Entity, depth: Depth) -> GpuCard {
    let id = gpu.id.as_str();
    let cell = |metric| cells.cell(metric, id);
    let scoped = |metric, scope| cells.cell_in(metric, id, scope);
    let is_unified = has_unified_memory(gpu);
    let (utilization_trend, power_trend) = match depth {
        Depth::Card { points } => {
            let utilization = cells.trend(Metric::GpuUtilizationCompute, id, points);
            (utilization, Trend::default())
        }
        Depth::Everything { points } => (
            Trend::default(),
            cells.trend(Metric::GpuPowerDraw, id, points),
        ),
    };
    let mut card = GpuCard {
        entity_id: gpu.id.clone(),
        label: gpu.gpu_label(),
        name: model_of(gpu),
        uuid: gpu_uuid(&gpu.id).map(label_text),
        unified_memory: is_unified,
        utilization: cell(Metric::GpuUtilizationCompute),
        memory_busy: cell(Metric::GpuUtilizationMemoryBusy),
        temperature: cell(Metric::GpuTemperature),
        power_draw: cell(Metric::GpuPowerDraw),
        power_limit: cell(Metric::GpuPowerLimit),
        clocks: clocks(cells, id),
        fan: if is_unified {
            fastest(cooling_fans(cells, gpu)).map_or_else(|| nothing(Unit::Rpm), |fan| fan.rpm)
        } else {
            cell(Metric::GpuFanSpeed)
        },
        framebuffer_used: cell(Metric::GpuMemoryFbUsed),
        framebuffer_free: cell(Metric::GpuMemoryFbFree),
        framebuffer_total: cell(Metric::GpuMemoryFbTotal),
        framebuffer_reserved: cell(Metric::GpuMemoryFbReserved),
        process_allocated: cell(Metric::GpuMemoryProcessAllocated),
        system_ram_total: if is_unified {
            cells.cell(Metric::MemoryTotal, MEMORY)
        } else {
            MetricCell::missing(Unit::Bytes, CellState::Unsupported)
        },
        pcie_tx: cell(Metric::GpuPcieTx),
        pcie_rx: cell(Metric::GpuPcieRx),
        energy: cell(Metric::GpuEnergyTotal),
        ecc_corrected: cell(Metric::GpuEccCorrected),
        ecc_uncorrected: cell(Metric::GpuEccUncorrected),
        retired_single: cell(Metric::GpuRetiredPagesSingle),
        retired_double: cell(Metric::GpuRetiredPagesDouble),
        encoder: cell(Metric::GpuEncoderUtilization),
        decoder: cell(Metric::GpuDecoderUtilization),
        jpeg: cell(Metric::GpuJpegUtilization),
        optical_flow: cell(Metric::GpuOpticalFlowUtilization),
        nvlink_active: cell(Metric::GpuNvlinkActive),
        performance_state: cell(Metric::GpuPerformanceState),
        throttle_reasons: cell(Metric::GpuThrottleReasons),
        temperature_slowdown: scoped(Metric::GpuTemperatureThreshold, SCOPE_SLOWDOWN),
        temperature_shutdown: scoped(Metric::GpuTemperatureThreshold, SCOPE_SHUTDOWN),
        pcie_generation: cell(Metric::GpuPcieLinkGeneration),
        pcie_width: cell(Metric::GpuPcieLinkWidth),
        pcie_generation_max: scoped(Metric::GpuPcieLinkMaximum, SCOPE_LINK_GENERATION),
        pcie_width_max: scoped(Metric::GpuPcieLinkMaximum, SCOPE_LINK_WIDTH),
        details: None,
        metadata: attributes_of(gpu, &CARD_KEYS),
        utilization_trend,
        power_trend,
        recorded_power_peak: None,
    };
    if matches!(depth, Depth::Everything { .. }) {
        card.details = Some(Box::new(details(cells, gpu, &card)));
    }
    card
}

fn details(cells: &Cells<'_>, gpu: &Entity, card: &GpuCard) -> GpuDetails {
    let id = gpu.id.as_str();
    let cell = |metric| cells.cell(metric, id);
    let scoped = |metric, scope| cells.cell_in(metric, id, scope);
    let bus_width = cell(Metric::GpuMemoryBusWidth);
    GpuDetails {
        pcie_bandwidth: pcie_bandwidth(&card.pcie_generation, &card.pcie_width),
        pcie_bandwidth_max: pcie_bandwidth(&card.pcie_generation_max, &card.pcie_width_max),
        pcie_tx_driver_kb: cell(Metric::GpuPcieTxDriver).value_f64(),
        pcie_rx_driver_kb: cell(Metric::GpuPcieRxDriver).value_f64(),
        pcie_replays: cell(Metric::GpuPcieReplays),
        pcie_recoveries: cell(Metric::GpuPcieRecoveries),
        pcie_errors: by_scope(cells, id, Metric::GpuPcieErrors, &PCIE_ERRORS),
        errors: cell(Metric::GpuErrors),
        error_code: cell(Metric::GpuErrorCode),
        cores: cell(Metric::GpuCores),
        memory_bandwidth_max: memory_bandwidth(
            &scoped(Metric::GpuClockMaximum, "memory"),
            &bus_width,
        ),
        memory_bus_width: bus_width,
        bar1_used: cell(Metric::GpuMemoryBar1Used),
        bar1_total: cell(Metric::GpuMemoryBar1Total),
        power_limit_default: cell(Metric::GpuPowerLimitDefault),
        power_limit_minimum: cell(Metric::GpuPowerLimitMinimum),
        power_limit_maximum: cell(Metric::GpuPowerLimitMaximum),
        power_limit_requested: cell(Metric::GpuPowerLimitRequested),
        power_instant: cell(Metric::GpuPowerInstant),
        fans: cooling_fans(cells, gpu),
        activity: activity(cells, id),
        temperature_max_operating: scoped(Metric::GpuTemperatureThreshold, SCOPE_MAX_OPERATING),
        temperature_target: scoped(Metric::GpuTemperatureThreshold, SCOPE_TARGET),
        encoder_sessions: cell(Metric::GpuEncoderSessions),
        encoder_fps: cell(Metric::GpuEncoderFps),
        encoder_latency: cell(Metric::GpuEncoderLatency),
        throttle_time: by_scope(cells, id, Metric::GpuThrottleTime, &THROTTLE_CAUSES),
        unified_memory: card.unified_memory.then(|| UnifiedMemoryView {
            available: cells.cell(Metric::MemoryAvailable, MEMORY),
            pressure: pressure_view(cells, PressureResource::Memory, MEMORY),
        }),
        attributes: attributes_of(gpu, &DETAIL_KEYS),
    }
}

/// `metric` of `gpu` in each of `scopes`, by the label beside it.
fn by_scope(
    cells: &Cells<'_>,
    gpu: &str,
    metric: Metric,
    scopes: &[(&str, &str)],
) -> Vec<LabeledCell> {
    let scopes = scopes.iter().map(|(scope, label)| LabeledCell {
        label: (*label).to_owned(),
        cell: cells.cell_in(metric, gpu, scope),
    });
    scopes.collect()
}

/// The clocks now, which say why where they are missing, then the maximum of
/// each that has one.
fn clocks(cells: &Cells<'_>, gpu: &str) -> Vec<LabeledCell> {
    let now = CLOCKS.iter().map(|(metric, label)| LabeledCell {
        label: (*label).to_owned(),
        cell: cells.cell(*metric, gpu),
    });
    let values = &cells.snapshot.values;
    let best = CLOCKS.iter().filter_map(|(_, scope)| {
        let entry = values.get(Metric::GpuClockMaximum, gpu, scope)?;
        Some(LabeledCell {
            label: format!("{scope} max"),
            cell: cells.cell_of(entry),
        })
    });
    now.chain(best).collect()
}

/// The chip's own counters, where it has them.
fn activity(cells: &Cells<'_>, gpu: &str) -> Option<GpuActivity> {
    let cell = |metric| cells.cell(metric, gpu);
    cells.entry(Metric::GpuActivitySm, gpu)?;
    Some(GpuActivity {
        graphics: cell(Metric::GpuActivityGraphics),
        sm: cell(Metric::GpuActivitySm),
        sm_occupancy: cell(Metric::GpuActivitySmOccupancy),
        tensor: cell(Metric::GpuActivityTensor),
        fp64: cell(Metric::GpuActivityFp64),
        fp32: cell(Metric::GpuActivityFp32),
        fp16: cell(Metric::GpuActivityFp16),
        integer: cell(Metric::GpuActivityInteger),
        memory: cell(Metric::GpuActivityMemory),
    })
}

/// What of `keys` the driver tells of `gpu`, in their order.
fn attributes_of(gpu: &Entity, keys: &[&str]) -> Vec<(String, String)> {
    let told = |key: &&str| Some(((*key).to_owned(), label_text(gpu.attribute(key)?)));
    keys.iter().filter_map(told).collect()
}

/// The most the memory can carry, by its highest clock (MHz) and the width
/// of its bus (bits).
fn memory_bandwidth(clock: &MetricCell, bus_width: &MetricCell) -> MetricCell {
    worked_out(Unit::BytesPerSecond, &[clock, bus_width], || {
        let (clock, bus_width) = (clock.value_f64()?, bus_width.value_f64()?);
        Scalar::real(memory_peak_bytes_per_second(clock, bus_width)?)
    })
}

/// What a `PCIe` link of `generation` and `width` can carry one way.
fn pcie_bandwidth(generation: &MetricCell, width: &MetricCell) -> MetricCell {
    worked_out(Unit::BytesPerSecond, &[generation, width], || {
        let whole = |cell: &MetricCell| cell.value?.whole();
        Scalar::real(pcie_bytes_per_second(whole(generation)?, whole(width)?)?)
    })
}

#[cfg(test)]
mod tests {
    use crate::presentation::testkit::a_second_of;
    use dgxtop_core::bars::{BarSize, Window};
    use dgxtop_core::entity::{EntityKind, SCOPE_GPU, SCOPE_SYSTEM};
    use dgxtop_core::identity::Series;
    use dgxtop_core::reading::{AdapterId, Missing};
    use dgxtop_core::snapshot::{Snapshot, Value};
    use dgxtop_core::testing::{add, counted, measured, missing, put, snapshot};
    use dgxtop_core::view::{HistoryChartView, TimeAxis};

    use super::*;

    const GB10: &str = "gpu:GPU-aaaa1111";
    const RTX: &str = "gpu:GPU-bbbb2222";
    const EVERYTHING: Depth = Depth::Everything { points: 60 };

    fn view(snapshot: &Snapshot, nvml: Option<&ReaderStatus>, depth: Depth) -> GpuView {
        let trends = a_second_of(snapshot);
        let cells = Cells {
            snapshot,
            trends: &trends,
            now_ns: 2,
        };
        gpu_view(&cells, nvml, depth)
    }

    /// The RTX's values: `(metric, scope, value)`.
    fn tell(snapshot: &mut Snapshot, values: &[(Metric, &str, Value)]) {
        for (metric, scope, value) in values {
            put(snapshot, *metric, RTX, *scope, value.clone());
        }
    }

    fn two_gpus() -> Snapshot {
        let mut snapshot = snapshot();
        let rtx = Entity::new(RTX, EntityKind::Gpu, "NVIDIA GeForce RTX 5080")
            .with(attributes::NVML_INDEX, "1")
            .with(attributes::UUID, "GPU-bbbb2222")
            .with(attributes::PCI_BUS_ID, "00000000:01:00.0")
            .with(attributes::GPU_PEERS, "0:PHB:none")
            .with(attributes::CPU_AFFINITY, "0-31");
        let gb10 = Entity::new(GB10, EntityKind::Gpu, "NVIDIA GB10")
            .with(attributes::NVML_INDEX, "0")
            .with(attributes::MEMORY_MODEL, "unified")
            .with(attributes::C2C_LINKS, "8");
        add(&mut snapshot, rtx);
        add(&mut snapshot, gb10);
        let idle = measured(0.0, 1);
        put(
            &mut snapshot,
            Metric::GpuUtilizationCompute,
            GB10,
            SCOPE_GPU,
            idle,
        );
        let none = missing(Missing::Unsupported, 1);
        put(
            &mut snapshot,
            Metric::GpuMemoryFbUsed,
            GB10,
            SCOPE_GPU,
            none,
        );
        snapshot
    }

    fn details(view: &GpuView, place: usize) -> &GpuDetails {
        view.cards[place].details.as_deref().unwrap()
    }

    #[test]
    fn cards_stand_by_the_drivers_index_and_keep_zero_apart_from_nothing() {
        let view = view(&two_gpus(), None, Depth::Card { points: 60 });
        let labels: Vec<(&str, &str)> = view
            .cards
            .iter()
            .map(|card| (card.label.as_str(), card.entity_id.as_str()))
            .collect();
        assert_eq!(labels, [("GPU 0", GB10), ("GPU 1", RTX)]);
        assert_eq!(view.unavailable_reason, None);
        let [gb10, rtx] = &view.cards[..] else {
            panic!("two cards")
        };
        assert_eq!(gb10.utilization.value_f64(), Some(0.0));
        assert_eq!(gb10.utilization_trend.steps, [Some(0.0); 4]);
        assert_eq!(gb10.framebuffer_used.state, CellState::Unsupported);
        assert_eq!(gb10.temperature.state, CellState::Unavailable);
        assert_eq!(rtx.uuid.as_deref(), Some("GPU-bbbb2222"));
        let keys: Vec<&str> = rtx.metadata.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, [attributes::UUID, attributes::PCI_BUS_ID]);
        assert_eq!(rtx.details, None, "only the GPU view shows them");
    }

    /// A GPU without memory of its own has the room and the troubles of the
    /// system's memory (D-135).
    #[test]
    fn a_unified_gpu_carries_the_memory_it_allocates_from() {
        let mut snapshot = two_gpus();
        for (metric, value) in [
            (Metric::MemoryTotal, counted(128 << 30, 1)),
            (Metric::MemoryAvailable, counted(44 << 30, 1)),
            (Metric::MemoryPressureSomeAvg10, measured(2.4, 1)),
        ] {
            put(&mut snapshot, metric, MEMORY, SCOPE_SYSTEM, value);
        }
        let view = view(&snapshot, None, EVERYTHING);
        let total = view.cards[0].system_ram_total.value;
        assert_eq!(total, Some(Scalar::Whole(128 << 30)));
        let memory = details(&view, 0).unified_memory.as_ref().unwrap();
        assert_eq!(memory.available.value, Some(Scalar::Whole(44 << 30)));
        let pressure = memory.pressure.as_ref().unwrap();
        assert_eq!(pressure.some[0].value_f64(), Some(2.4));

        let state = view.cards[1].system_ram_total.state;
        assert_eq!(state, CellState::Unsupported);
        assert_eq!(details(&view, 1).unified_memory, None);
    }

    /// What the hardware could carry follows from its clock, bus and link
    /// (D-48); without one of them it is unknown, never 0.
    #[test]
    fn bandwidths_follow_from_clock_bus_and_link() {
        let mut snapshot = two_gpus();
        tell(
            &mut snapshot,
            &[
                (Metric::GpuClockMaximum, "memory", measured(15_001.0, 1)),
                (Metric::GpuMemoryBusWidth, SCOPE_GPU, counted(256, 1)),
                (Metric::GpuPcieLinkGeneration, SCOPE_GPU, counted(1, 1)),
                (Metric::GpuPcieLinkWidth, SCOPE_GPU, counted(16, 1)),
                (
                    Metric::GpuPcieLinkMaximum,
                    SCOPE_LINK_GENERATION,
                    counted(9, 1),
                ),
                (Metric::GpuPcieLinkMaximum, SCOPE_LINK_WIDTH, counted(16, 1)),
                (Metric::GpuPcieTxDriver, SCOPE_GPU, counted(2_243, 1)),
            ],
        );
        let view = view(&snapshot, None, EVERYTHING);
        let rtx = details(&view, 1);
        // 15001 MHz × 2 × 256 bit / 8.
        let peak = rtx.memory_bandwidth_max.value_f64().unwrap();
        assert!((peak - 960.064e9).abs() < 1.0, "{peak}");
        assert_eq!(rtx.memory_bandwidth_max.unit, Unit::BytesPerSecond);
        assert_eq!(rtx.pcie_bandwidth.value_f64(), Some(4e9));
        assert_eq!(
            rtx.pcie_bandwidth_max.state,
            CellState::Unavailable,
            "nobody knows a ninth generation"
        );
        // The driver's own figure is shown beside the one that has a unit.
        assert_eq!(rtx.pcie_tx_driver_kb, Some(2243.0));
        assert_eq!(view.cards[1].pcie_tx.value, None);
        assert_eq!(details(&view, 0).memory_bandwidth_max.value, None);
    }

    #[test]
    fn the_gpu_view_tells_fans_clocks_causes_and_where_the_gpu_sits() {
        let mut snapshot = two_gpus();
        tell(
            &mut snapshot,
            &[
                (Metric::GpuFanSpeed, "fan:10", measured(30.0, 1)),
                (Metric::GpuFanSpeed, "fan:2", measured(47.0, 1)),
                (Metric::GpuFanSpeed, "fan:0", measured(45.0, 1)),
                (Metric::GpuFanRpm, "fan:2", measured(1_480.0, 1)),
                (Metric::GpuClockMaximum, "sm", measured(3_090.0, 1)),
                (
                    Metric::GpuThrottleTime,
                    SCOPE_THROTTLE_POWER,
                    measured(219.0, 1),
                ),
                (Metric::GpuPowerDraw, SCOPE_GPU, measured(300.0, 1)),
            ],
        );
        let view = view(&snapshot, None, EVERYTHING);
        let told = |rows: &[LabeledCell]| -> Vec<(String, Option<f64>)> {
            let rows = rows.iter();
            rows.map(|row| (row.label.clone(), row.cell.value_f64()))
                .collect()
        };
        let row = |label: &str, value| (label.to_owned(), value);
        let rtx = details(&view, 1);
        let fans = rtx.fans.iter();
        let fans: Vec<(&str, Option<f64>, Option<f64>)> = fans
            .map(|fan| (&*fan.label, fan.speed.value_f64(), fan.rpm.value_f64()))
            .collect();
        let told_fans = [
            ("fan 0", Some(45.0), None),
            ("fan 2", Some(47.0), Some(1_480.0)),
            ("fan 10", Some(30.0), None),
        ];
        assert_eq!(fans, told_fans);
        let clocks = told(&view.cards[1].clocks);
        assert_eq!(clocks.len(), 5, "{clocks:?}");
        assert_eq!(clocks[4], row("sm max", Some(3_090.0)));
        assert_eq!(told(&rtx.throttle_time)[0], row("power", Some(219.0)));
        assert_eq!(view.cards[1].power_trend.steps, [Some(300.0); 4]);
        let peers = (attributes::GPU_PEERS.to_owned(), "0:PHB:none".to_owned());
        assert!(rtx.attributes.contains(&peers));
        let links = (attributes::C2C_LINKS.to_owned(), "8".to_owned());
        assert!(details(&view, 0).attributes.contains(&links));
        assert_eq!(details(&view, 0).fans, []);
    }

    #[test]
    fn a_reader_in_trouble_and_a_host_without_a_gpu_say_so() {
        let reason = |snapshot: &Snapshot, state| {
            let nvml = ReaderStatus {
                state,
                detail: Some("no answer for 2 s".to_owned()),
                ..ReaderStatus::starting(AdapterId::Nvml)
            };
            view(snapshot, Some(&nvml), EVERYTHING).unavailable_reason
        };
        let empty = snapshot();
        let none = Some(NONE_FOUND.to_owned());
        assert_eq!(view(&empty, None, EVERYTHING).unavailable_reason, none);
        assert_eq!(reason(&empty, ReaderState::Healthy), none);
        let searching = Some(SEARCHING.to_owned());
        assert_eq!(reason(&empty, ReaderState::Starting), searching);
        assert_eq!(reason(&empty, ReaderState::Off), searching);
        let hangs = "NVML: hangs in the kernel (no answer for 2 s)";
        let stuck = reason(&two_gpus(), ReaderState::Stuck);
        assert_eq!(stuck.as_deref(), Some(hangs));
        assert_eq!(reason(&two_gpus(), ReaderState::Failing), None);
    }

    /// A first start, and a history kept in memory only, know no more than
    /// the minutes since the start.
    #[test]
    fn a_bar_without_a_limit_gets_the_peak_of_a_record_of_days() {
        const DAY_S: i64 = 86_400;
        let chart = |gpu: &str, days: usize| HistoryChartView {
            kind: HistoryChartKind::GpuPower,
            subject: String::new(),
            series: Series::new(Metric::GpuPowerDraw, gpu, SCOPE_GPU),
            unit: Unit::Watts,
            scale_max: None,
            means: [vec![None], vec![Some(10.0); days]].concat(),
            standing: Vec::new(),
            mean: None,
            peak: Some(80.0),
            held_s: 0.0,
            parts: Vec::new(),
        };
        let peaks = |disk| {
            let mut view = view(&two_gpus(), None, EVERYTHING);
            let history = HistoryView {
                axis: TimeAxis {
                    bar: BarSize::OneDay,
                    window: Window::ending_at(0, DAY_S, 4, 0),
                    utc_offset_s: 0,
                    recorded: (0, 0),
                    came_ns: None,
                },
                charts: vec![chart(GB10, 3), chart(RTX, 1)],
                disk,
                is_partial: false,
            };
            add_recorded_power(&mut view, &history);
            let cards = view.cards.iter();
            cards
                .map(|card| card.recorded_power_peak)
                .collect::<Vec<_>>()
        };
        assert_eq!(peaks(DiskHistory::On), [Some(80.0), None]);
        assert_eq!(peaks(DiskHistory::Off), [None, None]);
    }
}
