//! What the screen draws, made by the Manager from what it knows at one
//! moment.
//!
//! Only what the shown view needs is filled in. The screen formats it; it
//! never works a value out again, reads a store or asks the hardware.

use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;

use crate::bars::{BarSize, SPARE_BARS, Stretch, Window};
use crate::commands::ViewKind;
use crate::config::{HeldByCommandLine, Settings};
use crate::event::EventsView;
use crate::identity::{EntityId, ProcessKey, Series};
use crate::metric::{Scalar, Unit};
use crate::num::ToF64Lossy;
use crate::process_history::{EndCause, RunEnd, RunInfo, RunMetric};
use crate::process_table::GpuUsageKind;
use crate::reading::AdapterId;

/// Why a cell has a value or none; always told in words, never by a color
/// alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellState {
    Ok,
    /// The best source of the series gives nothing; the next one does.
    Degraded,
    /// The device does not tell it.
    Unsupported,
    ReadFailed,
    PermissionDenied,
    /// The last value read is too old to tell the present.
    Stale,
    /// A rate waits for the second reading it needs.
    Warmup,
    /// Nothing tells it, or nothing follows from what was read.
    Unavailable,
}

impl CellState {
    #[must_use]
    pub const fn has_value(self) -> bool {
        matches!(self, Self::Ok | Self::Degraded)
    }

    /// Human label used when there is no value.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Degraded => "fallback",
            Self::Unsupported => "unsupported",
            Self::ReadFailed => "read failed",
            Self::PermissionDenied => "permission denied",
            Self::Stale => "stale",
            Self::Warmup => "warming up",
            Self::Unavailable => "unavailable",
        }
    }
}

/// The last value there was, shown beside the state and never for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LastGoodView {
    pub value: Scalar,
    pub age_ms: u64,
}

/// Top of every temperature's scale, as a gauge's 100 % (D-45, D-104): the
/// GPU's temperature bar and History chart, and the color of a temperature
/// wherever it is written.
pub const TEMPERATURE_SCALE_C: f64 = 100.0;

/// One value to show and what there is to know about it.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricCell {
    pub value: Option<Scalar>,
    pub unit: Unit,
    pub state: CellState,
    pub last_good: Option<LastGoodView>,
}

impl MetricCell {
    /// A cell with no value in the given state.
    #[must_use]
    pub const fn missing(unit: Unit, state: CellState) -> Self {
        Self {
            value: None,
            unit,
            state,
            last_good: None,
        }
    }

    /// The value while the cell has a current one.
    pub fn value_f64(&self) -> Option<f64> {
        if self.state.has_value() {
            self.value.map(Scalar::to_f64_lossy)
        } else {
            None
        }
    }

    /// Whether the device reports it at all (D-56). A view leaves out what
    /// it does not; a read that failed still shows its state.
    #[must_use]
    pub const fn is_reported(&self) -> bool {
        self.value.is_some()
            || !matches!(self.state, CellState::Unsupported | CellState::Unavailable)
    }
}

/// What a series held in the last minutes, in even steps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Trend {
    /// The mean of each step, the oldest first; `None` is a gap.
    pub steps: Vec<Option<f32>>,
    /// When the last one ended, on the boot clock.
    pub end_ns: u64,
    pub step_ns: u64,
}

impl Trend {
    /// Steps from one beat to the next, which a chart gives one column.
    pub const STEPS: usize = 4;

    /// The mean of everything it holds.
    #[must_use]
    pub fn mean(&self) -> Option<f64> {
        let held = self.steps.iter().flatten();
        let (count, sum) = held.fold((0_u32, 0.0), |(count, sum), level| {
            (count + 1, sum + f64::from(*level))
        });
        (count > 0).then(|| sum / f64::from(count))
    }
}

/// Colors of GPU processes (D-64, D-65).
///
/// At most this many processes listed at once have a color of their own,
/// the ones holding the most GPU memory; any further process counts among
/// the other processes. The Viewer's process palette has this many colors.
pub const PROCESS_COLOR_SLOTS: usize = 8;

/// What one GPU process holds of a memory bar now (D-64).
///
/// `slot` (`0..PROCESS_COLOR_SLOTS`) picks its color: it stays with the
/// process while it is tracked and follows from its name when it can
/// (D-65), so the process has the same color on every bar, chart and table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessShare {
    pub slot: u8,
    pub name: String,
    pub bytes: u64,
}

/// A tracked GPU process's part of every point of a trend, aligned with
/// the trend at its newest end (D-64); `None` where the process held none.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessTrend {
    pub slot: u8,
    pub trend: Trend,
}

/// A resource's stall pressure (PSI, D-135): the share of the last 10 s,
/// 60 s and 300 s tasks stalled waiting for it, shortest first, as the
/// kernel averages it.
///
/// It is time lost waiting, never how much of the resource is in use.
#[derive(Debug, Clone, PartialEq)]
pub struct PressureView {
    /// While at least one task stalled.
    pub some: [MetricCell; 3],
    /// While every task that was not idle stalled at once; `None` for the
    /// CPU, which has no such state system-wide.
    pub full: Option<[MetricCell; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CoreView {
    pub core_id: String,
    pub utilization: MetricCell,
    pub frequency: MetricCell,
    pub temperature: MetricCell,
}

/// The cores of one kind: the logical CPUs sharing one maximum frequency
/// (`cpuinfo_max_freq`), such as the efficiency or the performance cores of
/// a hybrid CPU.
#[derive(Debug, Clone, PartialEq)]
pub struct FrequencyGroup {
    /// The group's maximum frequency; missing when cpufreq reports none.
    pub maximum: MetricCell,
    /// The highest frequency the cpufreq policy lets the group's cores run
    /// at now (`scaling_max_freq`, D-136): the lowest of them where they
    /// differ. It equals the maximum unless something caps the cores;
    /// missing where the driver reports none.
    pub limit: MetricCell,
    /// The mean current frequency of the group's cores reporting one now
    /// (derived, D-67).
    pub current: MetricCell,
    /// Logical CPUs in the group.
    pub cores: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabeledCell {
    pub label: String,
    pub cell: MetricCell,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CpuView {
    pub model: Option<String>,
    pub total: MetricCell,
    pub user: MetricCell,
    pub system: MetricCell,
    pub iowait: MetricCell,
    pub steal: MetricCell,
    pub cores: Vec<CoreView>,
    /// Current and maximum frequency per kind of core, by ascending
    /// maximum; empty without cpufreq.
    pub frequencies: Vec<FrequencyGroup>,
    pub package_temperatures: Vec<LabeledCell>,
    /// The cluster whose sensor the first package's temperature is, where
    /// that temperature is the hottest of the package's clusters (GB10,
    /// D-68, D-137): `cluster 0p`. `None` where a sensor reports the
    /// package itself.
    pub hottest_cluster: Option<String>,
    pub soc_temperatures: Vec<LabeledCell>,
    /// Each CPU package's power: the CPU line's `⚡` and the CPU's part of
    /// the host's total power (D-106).
    pub package_power: Vec<LabeledCell>,
    /// The platform's and the CPU clusters' power, listed when the panel
    /// is expanded.
    pub power: Vec<LabeledCell>,
    pub load: [MetricCell; 3],
    pub tasks_running: MetricCell,
    pub tasks_total: MetricCell,
    /// The CPU's stall pressure (D-135): the time runnable tasks waited
    /// for a CPU; `None` where the kernel reports none.
    pub pressure: Option<PressureView>,
    pub utilization_trend: Trend,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuCard {
    pub entity_id: EntityId,
    /// Display label (NVML index as shown by the driver); identity is `entity_id`.
    pub label: String,
    pub name: String,
    pub uuid: Option<String>,
    /// The GPU allocates from system RAM (unified memory, e.g. DGX Spark):
    /// it has no framebuffer of its own, and its allocations are RAM use.
    pub unified_memory: bool,
    pub utilization: MetricCell,
    pub memory_busy: MetricCell,
    pub temperature: MetricCell,
    pub power_draw: MetricCell,
    pub power_limit: MetricCell,
    pub clocks: Vec<LabeledCell>,
    pub fan: MetricCell,
    pub framebuffer_used: MetricCell,
    pub framebuffer_free: MetricCell,
    pub framebuffer_total: MetricCell,
    pub framebuffer_reserved: MetricCell,
    pub process_allocated: MetricCell,
    /// On a unified-memory GPU the system RAM its allocations come from,
    /// the scale of its memory bar; unsupported on a GPU with a framebuffer.
    pub system_ram_total: MetricCell,
    pub pcie_tx: MetricCell,
    pub pcie_rx: MetricCell,
    pub energy: MetricCell,
    pub ecc_corrected: MetricCell,
    pub ecc_uncorrected: MetricCell,
    pub retired_single: MetricCell,
    pub retired_double: MetricCell,
    pub encoder: MetricCell,
    pub decoder: MetricCell,
    pub jpeg: MetricCell,
    pub optical_flow: MetricCell,
    pub nvlink_active: MetricCell,
    /// Performance state, 0 (maximum performance) to 15 (D-47).
    pub performance_state: MetricCell,
    /// Clock-limit reason bits ([`crate::gpu_state::THROTTLE_REASONS`]).
    pub throttle_reasons: MetricCell,
    /// The device's own slowdown and shutdown temperatures.
    pub temperature_slowdown: MetricCell,
    pub temperature_shutdown: MetricCell,
    /// The `PCIe` link now (it trains down at idle) and at its best.
    pub pcie_generation: MetricCell,
    pub pcie_width: MetricCell,
    pub pcie_generation_max: MetricCell,
    pub pcie_width_max: MetricCell,
    /// Deep data for the GPU view (D-48); `None` elsewhere, so the overview
    /// carries none of it.
    pub details: Option<Box<GpuDetails>>,
    pub metadata: Vec<(String, String)>,
    /// The utilization's last minutes, for the overview's chart.
    pub utilization_trend: Trend,
    /// The power draw's last minutes on the GPU view, where they may hold a
    /// higher peak than the record.
    pub power_trend: Trend,
    /// The highest power draw the history recorded over the last days, for a
    /// GPU without a power limit on the GPU view, whose power bar it scales
    /// (D-118); `None` elsewhere and until the history answers.
    pub recorded_power_peak: Option<f64>,
}

/// What the GPU view shows of one GPU beyond its card (D-48): its
/// capabilities, slow health, bandwidths, identity and software stack.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuDetails {
    /// Per-direction capacity of the `PCIe` link now and at its best, from
    /// its generation and width (derived, theoretical).
    pub pcie_bandwidth: MetricCell,
    pub pcie_bandwidth_max: MetricCell,
    /// The driver's `PCIe` throughput in its own "KB/s", whose unit it does
    /// not tell (D-11).
    pub pcie_tx_driver_kb: Option<f64>,
    pub pcie_rx_driver_kb: Option<f64>,
    pub pcie_replays: MetricCell,
    pub pcie_recoveries: MetricCell,
    /// The errors on the link by how bad they were, the mildest first.
    pub pcie_errors: Vec<LabeledCell>,
    /// The errors its driver reported while dgxtop watched, and the number
    /// ("Xid") the last trouble began with (D-175).
    pub errors: MetricCell,
    pub error_code: MetricCell,
    /// CUDA cores and the width of the memory bus in bits.
    pub cores: MetricCell,
    pub memory_bus_width: MetricCell,
    /// Peak device-memory bandwidth from the maximum memory clock and the
    /// bus width (derived, theoretical; never a measurement of traffic).
    pub memory_bandwidth_max: MetricCell,
    pub bar1_used: MetricCell,
    pub bar1_total: MetricCell,
    pub power_limit_default: MetricCell,
    pub power_limit_minimum: MetricCell,
    pub power_limit_maximum: MetricCell,
    /// The limit set for the GPU; other limiters may lower it to the
    /// enforced one (D-54).
    pub power_limit_requested: MetricCell,
    /// The driver's instantaneous reading beside the averaged draw (D-54).
    pub power_instant: MetricCell,
    /// What the driver asks of each fan and how fast it turns, in fan order.
    pub fans: Vec<FanView>,
    /// What the chip's own counters say its parts do; `None` on a GPU
    /// without them.
    pub activity: Option<GpuActivity>,
    /// Hottest the GPU runs before it may drop below its base clock, and
    /// the temperature its fans aim for.
    pub temperature_max_operating: MetricCell,
    pub temperature_target: MetricCell,
    pub encoder_sessions: MetricCell,
    pub encoder_fps: MetricCell,
    pub encoder_latency: MetricCell,
    /// Time the clocks were held back since the driver loaded, per cause
    /// (`power`, `thermal`, ...).
    pub throttle_time: Vec<LabeledCell>,
    /// On a unified-memory GPU, the system memory it allocates from
    /// (D-135); `None` on a GPU with a framebuffer of its own.
    pub unified_memory: Option<UnifiedMemoryView>,
    /// Identity, firmware and the driver and CUDA stack, by attribute key
    /// ([`crate::entity::attributes`]).
    pub attributes: Vec<(String, String)>,
}

/// What a GPU did in the last second by its own counters (GPM, D-167), each
/// as a share of what it could have done.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuActivity {
    /// The graphics engine and the SMs had work.
    pub graphics: MetricCell,
    pub sm: MetricCell,
    /// How full of work the SMs were.
    pub sm_occupancy: MetricCell,
    pub tensor: MetricCell,
    pub fp64: MetricCell,
    pub fp32: MetricCell,
    pub fp16: MetricCell,
    pub integer: MetricCell,
    /// Of the bandwidth to its memory.
    pub memory: MetricCell,
}

/// A fan of a GPU or of the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct FanView {
    pub label: String,
    /// What is asked of it, in percent; nobody says it of the machine's own.
    pub speed: MetricCell,
    pub rpm: MetricCell,
}

/// The system memory a unified-memory GPU allocates from (D-135): such a
/// GPU has no memory of its own to run out of, so the room it has left and
/// the health of its memory are the system's.
#[derive(Debug, Clone, PartialEq)]
pub struct UnifiedMemoryView {
    /// RAM the kernel could still hand out (`MemAvailable`): the room left
    /// for the GPU's next allocation as much as for a process's.
    pub available: MetricCell,
    /// The memory's stall pressure: whether tasks already lose time
    /// waiting for memory, however much is in use; `None` where the kernel
    /// reports none.
    pub pressure: Option<PressureView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuView {
    pub cards: Vec<GpuCard>,
    /// Why no GPU data is shown (disabled, NVML unavailable, quarantined ...).
    pub unavailable_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryView {
    pub total: MetricCell,
    pub available: MetricCell,
    pub used: MetricCell,
    pub buffers: MetricCell,
    pub cached: MetricCell,
    pub swap_total: MetricCell,
    pub swap_used: MetricCell,
    /// What is read back from swap and written out to it each second
    /// (D-135): swap in use says what was moved out once, these whether
    /// pages are moving now.
    pub swap_in: MetricCell,
    pub swap_out: MetricCell,
    /// The memory's stall pressure (D-135): the time tasks waited for
    /// memory (reclaim, swap-in, refaults); `None` where the kernel reports
    /// none. On unified memory it is the GPU's memory pressure too.
    pub pressure: Option<PressureView>,
    /// Processes the kernel's OOM killer killed since boot (D-135).
    pub oom_kills: MetricCell,
    /// RAM held by GPU allocations on unified-memory GPUs (part of `used`);
    /// `None` when no GPU shares system RAM.
    pub gpu_resident: Option<MetricCell>,
    pub used_trend: Trend,
    /// What unified-memory GPUs held at each point of `used_trend`; empty
    /// when no GPU shares system RAM.
    pub gpu_resident_trend: Trend,
    /// What each tracked process holds of `gpu_resident` now, in slot order
    /// (D-64); the rest of `gpu_resident` is other GPU processes.
    pub gpu_processes: Vec<ProcessShare>,
    /// What the GPU processes without a color hold of the RAM, counted from
    /// the process lists `gpu_processes` are read from (D-142): unlike the
    /// rest of `gpu_resident`, which is read at another moment, it does not
    /// move while a tracked process's memory does. `None` while those lists
    /// are not known; the rest of `gpu_resident` then stands for it.
    pub gpu_other_bytes: Option<u64>,
    /// Each tracked process's part of the points of `used_trend`.
    pub gpu_process_trends: Vec<ProcessTrend>,
}

/// What holds a part of the RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryHolder {
    Programs,
    Shared,
    /// The GPU on unified memory, else the drivers.
    Devices,
    Kernel,
    /// Of files, given up as soon as somebody needs the room.
    Cache,
    Free,
}

/// A part of the RAM, now and lately.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryPart {
    pub holder: MemoryHolder,
    pub bytes: u64,
    pub trend: Trend,
}

/// The machine itself (D-167): how busy it is (D-192), where its memory is,
/// how warm its parts are, what its fans, its drives, its network and its
/// kernel do. What a GPU does is not here (D-187).
#[derive(Debug, Clone, PartialEq)]
pub struct SystemView {
    /// How busy all of its CPUs are together.
    pub cpu: MetricCell,
    /// What draws power, under the names that the charts of it have.
    pub power: Vec<PowerPart>,
    pub memory_total: MetricCell,
    /// What is in use of it by the kernel's own count, the figure of every
    /// other view (D-191). Its holders are counted apart, so theirs do not
    /// add up to it.
    pub memory_used: MetricCell,
    /// The parts that make up the whole, in the order they are drawn in;
    /// empty while one is not known.
    pub memory_parts: Vec<MemoryPart>,
    /// The time tasks lost waiting for memory (D-135); `None` where the
    /// kernel does not tell.
    pub memory_pressure: Option<PressureView>,
    /// Whether the GPU takes its memory from the RAM.
    pub unified_memory: bool,
    pub memory: MemoryCounters,
    pub temperatures: Vec<PartTemperature>,
    pub fans: Vec<FanView>,
    /// The rails of the power supply and what the board makes of them.
    pub voltages: Vec<(String, MetricCell)>,
    pub drives: Vec<DriveView>,
    /// All of them but the loopback, the lately busier first.
    pub interfaces: Vec<InterfaceView>,
    pub connections: ConnectionsView,
    pub kernel: KernelView,
    /// The machine and what it runs, by attribute key
    /// ([`crate::entity::attributes`]).
    pub attributes: Vec<(String, String)>,
}

/// The machine, a CPU package or a GPU, and what it draws now.
#[derive(Debug, Clone, PartialEq)]
pub struct PowerPart {
    pub kind: HistoryChartKind,
    /// `CPU 0`, `GPU 0 · RTX 5080`; empty for the whole machine.
    pub name: String,
    pub cell: MetricCell,
}

/// What the kernel counts of the memory beside who holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryCounters {
    pub huge_pages: MetricCell,
    pub dirty: MetricCell,
    pub writeback: MetricCell,
    pub committed: MetricCell,
    pub commit_limit: MetricCell,
    pub major_faults: MetricCell,
}

/// How warm one part of the machine is.
#[derive(Debug, Clone, PartialEq)]
pub struct PartTemperature {
    pub label: String,
    pub cell: MetricCell,
    pub trend: Trend,
}

/// A whole drive, whatever is on it.
#[derive(Debug, Clone, PartialEq)]
pub struct DriveView {
    pub entity_id: EntityId,
    pub name: String,
    pub model: Option<String>,
    /// Its `PCIe` link (`Gen5 x4`).
    pub link: Option<String>,
    pub read_bps: MetricCell,
    pub write_bps: MetricCell,
    pub busy: MetricCell,
    pub queue: MetricCell,
    pub await_ms: MetricCell,
    pub temperature: MetricCell,
}

/// The connections of the whole host.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionsView {
    pub tcp: MetricCell,
    /// What was sent once more in a second because no answer came.
    pub tcp_retransmits: MetricCell,
    pub sockets: MetricCell,
}

/// What the kernel does.
#[derive(Debug, Clone, PartialEq)]
pub struct KernelView {
    pub context_switches: MetricCell,
    pub interrupts: MetricCell,
    pub tasks_started: MetricCell,
    pub tasks_blocked: MetricCell,
    /// How long heat slowed each CPU package down since the boot.
    pub throttle_time: Vec<LabeledCell>,
    /// CPUs whose firmware gave them less than was asked for.
    pub cpus_held_back: MetricCell,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiskDeviceView {
    pub entity_id: EntityId,
    pub name: String,
    pub read_bps: MetricCell,
    pub write_bps: MetricCell,
    pub read_iops: MetricCell,
    pub write_iops: MetricCell,
    pub await_ms: MetricCell,
    /// The drive's temperature (D-92); a partition, or a volume stacked on
    /// one device, shows its disk's (D-124).
    pub temperature: MetricCell,
    /// The share of the time it had something to do.
    pub busy: MetricCell,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilesystemView {
    pub mount_point: String,
    /// The listed block device this filesystem lives on (same device
    /// number), so the disk table can show capacity beside its I/O.
    pub block_device: Option<EntityId>,
    pub fs_type: String,
    pub used: MetricCell,
    pub free: MetricCell,
    pub available: MetricCell,
    pub use_percent: MetricCell,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiskView {
    /// The block devices the Disk panel lists, busiest first: those
    /// holding a filesystem (D-124).
    pub devices: Vec<DiskDeviceView>,
    pub filesystems: Vec<FilesystemView>,
    /// The device the panel charts and names in its title (D-124): the
    /// busiest whole disk, whose rates count everything stacked on it,
    /// whether or not it is listed.
    pub charted: Option<DiskDeviceView>,
    /// The host's I/O stall pressure (D-135): the time tasks waited for
    /// I/O on any device; `None` where the kernel reports none.
    pub pressure: Option<PressureView>,
    /// Read rate trend of the charted device, for the panel chart.
    pub read_trend: Trend,
    /// Write rate trend of the charted device.
    pub write_trend: Trend,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceView {
    pub entity_id: EntityId,
    pub name: String,
    pub state: Option<String>,
    /// Of its link, in Mb/s.
    pub link_speed: Option<u64>,
    pub rx_bps: MetricCell,
    pub tx_bps: MetricCell,
    pub rx_packets: MetricCell,
    pub tx_packets: MetricCell,
    pub rx_errors: MetricCell,
    pub tx_errors: MetricCell,
    pub rx_drops: MetricCell,
    pub tx_drops: MetricCell,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetworkView {
    pub interfaces: Vec<InterfaceView>,
    pub max_visible: u32,
    /// Receive rate trend of the first (busiest) interface, for the panel chart.
    pub rx_trend: Trend,
    /// Transmit rate trend of the first (busiest) interface.
    pub tx_trend: Trend,
    pub connections: ConnectionsView,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessGpuView {
    pub gpu_entity_id: EntityId,
    pub gpu_label: String,
    /// Compute, graphics or both contexts on the GPU (D-54).
    pub usage: GpuUsageKind,
    pub utilization_percent: Option<f64>,
    /// The share of the GPU's video encoder the process used (D-139);
    /// left out of the projection while the driver sampled none.
    pub encoder_percent: Option<f64>,
    /// The same of the GPU's video decoder.
    pub decoder_percent: Option<f64>,
    pub memory_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessRowView {
    pub key: ProcessKey,
    pub name: String,
    /// Numeric uid, or a cached user name when resolution already happened off the hot path.
    pub user: String,
    pub cpu_percent: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub gpus: Vec<ProcessGpuView>,
    /// The process's color slot when it is tracked (D-64), so the table
    /// names the colors of the memory bars and charts.
    pub color_slot: Option<u8>,
}

impl ProcessRowView {
    /// What it holds on all its GPUs; `None` while none says.
    #[must_use]
    pub fn gpu_memory_bytes(&self) -> Option<u64> {
        let held = self.gpus.iter().filter_map(|gpu| gpu.memory_bytes);
        held.reduce(u64::saturating_add)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessesView {
    /// Every process on a GPU; the screen sorts and filters them.
    pub rows: Vec<ProcessRowView>,
    /// Processes were left out at the table's bound.
    pub truncated: bool,
}

/// The bars every chart of a page draws, on the wall clock (D-51), which
/// every boot shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeAxis {
    pub bar: BarSize,
    /// Its first [`SPARE_BARS`] lie left of what the charts show.
    pub window: Window,
    /// The local clock's offset from UTC, seconds east: its bars are those
    /// of the local clock (D-82).
    pub utc_offset_s: i32,
    /// The first and the last second there is to show, UTC.
    pub recorded: (i64, i64),
    /// When the last bar came to the others, on the boot clock; `None` where
    /// none follows: at an earlier time, or of a run that ended.
    pub came_ns: Option<u64>,
}

impl TimeAxis {
    /// The bars its charts show.
    #[must_use]
    pub const fn shown(&self) -> usize {
        self.window.count.saturating_sub(SPARE_BARS)
    }

    /// When the first of them begins, UTC seconds.
    #[must_use]
    pub fn start_s(&self) -> i64 {
        self.window.bar_start_s(SPARE_BARS)
    }

    #[must_use]
    pub fn end_s(&self) -> i64 {
        self.window.end_s()
    }

    /// The seconds they cover together.
    #[must_use]
    pub fn span_s(&self) -> i64 {
        self.end_s() - self.start_s()
    }

    /// Whether they end before what is known now.
    #[must_use]
    pub fn is_earlier(&self) -> bool {
        self.end_s() <= self.recorded.1
    }

    /// Whether anything was recorded before them.
    #[must_use]
    pub fn has_earlier(&self) -> bool {
        self.recorded.0 < self.start_s()
    }

    /// Half of what shows further on than `from`, or back.
    #[must_use]
    pub fn beside(&self, from: Stretch, later: bool) -> Stretch {
        let bar = from.bar.step_s().map_or(self.bar, |_| from.bar);
        let last_s = from.until_s.unwrap_or(self.recorded.1);
        let half_s = self.half_s(bar);
        let until_s = if later {
            last_s.saturating_add(half_s)
        } else {
            last_s.saturating_sub(half_s)
        };
        self.until(bar, until_s)
    }

    /// Bars of another size around the middle of `from`; what goes up to the
    /// present still does.
    #[must_use]
    pub fn in_bars_of(&self, from: Stretch, bar: BarSize) -> Stretch {
        let (Some(_), Some(until_s)) = (bar.step_s(), from.until_s) else {
            return Stretch { bar, until_s: None };
        };
        self.around(bar, until_s.saturating_sub(self.half_s(from.bar)))
    }

    /// Bars of `bar` with `middle_s` in the middle.
    #[must_use]
    pub fn around(&self, bar: BarSize, middle_s: i64) -> Stretch {
        self.until(bar, middle_s.saturating_add(self.half_s(bar)))
    }

    /// Bars up to `until_s`, but none of them before the first record.
    fn until(&self, bar: BarSize, until_s: i64) -> Stretch {
        let (first_s, latest_s) = self.recorded;
        let whole_s = 2 * self.half_s(bar) - 1;
        let until_s = until_s.max(first_s.saturating_add(whole_s));
        Stretch {
            bar,
            until_s: (until_s < latest_s).then_some(until_s),
        }
    }

    /// Half of the seconds that bars of `bar` show together.
    fn half_s(&self, bar: BarSize) -> i64 {
        let step_s = bar.step_s().unwrap_or(self.window.step_s);
        let shown = i64::try_from(self.shown()).unwrap_or(i64::MAX);
        (step_s.saturating_mul(shown) / 2).clamp(1, i64::MAX / 4)
    }
}

/// Columns of the history view its panels do not take (the panel border)
/// (D-46).
pub const HISTORY_CHART_MARGIN_COLUMNS: u16 = 2;
/// Width inside the border from which the history view's panels stand two
/// side by side (D-50).
pub const HISTORY_TWO_COLUMN_WIDTH: u16 = 150;
/// Columns between two history panels side by side.
pub const HISTORY_PANEL_GAP: u16 = 3;
/// The label gutter at the left of a history chart (`GPU 0`, `100%`).
pub const HISTORY_GUTTER_COLUMNS: u16 = 7;
/// The legend at the right of a history chart (`max 98.0%`), with the space
/// before it.
pub const HISTORY_LEGEND_COLUMNS: u16 = 17;

/// Columns of a history chart's plot on a terminal `columns` wide (D-50):
/// the panel's width, half the inside when panels stand side by side, less
/// the gutter and the legend.
#[must_use]
pub const fn history_plot_columns(columns: u16) -> u16 {
    let inside = columns.saturating_sub(HISTORY_CHART_MARGIN_COLUMNS);
    let panel = if inside >= HISTORY_TWO_COLUMN_WIDTH {
        (inside - HISTORY_PANEL_GAP) / 2
    } else {
        inside
    };
    panel.saturating_sub(HISTORY_GUTTER_COLUMNS + HISTORY_LEGEND_COLUMNS)
}

/// The bars such a plot shows, two in each column.
///
/// Shared so the Manager reads as many as the screen has room for.
#[must_use]
pub const fn history_bars(columns: u16) -> usize {
    let plot = history_plot_columns(columns) as usize;
    if plot == 0 { 1 } else { plot * 2 }
}

/// From this width on the System page has two panes (D-187): what it draws
/// at the left, what that means in words at the right.
pub const SYSTEM_TWO_PANES_WIDTH: u16 = 104;
/// The columns of a row of its charts beside the plot: what it is of, what
/// it is now, and the most it was, each with the space after it.
pub const SYSTEM_NAME_COLUMNS: u16 = 20;
pub const SYSTEM_NOW_COLUMNS: u16 = 10;
pub const SYSTEM_MOST_COLUMNS: u16 = 10;
/// The narrowest and the widest its right pane is.
const SYSTEM_SIDE_COLUMNS: (u16, u16) = (46, 76);

/// The columns of the System page's right pane on a terminal `columns` wide:
/// three eighths of it; none where the panes stand under each other.
#[must_use]
pub const fn system_side_columns(columns: u16) -> u16 {
    if columns < SYSTEM_TWO_PANES_WIDTH {
        return 0;
    }
    let (least, most) = SYSTEM_SIDE_COLUMNS;
    let share = columns / 8 * 3;
    if share < least {
        least
    } else if share > most {
        most
    } else {
        share
    }
}

/// Columns of a plot on the System page of a terminal `columns` wide.
#[must_use]
pub const fn system_plot_columns(columns: u16) -> u16 {
    let side = system_side_columns(columns);
    let gap = if side == 0 { 0 } else { 1 };
    let beside = SYSTEM_NAME_COLUMNS + SYSTEM_NOW_COLUMNS + SYSTEM_MOST_COLUMNS;
    columns.saturating_sub(side + gap + 2 + beside)
}

/// The bars such a plot shows, as [`history_bars`].
#[must_use]
pub const fn system_bars(columns: u16) -> usize {
    let plot = system_plot_columns(columns) as usize;
    if plot == 0 { 1 } else { plot * 2 }
}

/// What a history chart shows (D-46); the Viewer picks its words and colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryChartKind {
    CpuUtilization,
    MemoryUsed,
    GpuUtilization,
    DiskRead,
    DiskWrite,
    NetworkReceive,
    NetworkTransmit,
    /// Each GPU's memory, temperature and power: charted (D-50) and
    /// summarized over 1 h to 24 h (D-48).
    GpuMemory,
    GpuTemperature,
    GpuPower,
    /// What the CPU packages and the GPUs draw together, and each CPU
    /// package's power (D-106).
    TotalPower,
    CpuPower,
    /// The memory's stall pressure over 10 s (D-135), charted under who
    /// holds the RAM (D-191): while some tasks stalled, and while all did.
    MemoryPressureSome,
    MemoryPressureFull,
    /// The share of time a GPU's memory was read or written, charted under
    /// its utilization, and its first fan's speed, under its temperature
    /// (D-148).
    GpuMemoryActivity,
    GpuFanSpeed,
    /// What the System page draws of the machine's inside (D-187): who
    /// holds the RAM, how warm each part is, how fast each fan turns, what
    /// each rail of the board gives and how busy each drive is.
    MemoryHeld(MemoryHolder),
    PartTemperature,
    FanSpeed,
    BoardVoltage,
    DriveBusy,
}

/// One chart of the history view: a series over the bars of its axis.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryChartView {
    pub kind: HistoryChartKind,
    /// The device charted (`GPU 0 · NVIDIA GB10`, `nvme0n1`); empty for the
    /// host's CPU and memory.
    pub subject: String,
    pub series: Series,
    pub unit: Unit,
    /// Fixed top of the scale (100 %, the RAM total); `None` scales the
    /// chart to its peak.
    pub scale_max: Option<f64>,
    /// Its mean in each bar of the window; `None` where nothing was
    /// recorded.
    pub means: Vec<Option<f64>>,
    /// In the bars of `means` without a reading the one before, where it
    /// stood until the next: some things are read once a minute as long as
    /// nobody looks at them. No bars at all where none can be without.
    pub standing: Vec<Option<f64>>,
    /// Over the time the bars that show hold.
    pub mean: Option<f64>,
    /// The highest of a second there; of an older time, of a longer step.
    pub peak: Option<f64>,
    /// The seconds those bars hold.
    pub held_s: f64,
    /// The tracked processes' parts of a memory chart, in slot order
    /// (D-64); empty for other charts.
    pub parts: Vec<HistoryPart>,
}

impl HistoryChartView {
    /// The joules that a power comes to: its mean over the time it holds
    /// (D-99). Nothing else is an energy.
    #[must_use]
    pub fn energy(&self) -> Option<f64> {
        use HistoryChartKind::{CpuPower, GpuPower, TotalPower};
        let is_power = matches!(self.kind, TotalPower | CpuPower | GpuPower);
        self.mean
            .filter(|_| is_power)
            .map(|watts| watts * self.held_s)
    }
}

/// A tracked process's part of a history chart (D-64): its mean in each bar.
///
/// A time it was not listed counts as 0; `None` where nothing was recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryPart {
    pub slot: u8,
    pub means: Vec<Option<f64>>,
}

/// Rows of runs a Process History projection carries at most: the newest
/// its session's filter keeps (D-113).
pub const MAX_RUN_ROWS: usize = 200;

/// The Process History tab (D-76, D-77): GPU process runs, the newest
/// start first, and the run the session opened.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessHistoryView {
    pub runs: Vec<RunRowView>,
    /// Runs the filter keeps beyond [`MAX_RUN_ROWS`].
    pub more_runs: usize,
    pub opened: Option<RunDetailView>,
    /// Local time's offset from UTC, seconds east.
    pub utc_offset_s: i32,
    /// The CPU's whole: 100 % for each of the host's logical CPUs.
    pub cpu_scale: Option<f64>,
}

/// One run in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRowView {
    pub key: ProcessKey,
    pub name: String,
    pub started_utc_ns: i64,
    pub runtime_ns: u64,
    /// `None` while it runs.
    pub end: Option<RunEnd>,
    pub gpus: Vec<String>,
    /// Each of `gpus`' model now (`NVIDIA GeForce RTX 5080`), in their
    /// order, so a label tells which card it is (D-122); empty where no GPU
    /// of that label is known now.
    pub gpu_names: Vec<String>,
    pub peak_gpu_memory: Option<f64>,
    pub mean_gpu_utilization: Option<f64>,
    pub mean_cpu: Option<f64>,
    pub peak_memory: Option<f64>,
    /// The most descendants it had at once.
    pub peak_children: Option<f64>,
    /// Its color while it holds one (D-64).
    pub slot: Option<u8>,
}

/// A run of five minutes or longer that ended since dgxtop started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedRun {
    pub key: ProcessKey,
    pub name: String,
    pub runtime_ns: u64,
    pub cause: EndCause,
    /// The time of day it ended at: `14:02`.
    pub ended_at: String,
    /// Its color while it holds one (D-64).
    pub slot: Option<u8>,
}

/// The run opened: everything known of it, and its charts as bars of one
/// size (D-77), the latest bar at the right.
#[derive(Debug, Clone, PartialEq)]
pub struct RunDetailView {
    pub info: RunInfo,
    /// The login name of the run's owner, where the host's passwd file
    /// names its uid now (D-138); the run itself keeps the uid.
    pub user: Option<String>,
    /// Its bars end with the run's latest sample unless an earlier time is
    /// looked at; their size is the one asked for, or the one `Auto` chose.
    pub axis: TimeAxis,
    /// One of each figure the run ever told.
    pub charts: Vec<RunChartView>,
    /// The power and the temperature of the GPUs it used, whoever used them
    /// (D-175).
    pub gpu_charts: Vec<HistoryChartView>,
}

/// One chart of a run: its bars, and the run's mean and peak.
#[derive(Debug, Clone, PartialEq)]
pub struct RunChartView {
    pub metric: RunMetric,
    pub unit: Unit,
    /// Top of the scale: the host's CPUs or RAM, the GPUs' memory or
    /// utilization; `None` scales the chart to what it draws.
    pub scale_max: Option<f64>,
    /// Its mean in each bar of the window; `None` where nothing was
    /// recorded.
    pub means: Vec<Option<f64>>,
    /// Over the whole run.
    pub mean: Option<f64>,
    pub peak: Option<f64>,
}

/// Where the history before this run comes from (D-51, D-82).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskHistory {
    /// Nothing is kept: the history starts with dgxtop.
    Off,
    /// Earlier runs and boots are kept on disk in every bar size.
    On,
    /// The history's store could not keep or read them; why.
    Failed(String),
}

/// The history view (D-46): the overview's charts over a longer window, one
/// below the other on one time axis.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryView {
    pub axis: TimeAxis,
    pub charts: Vec<HistoryChartView>,
    pub disk: DiskHistory,
    /// Some of it is still being read from the file.
    pub is_partial: bool,
}

impl HistoryView {
    /// The share of the latest `bars` bars of all charts together in which
    /// something was recorded; none of none.
    #[must_use]
    pub fn recorded_share(&self, bars: usize) -> f64 {
        let latest = self.charts.iter().map(|chart| {
            let earlier = chart.means.len().saturating_sub(bars);
            chart.means.iter().skip(earlier)
        });
        let (mut all, mut recorded) = (0_usize, 0_usize);
        for mean in latest.flatten() {
            all += 1;
            recorded += usize::from(mean.is_some());
        }
        recorded.to_f64_lossy() / all.max(1).to_f64_lossy()
    }
}

/// How the reader of one adapter does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum ReaderState {
    /// Nobody wants its readings: what it reads is turned off.
    #[serde(rename = "off")]
    Off,
    /// It has not answered yet.
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "healthy")]
    Healthy,
    /// It missed answers, and is asked on.
    #[serde(rename = "degraded")]
    Failing,
    /// It broke, and starts again after a pause.
    #[serde(rename = "circuit_open")]
    Restarting,
    /// Its process does not end; no other is started beside it.
    #[serde(rename = "quarantined")]
    Stuck,
}

impl ReaderState {
    /// Whether it needs a word: it answers no more, or not yet again.
    #[must_use]
    pub const fn is_unwell(self) -> bool {
        matches!(self, Self::Failing | Self::Restarting | Self::Stuck)
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::Healthy => "healthy",
            Self::Failing => "not answering",
            Self::Restarting => "broke, starts again soon",
            Self::Stuck => "hangs in the kernel",
        }
    }
}

/// The reader of one adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderStatus {
    pub adapter: AdapterId,
    pub state: ReaderState,
    /// Of its own process, for an adapter that has one.
    pub pid: Option<i32>,
    pub last_answer_ns: Option<u64>,
    /// Answers missed in a row.
    pub missed: u32,
    /// When it starts again.
    pub restarts_at_ns: Option<u64>,
    /// What went wrong last.
    pub detail: Option<String>,
}

impl ReaderStatus {
    /// A reader that was just started.
    #[must_use]
    pub const fn starting(adapter: AdapterId) -> Self {
        Self {
            adapter,
            state: ReaderState::Starting,
            pid: None,
            last_answer_ns: None,
            missed: 0,
            restarts_at_ns: None,
            detail: None,
        }
    }
}

/// What the Settings view shows beside the settings themselves, which are in
/// every projection ([`ViewModel::settings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    /// How the reader of each source does (D-91).
    pub readers: Vec<ReaderStatus>,
}

/// How much something said to the owner matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Something that needs the owner (D-176): every view says it in its line
/// for messages until it is over or hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub severity: Severity,
    /// The most important first: a narrow screen cuts the end.
    pub text: String,
    /// What it is about. What was hidden once is not told again.
    pub subject: String,
    /// The run it is about, whose history tells more.
    pub run: Option<ProcessKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeaderView {
    pub host_name: String,
    pub kernel: Option<String>,
    pub uptime_s: Option<u64>,
    /// What is shown is a recording, not this host.
    pub is_replay: bool,
    /// The readers that do not answer as they should, and how they are.
    pub unwell: Vec<(AdapterId, ReaderState)>,
    /// What the CPU packages and every GPU draw together
    /// (`host.power.total`, D-106); missing while any of them does not
    /// report, and then left out of the header.
    pub total_power: MetricCell,
}

/// What the Manager is to read for the screen. Selections and orders that
/// need no other readings are the screen's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionState {
    pub view: ViewKind,
    /// The run under the Process History's cursor, of any boot, which is
    /// read in full.
    pub selected_process: Option<ProcessKey>,
    /// Keeps the runs whose name or PID hold it.
    pub filter: String,
    /// What the machine's and the GPUs' charts look at (never `Auto`), and
    /// those of the run (D-78, D-80).
    pub charts: Stretch,
    pub run: Stretch,
}

impl Default for SessionState {
    /// What the screen starts with.
    fn default() -> Self {
        Self {
            view: ViewKind::Overview,
            selected_process: None,
            filter: String::new(),
            charts: Stretch {
                bar: BarSize::OF_THE_MACHINE,
                until_s: None,
            },
            run: Stretch::default(),
        }
    }
}

/// Module-level sub-projections (only subscribed/visible topics are filled).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModuleViews {
    pub cpu: Option<Arc<CpuView>>,
    pub gpu: Option<Arc<GpuView>>,
    pub memory: Option<Arc<MemoryView>>,
    pub disk: Option<Arc<DiskView>>,
    pub network: Option<Arc<NetworkView>>,
    pub processes: Option<Arc<ProcessesView>>,
    pub history: Option<Arc<HistoryView>>,
    /// Built beside `history`, for the Process History tab (D-76).
    pub process_history: Option<Arc<ProcessHistoryView>>,
    pub system: Option<Arc<SystemView>>,
    pub settings: Option<Arc<SettingsView>>,
}

/// Everything one frame is drawn from.
#[derive(Debug, Clone)]
pub struct ViewModel {
    /// Counts the models, so a later one is told from an earlier one.
    pub frame_revision: u64,
    pub generated_boot_ns: u64,
    pub header: HeaderView,
    pub session: SessionState,
    pub modules: ModuleViews,
    /// The most serious first.
    pub alerts: Vec<Alert>,
    /// What somebody can set, as it stands now. A change the user asked for
    /// is here at once; what needs a restart is what the next start takes.
    pub settings: Settings,
    pub held: HeldByCommandLine,
    /// Why the settings' file could not be read or written, in one line,
    /// while that is so.
    pub settings_trouble: Option<String>,
    /// The runs that finished last, at most eight, the latest at the end.
    pub finished: Vec<FinishedRun>,
    /// What went wrong with the machine (D-177).
    pub events: Arc<EventsView>,
    pub power: Option<Arc<crate::event::power::Trace>>,
    /// When it was made, in Unix milliseconds.
    pub now_ms: i64,
    /// Local time's offset from UTC, seconds east.
    pub utc_offset_s: i32,
}

/// Holds the newest model for the screen; an older one nobody took is
/// dropped.
#[derive(Debug, Default)]
pub struct ProjectionSlot {
    pending: Mutex<Option<Arc<ViewModel>>>,
}

impl ProjectionSlot {
    pub fn publish(&self, model: Arc<ViewModel>) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(model);
    }

    /// The newest model since the last call.
    pub fn take(&self) -> Option<Arc<ViewModel>> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_cell_has_a_state_and_no_value() {
        let cell = MetricCell::missing(Unit::DegC, CellState::Unsupported);
        assert_eq!(cell.value_f64(), None);
        assert!(!cell.is_reported());
        assert!(MetricCell::missing(Unit::DegC, CellState::ReadFailed).is_reported());
    }

    /// Looking back goes half of what shows at a time and leaves neither the
    /// record nor the present; other bars keep the middle.
    #[test]
    fn the_time_that_shows_moves_within_the_record() {
        let bar = BarSize::OneMinute;
        let axis = TimeAxis {
            bar,
            window: Window::ending_at(100_000, 60, 120 + SPARE_BARS, 0),
            utc_offset_s: 0,
            recorded: (0, 100_000),
            came_ns: None,
        };
        let present = Stretch { bar, until_s: None };
        let back = axis.beside(present, false);
        assert_eq!(back.until_s, Some(100_000 - 3_600));
        assert_eq!(axis.beside(back, true), present);
        let closer = axis.in_bars_of(back, BarSize::OneSecond);
        assert_eq!(closer.until_s, Some(100_000 - 7_200 + 60));
        assert_eq!(axis.in_bars_of(closer, bar), back);
        assert_eq!(axis.in_bars_of(present, BarSize::OneDay).until_s, None);
        let first = (0..99).fold(present, |at, _| axis.beside(at, false));
        assert_eq!(first.until_s, Some(7_199), "its first bar is at the left");
        let whole = axis.around(BarSize::OneDay, 5);
        assert_eq!(whole.until_s, None, "all of it shows");
        // What `auto` chose stays when it moves.
        assert_eq!(axis.beside(Stretch::default(), false), back);
    }

    /// The snapshot document of `--snapshot-json` keeps these words.
    #[test]
    fn a_document_tells_a_readers_state_in_its_own_words() {
        let words = [
            (ReaderState::Off, "off"),
            (ReaderState::Starting, "starting"),
            (ReaderState::Healthy, "healthy"),
            (ReaderState::Failing, "degraded"),
            (ReaderState::Restarting, "circuit_open"),
            (ReaderState::Stuck, "quarantined"),
        ];
        for (state, word) in words {
            assert_eq!(serde_json::to_value(state).unwrap(), word);
        }
    }
}
