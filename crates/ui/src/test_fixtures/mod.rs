//! Readings for unit tests, the same every time: every module filled with
//! realistic values, missing states and gaps in the history.

mod system;

use std::sync::Arc;

use dgxtop_core::bars::{BarSize, SPARE_BARS, Window};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::config::{HeldByCommandLine, Settings};
use dgxtop_core::event::clues::{Clue, Part};
use dgxtop_core::event::figures::{Column, Kept, Moment, Record};
use dgxtop_core::event::trace::{NVIDIA, Trace, Versions};
use dgxtop_core::event::{Event, EventKind, EventsView, Logged};
use dgxtop_core::identity::{ProcessKey, Series};
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{EndCause, RunEnd};
use dgxtop_core::process_table::GpuUsageKind;
use dgxtop_core::reading::AdapterId;
use dgxtop_core::testing::test_process_key;
use dgxtop_core::view::{
    CellState, ConnectionsView, CoreView, CpuView, DiskDeviceView, DiskHistory, DiskView,
    DriveView, FanView, FilesystemView, FinishedRun, FrequencyGroup, GpuCard, GpuDetails, GpuView,
    HeaderView, HistoryChartKind, HistoryChartView, HistoryView, InterfaceView, KernelView,
    LabeledCell, LastGoodView, MemoryCounters, MemoryHolder, MemoryPart, MemoryView, MetricCell,
    ModuleViews, NetworkView, PartTemperature, PressureView, ProcessGpuView, ProcessRowView,
    ProcessesView, ReaderState, ReaderStatus, SessionState, SettingsView, SystemView, TimeAxis,
    Trend, UnifiedMemoryView, ViewModel,
};

use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::Line;

pub(crate) use self::system::{
    LIMITED, NOTHING_YET, Recorder, equal_stops, every_page, lowered_limit, playback, samples,
    system_history,
};
use crate::color::Rgb;
use crate::modules::Show;
use crate::scene::Canvas;
use crate::stage::{Screen, at_rest};
use crate::state::UiState;
use crate::theme::{LevelScale, ThemePalette};
use crate::views::{Look, Tab};

pub(crate) const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
/// When the fixtures' readings were put together, on the boot clock.
const NOW_NS: u64 = 5_000_000_000;

/// The color the dark theme writes a temperature in.
pub(crate) fn temperature_color(celsius: f64) -> Color {
    ThemePalette::dark().level_color(LevelScale::TEMPERATURE.level(celsius))
}

/// Whether `cell` is drawn in `color`, fading toward `ground` or not.
pub(crate) fn is_shade(cell: Color, color: Color, ground: Rgb) -> bool {
    let (cell, color) = (Rgb::from(cell), Rgb::from(color));
    (0..=80_u8).any(|percent| {
        let shade = color.mix(ground, f32::from(percent) / 100.0);
        [(shade.0, cell.0), (shade.1, cell.1), (shade.2, cell.2)]
            .iter()
            .all(|(of, drawn)| of.abs_diff(*drawn) <= 2)
    })
}

/// The words of a line.
pub(crate) fn text_of(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

/// The words of each line.
pub(crate) fn texts_of(lines: &[Line<'_>]) -> Vec<String> {
    lines.iter().map(text_of).collect()
}

/// What a panel leaves of `model` on `width` x `height` cells.
pub(crate) fn drawn(
    model: &ViewModel,
    ui: &UiState,
    (width, height): (u16, u16),
    draw: fn(&mut Canvas<'_>, Rect, &Show<'_>),
) -> Screen {
    let show = Show {
        model,
        ui,
        theme: ThemePalette::dark(),
    };
    at_rest(Rect::new(0, 0, width, height), |canvas| {
        draw(canvas, canvas.area(), &show);
    })
}

/// The core's test process key, started at tick `start`.
pub(crate) fn process_key(pid: i64, start: u64) -> ProcessKey {
    ProcessKey {
        start_time_ticks: start,
        ..test_process_key(pid)
    }
}

pub(crate) fn ok(value: f64, unit: Unit) -> MetricCell {
    MetricCell {
        value: Some(Scalar::real(value).unwrap()),
        unit,
        state: CellState::Ok,
        last_good: None,
    }
}

pub(crate) fn exact(value: u64, unit: Unit) -> MetricCell {
    MetricCell {
        value: Some(Scalar::Whole(value)),
        ..ok(0.0, unit)
    }
}

pub(crate) fn missing(unit: Unit, state: CellState) -> MetricCell {
    MetricCell::missing(unit, state)
}

pub(crate) fn stale(unit: Unit, last: f64, age_ms: u64) -> MetricCell {
    let mut cell = MetricCell::missing(unit, CellState::Stale);
    cell.last_good = Some(LastGoodView {
        value: Scalar::real(last).unwrap(),
        age_ms,
    });
    cell
}

/// One of `points` for each beat; the last ended at the view's moment.
pub(crate) fn trend(points: impl IntoIterator<Item = Option<f64>>) -> Trend {
    let steps = points.into_iter().flat_map(|point| {
        let step = point.map(crate::num::mark);
        [step; Trend::STEPS]
    });
    Trend {
        steps: steps.collect(),
        end_ns: NOW_NS,
        step_ns: 250_000_000,
    }
}

pub(crate) fn cpu_view() -> CpuView {
    let cores = (0..8)
        .map(|index| CoreView {
            core_id: index.to_string(),
            utilization: ok(f64::from(index) * 10.0 + 5.0, Unit::Percent),
            frequency: ok(2400.0, Unit::MHz),
            temperature: missing(Unit::DegC, CellState::Unsupported),
        })
        .collect();
    CpuView {
        model: Some("Grace ARM Neoverse-V2".into()),
        total: ok(45.3, Unit::Percent),
        user: ok(30.1, Unit::Percent),
        system: ok(10.2, Unit::Percent),
        iowait: ok(0.0, Unit::Percent),
        steal: missing(Unit::Percent, CellState::Unsupported),
        cores,
        frequencies: vec![FrequencyGroup {
            maximum: ok(3900.0, Unit::MHz),
            limit: ok(3900.0, Unit::MHz),
            current: ok(3000.0, Unit::MHz),
            cores: 8,
        }],
        package_temperatures: vec![LabeledCell {
            label: "package 0".into(),
            cell: ok(68.0, Unit::DegC),
        }],
        hottest_cluster: None,
        soc_temperatures: vec![LabeledCell {
            label: "soc".into(),
            cell: ok(42.0, Unit::DegC),
        }],
        package_power: vec![LabeledCell {
            label: "package 0".into(),
            cell: ok(45.2, Unit::Watts),
        }],
        power: vec![LabeledCell {
            label: "platform".into(),
            cell: ok(61.5, Unit::Watts),
        }],
        load: [
            ok(1.02, Unit::Count),
            ok(0.98, Unit::Count),
            ok(0.75, Unit::Count),
        ],
        tasks_running: exact(3, Unit::Count),
        tasks_total: exact(412, Unit::Count),
        pressure: None,
        utilization_trend: trend(vec![Some(40.0), Some(42.0), None, Some(45.0)]),
    }
}

fn gpu_card(index: u32) -> GpuCard {
    let unified = index == 1;
    let framebuffer = |value: f64| {
        if unified {
            missing(Unit::Bytes, CellState::Unsupported)
        } else {
            ok(value, Unit::Bytes)
        }
    };
    GpuCard {
        entity_id: format!("gpu:GPU-{index}").into(),
        label: format!("GPU {index}"),
        name: "NVIDIA GB10".into(),
        uuid: Some(format!("GPU-{index}-uuid")),
        unified_memory: unified,
        utilization: ok(90.0 - f64::from(index) * 20.0, Unit::Percent),
        memory_busy: ok(20.0, Unit::Percent),
        temperature: ok(71.0, Unit::DegC),
        power_draw: ok(120.5, Unit::Watts),
        power_limit: ok(250.0, Unit::Watts),
        clocks: vec![
            LabeledCell {
                label: "graphics".into(),
                cell: ok(1980.0, Unit::MHz),
            },
            LabeledCell {
                label: "graphics max".into(),
                cell: ok(2100.0, Unit::MHz),
            },
        ],
        fan: missing(Unit::Percent, CellState::Unsupported),
        framebuffer_used: framebuffer(12.3 * GIB),
        framebuffer_free: framebuffer(67.7 * GIB),
        framebuffer_total: framebuffer(80.0 * GIB),
        framebuffer_reserved: framebuffer(0.5 * GIB),
        process_allocated: ok(10.0 * GIB, Unit::Bytes),
        system_ram_total: if unified {
            ok(64.0 * GIB, Unit::Bytes)
        } else {
            missing(Unit::Bytes, CellState::Unsupported)
        },
        // The unified GPU's driver reports PCIe traffic in an unverified
        // unit: its details carry the driver's reading instead.
        pcie_tx: if unified {
            missing(Unit::BytesPerSecond, CellState::Unavailable)
        } else {
            ok(1.25 * 1024.0 * 1024.0, Unit::BytesPerSecond)
        },
        pcie_rx: if unified {
            missing(Unit::BytesPerSecond, CellState::Unavailable)
        } else {
            missing(Unit::BytesPerSecond, CellState::Warmup)
        },
        energy: ok(4_560_000.0, Unit::Joules),
        ecc_corrected: exact(0, Unit::Count),
        ecc_uncorrected: missing(Unit::Count, CellState::PermissionDenied),
        retired_single: exact(0, Unit::Count),
        retired_double: missing(Unit::Count, CellState::ReadFailed),
        encoder: ok(0.0, Unit::Percent),
        decoder: ok(0.0, Unit::Percent),
        jpeg: ok(0.0, Unit::Percent),
        optical_flow: ok(0.0, Unit::Percent),
        nvlink_active: exact(0, Unit::Count),
        performance_state: exact(2, Unit::Count),
        // Power cap: the clocks are held back by the power budget.
        throttle_reasons: exact(0x4, Unit::Count),
        temperature_slowdown: ok(90.0, Unit::DegC),
        temperature_shutdown: ok(93.0, Unit::DegC),
        // Trained down at idle, in a slot narrower than the card.
        pcie_generation: exact(1, Unit::Count),
        pcie_width: exact(4, Unit::Count),
        pcie_generation_max: exact(4, Unit::Count),
        pcie_width_max: exact(16, Unit::Count),
        details: Some(Box::new(gpu_details(unified))),
        metadata: vec![
            ("uuid".into(), format!("GPU-{index}-uuid")),
            ("pci_bus_id".into(), format!("00000000:0{index}:00.0")),
            ("driver_version".into(), "580.65".into()),
            ("serial".into(), "1320000000001".into()),
            ("compute_mode".into(), "default".into()),
            ("persistence_mode".into(), "enabled".into()),
        ],
        utilization_trend: trend(vec![Some(80.0), None, Some(90.0)]),
        power_trend: trend(vec![Some(120.0), Some(121.0)]),
        recorded_power_peak: None,
    }
}

/// What the GPU view shows beyond the card: a Blackwell `GeForce` with its
/// toolkit, or the unified GB10, whose bus and BAR1 the driver does not
/// report.
fn gpu_details(unified: bool) -> GpuDetails {
    let exact_count = |value: u64| exact(value, Unit::Count);
    let bandwidth = |value: f64| ok(value, Unit::BytesPerSecond);
    let attributes: Vec<(String, String)> = [
        ("architecture", "Blackwell"),
        ("brand", "GeForce"),
        ("compute_capability", "12.0"),
        ("vbios_version", "98.03.3B.00.01"),
        ("inforom_image", "G005.0000.98.01"),
        ("gsp_firmware", "595.104.02"),
        ("board_part_number", "900-1G144-2545-000"),
        ("minor_number", "0"),
        ("pci_device_id", "10de:2c02"),
        ("pci_subsystem_id", "10de:2095"),
        ("nvml_version", "13.595.104.02"),
        ("cuda_driver_version", "13.2"),
        ("kernel_module", "open · gcc 14.2.0"),
        ("cuda_toolkit", "13.4"),
        ("cuda_toolkit_path", "/usr/local/cuda-13.4"),
        ("nvcc_version", "13.4.92"),
        ("cuda_toolkits", "13.4, 12.8"),
        ("numa_nodes", "0"),
        ("cpu_affinity", "0-31"),
        ("gpu_peers", "1:PHB:none"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect();
    GpuDetails {
        pcie_bandwidth: bandwidth(1e9),
        pcie_bandwidth_max: bandwidth(31.5e9),
        pcie_tx_driver_kb: unified.then_some(2243.0),
        pcie_rx_driver_kb: unified.then_some(1767.0),
        pcie_replays: exact_count(0),
        pcie_recoveries: exact_count(43),
        pcie_errors: ["corrected", "not corrected", "fatal"]
            .map(|label| LabeledCell {
                label: label.into(),
                cell: exact_count(0),
            })
            .into(),
        errors: exact_count(0),
        error_code: missing(Unit::Count, CellState::Unavailable),
        cores: exact_count(if unified { 6144 } else { 10_752 }),
        memory_bus_width: if unified {
            unsupported(Unit::Count)
        } else {
            exact_count(256)
        },
        memory_bandwidth_max: if unified {
            unsupported(Unit::BytesPerSecond)
        } else {
            bandwidth(960.064e9)
        },
        bar1_used: ok(6.0 * 1024.0 * 1024.0, Unit::Bytes),
        bar1_total: ok(16.0 * GIB, Unit::Bytes),
        power_limit_default: ok(250.0, Unit::Watts),
        power_limit_minimum: ok(150.0, Unit::Watts),
        power_limit_maximum: ok(300.0, Unit::Watts),
        power_limit_requested: ok(250.0, Unit::Watts),
        power_instant: ok(123.0, Unit::Watts),
        // Like the card's fan: none reported.
        fans: Vec::new(),
        activity: None,
        temperature_max_operating: ok(88.0, Unit::DegC),
        temperature_target: unsupported(Unit::DegC),
        encoder_sessions: exact_count(0),
        encoder_fps: ok(0.0, Unit::CountPerSecond),
        encoder_latency: ok(0.0, Unit::Milliseconds),
        unified_memory: unified.then(|| UnifiedMemoryView {
            available: ok(51.7 * GIB, Unit::Bytes),
            pressure: None,
        }),
        throttle_time: [
            ("power", ok(219.152, Unit::Milliseconds)),
            ("thermal", ok(0.0, Unit::Milliseconds)),
            ("sync boost", ok(0.0, Unit::Milliseconds)),
            ("board limit", ok(0.0, Unit::Milliseconds)),
            ("reliability", unsupported(Unit::Milliseconds)),
        ]
        .into_iter()
        .map(|(label, cell)| LabeledCell {
            label: label.to_owned(),
            cell,
        })
        .collect(),
        attributes,
    }
}

pub(crate) fn gpu_view() -> GpuView {
    GpuView {
        cards: vec![gpu_card(0), gpu_card(1)],
        unavailable_reason: None,
    }
}

pub(crate) fn memory_view() -> MemoryView {
    MemoryView {
        total: ok(64.0 * GIB, Unit::Bytes),
        available: ok(51.7 * GIB, Unit::Bytes),
        used: ok(12.3 * GIB, Unit::Bytes),
        buffers: ok(1.2 * GIB, Unit::Bytes),
        cached: ok(20.1 * GIB, Unit::Bytes),
        swap_total: ok(8.0 * GIB, Unit::Bytes),
        swap_used: ok(0.0, Unit::Bytes),
        // A kernel without the swap counters, PSI or an OOM-kill count: the
        // tests of those lines set their own.
        swap_in: missing(Unit::BytesPerSecond, CellState::Unavailable),
        swap_out: missing(Unit::BytesPerSecond, CellState::Unavailable),
        pressure: None,
        oom_kills: missing(Unit::Count, CellState::Unavailable),
        gpu_resident: Some(ok(10.0 * GIB, Unit::Bytes)),
        used_trend: trend(vec![Some(12.0 * GIB), Some(12.3 * GIB)]),
        gpu_resident_trend: trend(vec![Some(9.5 * GIB), Some(10.0 * GIB)]),
        gpu_processes: Vec::new(),
        gpu_other_bytes: None,
        gpu_process_trends: Vec::new(),
    }
}

pub(crate) fn disk_view() -> DiskView {
    let nvme = DiskDeviceView {
        entity_id: "disk:nvme0n1".into(),
        name: "nvme0n1".into(),
        read_bps: ok(1.25 * 1024.0 * 1024.0, Unit::BytesPerSecond),
        write_bps: ok(0.0, Unit::BytesPerSecond),
        read_iops: ok(120.0, Unit::CountPerSecond),
        write_iops: missing(Unit::CountPerSecond, CellState::Warmup),
        await_ms: ok(0.4, Unit::Milliseconds),
        temperature: ok(58.85, Unit::DegC),
        busy: ok(1.8, Unit::Percent),
    };
    DiskView {
        devices: vec![nvme.clone()],
        charted: Some(nvme),
        filesystems: vec![FilesystemView {
            mount_point: "/".into(),
            block_device: Some("disk:nvme0n1".into()),
            fs_type: "ext4".into(),
            used: ok(812.0 * GIB, Unit::Bytes),
            free: ok(988.0 * GIB, Unit::Bytes),
            available: ok(900.0 * GIB, Unit::Bytes),
            use_percent: ok(45.1, Unit::Percent),
        }],
        pressure: None,
        read_trend: trend(vec![Some(0.0), Some(1.25 * 1024.0 * 1024.0)]),
        write_trend: trend(vec![Some(0.0), Some(0.0)]),
    }
}

/// A resource's stall pressure (D-135): `some` and `full`, each as its
/// 10 s, 60 s and 300 s averages in percent; `full` left out for the CPU.
pub(crate) fn pressure_view(some: [f64; 3], full: Option<[f64; 3]>) -> PressureView {
    let cells = |averages: [f64; 3]| averages.map(|percent| ok(percent, Unit::Percent));
    PressureView {
        some: cells(some),
        full: full.map(cells),
    }
}

pub(crate) fn network_view() -> NetworkView {
    let interface = |name: &str, state: Option<&str>| InterfaceView {
        entity_id: format!("net:{name}").into(),
        name: name.into(),
        state: state.map(str::to_owned),
        link_speed: state.map(|_| 1_000),
        rx_bps: ok(2.5 * 1024.0 * 1024.0, Unit::BytesPerSecond),
        tx_bps: ok(512.0, Unit::BytesPerSecond),
        rx_packets: exact(123_456, Unit::Count),
        tx_packets: exact(654_321, Unit::Count),
        rx_errors: exact(0, Unit::Count),
        tx_errors: exact(0, Unit::Count),
        rx_drops: missing(Unit::Count, CellState::Unavailable),
        tx_drops: exact(2, Unit::Count),
    };
    NetworkView {
        interfaces: vec![interface("enp1s0", Some("up")), interface("wlan0", None)],
        max_visible: 3,
        rx_trend: trend(vec![Some(1024.0), Some(2.5 * 1024.0 * 1024.0)]),
        tx_trend: trend(vec![Some(256.0), Some(512.0)]),
        connections: ConnectionsView {
            tcp: exact(17, Unit::Count),
            tcp_retransmits: ok(0.0, Unit::CountPerSecond),
            sockets: exact(207, Unit::Count),
        },
    }
}

fn unsupported(unit: Unit) -> MetricCell {
    missing(unit, CellState::Unsupported)
}

/// A DGX Spark: its GPU holds most of the RAM. What the parts hold that are
/// in use adds up to 1 GiB more than the kernel counts as used.
pub(crate) fn system_view() -> SystemView {
    let part = |label: &str, celsius| PartTemperature {
        label: label.into(),
        cell: ok(celsius, Unit::DegC),
        trend: trend((0..240).map(|at| Some(celsius - f64::from(at % 7)))),
    };
    let fan = |label: &str, rpm| FanView {
        label: label.into(),
        speed: unsupported(Unit::Percent),
        rpm: ok(rpm, Unit::Rpm),
    };
    SystemView {
        memory_total: ok(128.0 * GIB, Unit::Bytes),
        memory_used: ok(95.0 * GIB, Unit::Bytes),
        memory_pressure: Some(pressure_view([0.4, 0.2, 0.1], Some([0.1, 0.0, 0.0]))),
        memory_parts: [
            (MemoryHolder::Kernel, 1 << 30),
            (MemoryHolder::Devices, 90 << 30),
            (MemoryHolder::Programs, 4 << 30),
            (MemoryHolder::Shared, 1 << 30),
            (MemoryHolder::Cache, 28 << 30),
            (MemoryHolder::Free, 4 << 30),
        ]
        .map(|(holder, bytes)| MemoryPart {
            holder,
            bytes,
            trend: trend([Some(ToF64Lossy::to_f64_lossy(bytes)); 240]),
        })
        .into(),
        unified_memory: true,
        memory: MemoryCounters {
            huge_pages: exact(2 << 30, Unit::Bytes),
            dirty: exact(7 << 20, Unit::Bytes),
            writeback: exact(0, Unit::Bytes),
            committed: exact(6 << 30, Unit::Bytes),
            commit_limit: exact(161 << 30, Unit::Bytes),
            major_faults: ok(0.0, Unit::CountPerSecond),
        },
        temperatures: vec![
            part("CPU 0p", 45.0),
            part("SoC", 44.8),
            part("Wi-Fi", 44.0),
            part("nvme0n1", 39.85),
        ],
        fans: vec![fan("fan 1", 2_142.0), fan("fan 2", 2_192.0)],
        voltages: vec![
            ("+12 V".to_owned(), ok(12.1, Unit::Volts)),
            ("+5 V".to_owned(), ok(5.0, Unit::Volts)),
        ],
        drives: vec![DriveView {
            entity_id: "disk:nvme0n1".into(),
            name: "nvme0n1".into(),
            model: Some("ACME 4T".into()),
            link: Some("Gen5 x4".into()),
            read_bps: ok(1.25 * 1024.0 * 1024.0, Unit::BytesPerSecond),
            write_bps: ok(0.0, Unit::BytesPerSecond),
            busy: ok(1.8, Unit::Percent),
            queue: ok(0.1, Unit::Count),
            await_ms: ok(0.4, Unit::Milliseconds),
            temperature: ok(39.85, Unit::DegC),
        }],
        connections: network_view().connections,
        kernel: KernelView {
            context_switches: ok(4_350.0, Unit::CountPerSecond),
            interrupts: ok(3_810.0, Unit::CountPerSecond),
            tasks_started: ok(12.0, Unit::CountPerSecond),
            tasks_blocked: exact(0, Unit::Count),
            throttle_time: Vec::new(),
            cpus_held_back: exact(0, Unit::Count),
        },
        attributes: vec![
            ("product".into(), "NVIDIA DGX Spark".into()),
            ("operating_system".into(), "Ubuntu 24.04.5 LTS".into()),
        ],
    }
}

/// `count` processes, pid 4242 the first; it alone is on both GPUs.
pub(crate) fn processes_view(count: usize) -> ProcessesView {
    let rows = (0..count)
        .map(|index| {
            let pid = 4242 + i64::try_from(index).unwrap();
            let gpus = if index == 0 {
                vec![
                    ProcessGpuView {
                        gpu_entity_id: "gpu:GPU-0".into(),
                        gpu_label: "GPU 0".into(),
                        usage: GpuUsageKind::Compute,
                        utilization_percent: Some(45.0),
                        encoder_percent: None,
                        decoder_percent: None,
                        memory_bytes: Some(10 * 1024 * 1024 * 1024),
                    },
                    ProcessGpuView {
                        gpu_entity_id: "gpu:GPU-1".into(),
                        gpu_label: "GPU 1".into(),
                        usage: GpuUsageKind::ComputeAndGraphics,
                        utilization_percent: None,
                        encoder_percent: None,
                        decoder_percent: None,
                        memory_bytes: Some(2 * 1024 * 1024 * 1024),
                    },
                ]
            } else {
                vec![ProcessGpuView {
                    gpu_entity_id: "gpu:GPU-0".into(),
                    gpu_label: "GPU 0".into(),
                    usage: GpuUsageKind::Graphics,
                    utilization_percent: Some(5.0),
                    encoder_percent: None,
                    decoder_percent: None,
                    memory_bytes: Some(512 * 1024 * 1024),
                }]
            };
            ProcessRowView {
                key: process_key(pid, 90_100 + u64::try_from(index).unwrap()),
                name: if index == 0 {
                    "python3".into()
                } else {
                    format!("worker-{index}")
                },
                user: "1000".into(),
                cpu_percent: if index == 1 { None } else { Some(12.5) },
                rss_bytes: Some(1024 * 1024 * 1024),
                gpus,
                color_slot: None,
            }
        })
        .collect();
    ProcessesView {
        rows,
        truncated: false,
    }
}

/// Bars of a minute that end at `end_s` and show `shown` of them.
const fn minutes_until(end_s: i64, shown: usize, utc_offset_s: i32) -> TimeAxis {
    let count = shown + SPARE_BARS;
    TimeAxis {
        bar: BarSize::OneMinute,
        window: Window {
            start_s: end_s - 60 * count.cast_signed() as i64,
            step_s: 60,
            count,
        },
        utc_offset_s,
        recorded: (end_s - 10 * 86_400, end_s - 1),
        came_ns: None,
    }
}

/// One hour of bars of a minute ending at [`HISTORY_END_S`]: the CPU has a gap
/// from minute 40 to 44 and a spike to 95 % inside minute 30, whose mean
/// stays at 20 %.
#[expect(
    clippy::too_many_lines,
    reason = "a fixture: one literal of every chart"
)]
pub(crate) fn history_view() -> HistoryView {
    let minutes = |value: &dyn Fn(u64) -> Option<(f64, f64)>| -> Vec<Option<f64>> {
        let shown = (0..60).map(|minute| value(minute).map(|(mean, _)| mean));
        std::iter::repeat_n(None, SPARE_BARS).chain(shown).collect()
    };
    let chart =
        |kind, subject: &str, series, unit, scale_max, means, (mean, peak)| HistoryChartView {
            kind,
            subject: subject.into(),
            series,
            unit,
            scale_max,
            means,
            standing: Vec::new(),
            mean: Some(mean),
            peak: Some(peak),
            held_s: 3_600.0,
            parts: Vec::new(),
        };
    let mut cpu = chart(
        HistoryChartKind::CpuUtilization,
        "",
        Series::new(Metric::CpuUtilizationTotal, "cpu", "host"),
        Unit::Percent,
        Some(100.0),
        minutes(&|minute| match minute {
            40..45 => None,
            30 => Some((20.0, 95.0)),
            _ => Some((20.0, 25.0)),
        }),
        (20.0, 95.0),
    );
    cpu.held_s = 3_300.0;
    let rate = |minute: u64| Some((f64::from(u32::try_from(minute).unwrap()) * 1024.0, 65_536.0));
    let half_rate =
        |minute: u64| Some((f64::from(u32::try_from(minute).unwrap()) * 512.0, 16_384.0));
    // GPU 0 runs a job from minute 50: busy, its memory, heat and power up.
    let job = |idle: f64, busy: f64, peak: f64| {
        move |minute: u64| {
            Some(if minute >= 50 {
                (busy, peak)
            } else {
                (idle, idle)
            })
        }
    };
    let gpu = |kind, index: u64, metric, unit, scale, points, stats| {
        chart(
            kind,
            &format!("GPU {index} · NVIDIA GB10"),
            Series::new(metric, format!("gpu:GPU-{index}"), "gpu"),
            unit,
            scale,
            points,
            stats,
        )
    };
    HistoryView {
        axis: TimeAxis {
            came_ns: Some(NOW_NS),
            ..minutes_until(HISTORY_END_S, 60, 0)
        },
        charts: vec![
            cpu,
            chart(
                HistoryChartKind::MemoryUsed,
                "",
                Series::new(Metric::MemoryUsed, "memory", "system"),
                Unit::Bytes,
                Some(64.0 * GIB),
                minutes(&|_| Some((12.0 * GIB, 12.5 * GIB))),
                (12.0 * GIB, 12.5 * GIB),
            ),
            gpu(
                HistoryChartKind::GpuUtilization,
                0,
                Metric::GpuUtilizationCompute,
                Unit::Percent,
                Some(100.0),
                minutes(&|minute| Some((if minute >= 50 { 90.0 } else { 5.0 }, 98.0))),
                (19.2, 98.0),
            ),
            gpu(
                HistoryChartKind::GpuMemory,
                0,
                Metric::GpuMemoryFbUsed,
                Unit::Bytes,
                Some(80.0 * GIB),
                minutes(&job(2.0 * GIB, 40.0 * GIB, 41.0 * GIB)),
                (8.3 * GIB, 41.0 * GIB),
            ),
            gpu(
                HistoryChartKind::GpuTemperature,
                0,
                Metric::GpuTemperature,
                Unit::DegC,
                Some(100.0),
                minutes(&job(40.0, 75.0, 78.0)),
                (45.8, 78.0),
            ),
            gpu(
                HistoryChartKind::GpuPower,
                0,
                Metric::GpuPowerDraw,
                Unit::Watts,
                Some(250.0),
                minutes(&job(60.0, 220.0, 240.0)),
                (86.7, 240.0),
            ),
            gpu(
                HistoryChartKind::GpuUtilization,
                1,
                Metric::GpuUtilizationCompute,
                Unit::Percent,
                Some(100.0),
                minutes(&|_| Some((30.0, 60.0))),
                (30.0, 60.0),
            ),
            gpu(
                HistoryChartKind::GpuMemory,
                1,
                Metric::GpuMemoryProcessAllocated,
                Unit::Bytes,
                Some(64.0 * GIB),
                minutes(&|_| Some((10.0 * GIB, 10.0 * GIB))),
                (10.0 * GIB, 10.0 * GIB),
            ),
            gpu(
                HistoryChartKind::GpuTemperature,
                1,
                Metric::GpuTemperature,
                Unit::DegC,
                Some(100.0),
                minutes(&|_| Some((45.0, 47.0))),
                (45.0, 47.0),
            ),
            gpu(
                HistoryChartKind::GpuPower,
                1,
                Metric::GpuPowerDraw,
                Unit::Watts,
                Some(250.0),
                minutes(&|_| Some((80.0, 95.0))),
                (80.0, 95.0),
            ),
            chart(
                HistoryChartKind::DiskRead,
                "nvme0n1",
                Series::new(Metric::DiskReadBps, "blockdev:259:0", "device"),
                Unit::BytesPerSecond,
                None,
                minutes(&rate),
                (30_208.0, 65_536.0),
            ),
            chart(
                HistoryChartKind::DiskWrite,
                "nvme0n1",
                Series::new(Metric::DiskWriteBps, "blockdev:259:0", "device"),
                Unit::BytesPerSecond,
                None,
                minutes(&half_rate),
                (15_104.0, 16_384.0),
            ),
            chart(
                HistoryChartKind::NetworkReceive,
                "enp1s0",
                Series::new(Metric::NetRxBps, "netif:ns:2", "interface"),
                Unit::BytesPerSecond,
                None,
                minutes(&rate),
                (30_208.0, 65_536.0),
            ),
            chart(
                HistoryChartKind::NetworkTransmit,
                "enp1s0",
                Series::new(Metric::NetTxBps, "netif:ns:2", "interface"),
                Unit::BytesPerSecond,
                None,
                minutes(&half_rate),
                (15_104.0, 16_384.0),
            ),
        ],
        disk: DiskHistory::On,
        is_partial: false,
    }
}

/// When the last bar of the fixture's history ends, UTC seconds.
const HISTORY_END_S: i64 = 10_020;

/// The GPUs' reader, which broke and starts again 7 s after the readings
/// were taken, and the kernel's, which answered 3 s before.
pub(crate) fn reader_statuses() -> Vec<ReaderStatus> {
    vec![
        ReaderStatus {
            state: ReaderState::Restarting,
            pid: Some(5000),
            missed: 3,
            restarts_at_ns: Some(12_000_000_000),
            detail: Some("the driver did not answer".into()),
            ..ReaderStatus::starting(AdapterId::Nvml)
        },
        ReaderStatus {
            state: ReaderState::Healthy,
            last_answer_ns: Some(2_000_000_000),
            ..ReaderStatus::starting(AdapterId::Procfs)
        },
    ]
}

pub(crate) fn header() -> HeaderView {
    HeaderView {
        host_name: "spark-01".into(),
        kernel: Some("6.12.0".into()),
        uptime_s: Some(3600),
        is_replay: false,
        unwell: Vec::new(),
        total_power: missing(Unit::Watts, CellState::Unavailable),
    }
}

pub(crate) fn full_modules() -> ModuleViews {
    ModuleViews {
        cpu: Some(Arc::new(cpu_view())),
        gpu: Some(Arc::new(gpu_view())),
        memory: Some(Arc::new(memory_view())),
        disk: Some(Arc::new(disk_view())),
        network: Some(Arc::new(network_view())),
        processes: Some(Arc::new(processes_view(12))),
        history: Some(Arc::new(history_view())),
        process_history: Some(Arc::new(process_history_view())),
        system: Some(Arc::new(system_view())),
        settings: Some(Arc::new(SettingsView {
            readers: reader_statuses(),
        })),
    }
}

/// The readings and the state of `tab`, shown.
pub(crate) fn on(tab: Tab) -> (ViewModel, UiState) {
    let look = Look { tab, live: false };
    let ui = UiState {
        asked: look,
        shown: look,
        ..UiState::default()
    };
    (view_model(look.view(), 1), ui)
}

pub(crate) fn view_model(view: ViewKind, frame_revision: u64) -> ViewModel {
    let mut modules = full_modules();
    if view == ViewKind::System {
        // The Manager charts for each view what that one draws.
        modules.history = Some(Arc::new(system_history()));
    }
    ViewModel {
        frame_revision,
        generated_boot_ns: NOW_NS,
        header: header(),
        session: SessionState {
            view,
            ..SessionState::default()
        },
        modules,
        alerts: Vec::new(),
        settings: Settings::default(),
        held: HeldByCommandLine::default(),
        settings_trouble: None,
        finished: Vec::new(),
        events: Arc::new(events()),
        power: None,
        now_ms: EVENTS_MS + 3_600_000,
        utc_offset_s: 0,
    }
}

/// When the latest of [`events`] happened.
pub(crate) const EVENTS_MS: i64 = 1_760_000_000_000;

/// A standstill of NVIDIA's driver after its errors, in all its words.
fn standstill() -> [Logged; 2] {
    let at_ms = EVENTS_MS - 7_200_000;
    let mut trace = Trace {
        program: "blender".to_owned(),
        pid: Some(4242),
        cpu: Some(15),
        seconds: 651,
        ..Trace::default()
    };
    trace.step("btreeUnlink", NVIDIA);
    trace.step("intermapDelDmaMapping", NVIDIA);
    trace.waits("chrome");
    let mut versions = Versions::default();
    versions.take("Linux version 6.12.122+deb13-amd64 (gcc 14)");
    versions.take("NVRM: loading NVIDIA UNIX Open Kernel Module for x86_64  620.85.02  Release");
    let mut stuck = Event::new(at_ms, NVIDIA, trace.words());
    stuck.last_ms = at_ms + 660_000;
    stuck.times = 212;
    stuck.add_line("watchdog: BUG: soft lockup - CPU#15 stuck for 26s! [blender:4242]");
    stuck.add_line("Modules linked in: nvidia_uvm(O) nvidia(O) xfs");
    stuck.add_line("RIP: 0010:btreeUnlink+0x1df/0x360 [nvidia]");
    stuck.clues = vec![Clue {
        seen: "the memory of GPU 0 was 97 % full, 0.4 GiB left".to_owned(),
        weighs: vec![(Part::Software, 4)],
    }];
    stuck.trace = Some(trace);
    stuck.versions = versions.clone();
    let words = "intermapRegisterDmaMapping: Failed to insert new mapping node";
    let mut failed = Event::new(at_ms - 4_500_000, NVIDIA, words);
    failed.last_ms = at_ms - 36_000;
    failed.times = 10;
    failed.add_line(&format!("NVRM: {words}"));
    failed.versions = versions;
    [
        (98, EventKind::Lockup, stuck),
        (97, EventKind::DriverError, failed),
    ]
    .map(|(number, kind, event)| Logged {
        number,
        kind,
        event,
    })
}

/// A sudden stop with the minutes before it, a standstill, and an event or
/// two of each other class.
pub(crate) fn events() -> EventsView {
    const AT_MS: i64 = EVENTS_MS;
    let figure = |part: &str, metric, kept, value| {
        let column = Column {
            part: part.to_owned(),
            metric,
            kept,
        };
        (column, value)
    };
    let moments: Vec<Moment> = (0..60)
        .map(|at| {
            let swing = f64::from(at % 6) * 30.0;
            Moment {
                at_ms: AT_MS - 5_000 * i64::from(60 - at),
                figures: vec![
                    figure(
                        "machine",
                        Metric::HostPowerTotal,
                        Kept::Highest,
                        320.0 + swing,
                    ),
                    figure("GPU 0", Metric::GpuPowerPeak, Kept::Highest, 200.0 + swing),
                    figure("GPU 0", Metric::GpuPowerJump, Kept::Highest, swing),
                    figure(
                        "CPU",
                        Metric::CpuUtilizationTotal,
                        Kept::Highest,
                        92.0 + swing / 30.0,
                    ),
                    figure(
                        "+12 V",
                        Metric::BoardVoltage,
                        Kept::Lowest,
                        12.1 - swing / 600.0,
                    ),
                    figure("+5 V", Metric::BoardVoltage, Kept::Lowest, 5.0),
                ],
                everything: (0..40).map(|one| (format!("value {one}"), 1.5)).collect(),
                programs: vec!["python 4242 · CPU 98 % · GPU 0 97 %".to_owned()],
                ..Moment::default()
            }
        })
        .collect();
    let mut stop = Event::new(AT_MS, "machine", "no shutdown, back 47 s later");
    stop.last_ms = AT_MS + 47_000;
    stop.record = Record::of(&moments);
    stop.clues = vec![
        Clue {
            seen: "the drives count a power loss without warning".to_owned(),
            weighs: vec![(Part::PowerSupply, 3), (Part::WallPower, 2)],
        },
        Clue {
            seen: "nothing was too warm".to_owned(),
            weighs: vec![(Part::Cooling, -2)],
        },
    ];
    let kinds = [
        EventKind::DriveError,
        EventKind::CpuError,
        EventKind::GpuFailure,
        EventKind::GpuHeldBack,
        EventKind::OutOfMemory,
        EventKind::ProgramCrash,
        EventKind::Restart,
    ];
    let others = (1..).zip(kinds).map(|(number, kind)| {
        let mut event = Event::new(AT_MS - (number + 4) * 3_600_000, "part", "it went wrong");
        event.times = u32::try_from(number).unwrap_or(1);
        event.add_line("what the kernel wrote about it: it failed");
        Logged {
            number,
            kind,
            event,
        }
    });
    let stop = Logged {
        number: 99,
        kind: EventKind::SuddenStop,
        event: stop,
    };
    let events = std::iter::once(stop).chain(standstill()).chain(others);
    EventsView::new(events.collect(), None, true)
}

/// A run of 2 h 15 min in color 2 that exited at 14:02.
pub(crate) fn finished_run(pid: i64) -> FinishedRun {
    FinishedRun {
        key: process_key(pid, 9),
        name: format!("job-{pid}"),
        runtime_ns: 135 * 60 * 1_000_000_000,
        cause: EndCause::Exit(0),
        ended_at: "14:02".into(),
        slot: Some(2),
    }
}

/// 2026-10-04T00:00:00Z, the start of the process history fixture's runs.
pub(crate) const RUNS_UTC: i64 = 1_791_072_000_000_000_000;

/// Two runs, the newest first: `ComfyUI/main` (pid 42), killed by dgxtop
/// after 30 min and opened with its charts, and `acme_llm.train` (pid 41),
/// running for 2 h in color 0.
#[expect(clippy::too_many_lines, reason = "a fixture: one literal of every run")]
pub(crate) fn process_history_view() -> dgxtop_core::view::ProcessHistoryView {
    use dgxtop_core::action::Signal;
    use dgxtop_core::process_history::{RunDetails, RunInfo, RunMetric};
    use dgxtop_core::view::{ProcessHistoryView, RunChartView, RunDetailView, RunRowView};
    const SECOND: i64 = 1_000_000_000;
    const MINUTE: i64 = 60 * SECOND;
    let ended = RunEnd {
        utc_ns: RUNS_UTC + 90 * MINUTE,
        cause: EndCause::SignaledByDgxtop(Signal::Sigkill),
    };
    let killed = RunRowView {
        key: process_key(42, 9_000),
        name: "ComfyUI/main".to_owned(),
        started_utc_ns: RUNS_UTC + 60 * MINUTE,
        runtime_ns: 30 * 60 * 1_000_000_000,
        end: Some(ended),
        gpus: vec!["GPU 0".to_owned()],
        gpu_names: vec!["NVIDIA GB10".to_owned()],
        peak_gpu_memory: Some(9.0 * GIB),
        mean_gpu_utilization: Some(35.0),
        mean_cpu: Some(110.0),
        peak_memory: Some(6.5 * GIB),
        peak_children: Some(3.0),
        slot: None,
    };
    let training = RunRowView {
        key: process_key(41, 100),
        name: "acme_llm.train".to_owned(),
        started_utc_ns: RUNS_UTC,
        runtime_ns: 2 * 3600 * 1_000_000_000,
        end: None,
        gpus: vec!["GPU 0".to_owned(), "GPU 1".to_owned()],
        gpu_names: vec!["NVIDIA GB10".to_owned(), "NVIDIA GB10".to_owned()],
        peak_gpu_memory: Some(61.8 * GIB),
        mean_gpu_utilization: Some(97.0),
        mean_cpu: Some(100.0),
        peak_memory: Some(12.0 * GIB),
        peak_children: None,
        slot: Some(0),
    };
    // A bar a minute over the 30 minutes it ran, the last of 80.
    let bars = |top: f64| -> Vec<Option<f64>> {
        let ran = (0..30).map(|minute| Some(top * f64::from(minute) / 29.0));
        let before = std::iter::repeat_n(None, SPARE_BARS + 50);
        before.chain(ran).collect()
    };
    let charts = RunMetric::ALL
        .iter()
        .map(|metric| {
            use dgxtop_core::process_history::GpuFigure;
            let (unit, scale_max) = match (metric, metric.gpu_slot()) {
                (_, Some((_, GpuFigure::Memory))) | (RunMetric::GpuMemory, _) => {
                    (Unit::Bytes, Some(120.0 * GIB))
                }
                (_, Some(_)) | (RunMetric::GpuUtilization, _) => (Unit::Percent, Some(100.0)),
                (RunMetric::Cpu | RunMetric::ChildrenCpu, _) => (Unit::Percent, Some(2_000.0)),
                (RunMetric::Memory | RunMetric::ChildrenMemory | RunMetric::Swap, _) => {
                    (Unit::Bytes, Some(128.0 * GIB))
                }
                (RunMetric::Threads | RunMetric::Children | RunMetric::OpenFiles, _) => {
                    (Unit::Count, None)
                }
                _ => (Unit::BytesPerSecond, None),
            };
            // Figures of the GPUs it used only (D-120).
            let used = metric
                .gpu_slot()
                .is_none_or(|(slot, _)| slot < killed.gpus.len());
            let top = scale_max.unwrap_or(29.0);
            RunChartView {
                metric: *metric,
                unit,
                scale_max,
                means: if used { bars(top) } else { Vec::new() },
                mean: Some(top / 2.0),
                peak: Some(top),
            }
        })
        .collect();
    let gpu_chart = |kind, metric: Metric, top: f64| HistoryChartView {
        kind,
        subject: "GPU 0 · NVIDIA GB10".to_owned(),
        series: Series::new(metric, "gpu:GPU-a", "gpu"),
        unit: metric.unit(),
        scale_max: Some(top),
        means: bars(top),
        standing: Vec::new(),
        mean: Some(top / 2.0),
        peak: Some(top),
        held_s: 1_800.0,
        parts: Vec::new(),
    };
    let opened = RunDetailView {
        info: RunInfo {
            key: killed.key.clone(),
            name: killed.name.clone(),
            command: "/venv/bin/python main.py --listen 0.0.0.0 --port 8188 --output-directory /srv/comfy/out --preview-method auto"
                .to_owned(),
            cwd: "/home/u/code/ComfyUI".to_owned(),
            uid: Some(1000),
            gpus: killed.gpus.clone(),
            started_utc_ns: killed.started_utc_ns,
            last_seen_utc_ns: ended.utc_ns,
            end: Some(ended),
            details: RunDetails {
                parent_pid: Some(7),
                parent_name: "bash".to_owned(),
                executable: "/venv/bin/python3.12".to_owned(),
                cgroup: "/user.slice/user-1000.slice/session-3.scope".to_owned(),
                nice: Some(0),
            },
        },
        // A host whose passwd file does not name uid 1000.
        user: None,
        axis: TimeAxis {
            recorded: (RUNS_UTC / SECOND + 3_600, RUNS_UTC / SECOND + 5_399),
            ..minutes_until(RUNS_UTC / SECOND + 5_400, 80, 8 * 3600)
        },
        charts,
        gpu_charts: vec![
            gpu_chart(HistoryChartKind::GpuPower, Metric::GpuPowerDraw, 140.0),
            gpu_chart(HistoryChartKind::GpuTemperature, Metric::GpuTemperature, 100.0),
        ],
    };
    ProcessHistoryView {
        runs: vec![killed, training],
        more_runs: 0,
        opened: Some(opened),
        utc_offset_s: 8 * 3600,
        cpu_scale: Some(2_000.0),
    }
}
