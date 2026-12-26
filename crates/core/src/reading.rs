//! What an adapter finds and reads: the one contract between the adapters
//! and the state.
//!
//! An adapter says once what there is ([`Catalog`]) and says it again only
//! when that changed. Each reading then names its source by its place in
//! that catalog and carries a value in the metric's own unit, or why there
//! is none. Whole records follow the same way for what is no single value:
//! the processes and each GPU's process list.
//!
//! An adapter converts and nothing more. A counter crosses as it was read:
//! the state holds the reading before it and works the rate out, and it
//! alone combines what several adapters tell.

use serde::{Deserialize, Serialize};

use crate::clock::ms_to_ns;
use crate::entity::Entity;
use crate::identity::{EntityId, Pid, Series, SourceId};
use crate::metric::Scalar;
use crate::process_table::GpuUsageKind;

/// Longest wait for one answer of an adapter in its own process.
pub const READ_DEADLINE_MS: u32 = 500;
/// What changes slowly is read this often: how full something is and how
/// healthy it is.
const SLOW_MS: u32 = 5_000;
/// What costs a driver or a device a question is read this often at most;
/// the rest are files the kernel keeps in memory.
const DEVICE_MINIMUM_MS: u32 = 1_000;
/// Periods without another reading after which a value is no longer current.
const STALE_PERIODS: u64 = 3;

/// One interface of the host, read by one adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterId {
    Procfs,
    Hwmon,
    Thermal,
    Powercap,
    Nvml,
    Network,
    Filesystem,
    /// Plays a recording of the others.
    Replay,
}

impl AdapterId {
    /// The adapters of a live host, in the order they are listed.
    pub const LIVE: [Self; 7] = [
        Self::Procfs,
        Self::Hwmon,
        Self::Thermal,
        Self::Powercap,
        Self::Nvml,
        Self::Network,
        Self::Filesystem,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Procfs => "procfs",
            Self::Hwmon => "hwmon",
            Self::Thermal => "thermal",
            Self::Powercap => "powercap",
            Self::Nvml => "nvml",
            Self::Network => "network",
            Self::Filesystem => "filesystem",
            Self::Replay => "replay",
        }
    }

    /// What it reads, in the order it is read in one beat: first what every
    /// view shows.
    #[must_use]
    pub const fn groups(self) -> &'static [ReadGroup] {
        use ReadGroup::{
            Board, Capacity, Cpu, Disk, DriveTemperature, Energy, Gpu, GpuActivity, GpuCounters,
            GpuFans, GpuHealth, GpuProcess, GpuRpm, Interfaces, Kernel, Memory, Pcie, Process,
            Protocols, Sensors, Zones,
        };
        match self {
            Self::Procfs => &[Cpu, Memory, Disk, Process, Kernel],
            Self::Hwmon => &[Sensors, DriveTemperature, Board],
            Self::Thermal => &[Zones],
            Self::Powercap => &[Energy],
            Self::Nvml => &[
                Gpu,
                GpuProcess,
                GpuActivity,
                GpuFans,
                GpuRpm,
                GpuHealth,
                GpuCounters,
                Pcie,
            ],
            Self::Network => &[Interfaces, Protocols],
            Self::Filesystem => &[Capacity],
            Self::Replay => &[
                Cpu,
                Memory,
                Disk,
                Process,
                Sensors,
                DriveTemperature,
                Zones,
                Energy,
                Gpu,
                GpuProcess,
                GpuActivity,
                GpuFans,
                GpuRpm,
                GpuHealth,
                GpuCounters,
                Pcie,
                Interfaces,
                Capacity,
                Kernel,
                Protocols,
                Board,
            ],
        }
    }
}

/// What is read together, at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadGroup {
    /// CPU times, load, frequencies and the CPU's pressure.
    Cpu,
    /// The RAM and who holds it, swap and the memory's pressure.
    Memory,
    /// Every block device's counters and the I/O pressure.
    Disk,
    /// What the kernel does, and what slowed the CPUs down.
    Kernel,
    /// The connections of the whole host.
    Protocols,
    /// The processes the GPUs list and the followed runs.
    Process,
    /// Temperatures and power of the CPU and the `SoC`.
    Sensors,
    DriveTemperature,
    /// The mainboard's sensors and fans: asking its chip keeps a CPU busy
    /// for 50 ms on some.
    Board,
    /// Thermal zones.
    Zones,
    /// Energy counters.
    Energy,
    /// What a GPU does now.
    Gpu,
    GpuProcess,
    /// The chip's own counters.
    GpuActivity,
    /// The driver takes milliseconds to ask a fan.
    GpuFans,
    /// How fast the fans turn, which takes as long once more.
    GpuRpm,
    /// Limits, totals, error counts.
    GpuHealth,
    /// The energy total and how long the clocks were held back.
    GpuCounters,
    /// The driver measures each direction for 20 ms.
    Pcie,
    Interfaces,
    /// How full each filesystem is.
    Capacity,
}

impl ReadGroup {
    /// How often it is read while the interval is `interval_ms`.
    #[must_use]
    pub const fn period_ms(self, interval_ms: u32) -> u32 {
        let least = match self {
            Self::Cpu
            | Self::Memory
            | Self::Disk
            | Self::Process
            | Self::Interfaces
            | Self::Kernel
            | Self::Protocols => 0,
            Self::Sensors
            | Self::DriveTemperature
            | Self::Zones
            | Self::Energy
            | Self::Gpu
            | Self::GpuProcess
            | Self::GpuActivity
            | Self::Pcie => DEVICE_MINIMUM_MS,
            Self::GpuFans
            | Self::GpuRpm
            | Self::GpuHealth
            | Self::GpuCounters
            | Self::Capacity
            | Self::Board => SLOW_MS,
        };
        if interval_ms < least {
            least
        } else {
            interval_ms
        }
    }

    /// Whether the driver takes so long to answer it that the rest of the
    /// beat does not wait for it.
    #[must_use]
    pub const fn is_slow(self) -> bool {
        matches!(
            self,
            Self::GpuFans
                | Self::GpuRpm
                | Self::GpuHealth
                | Self::GpuCounters
                | Self::Pcie
                | Self::Board
        )
    }

    /// Whether it is looked at [between two beats](Moment) too: counters
    /// whose files the kernel keeps in memory, so that a look costs
    /// microseconds.
    #[must_use]
    pub const fn is_fine(self) -> bool {
        matches!(self, Self::Cpu | Self::Disk | Self::Interfaces)
    }

    /// Until when a value read at `read_ns` is current.
    #[must_use]
    pub const fn stale_ns(self, read_ns: u64, interval_ms: u32) -> u64 {
        let period_ns = ms_to_ns(self.period_ms(interval_ms) as u64);
        read_ns.saturating_add(STALE_PERIODS.saturating_mul(period_ns))
    }
}

/// How sure it is that a source tells what its metric says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    /// The kernel or the vendor documents it, and it names what it reads.
    Verified,
    /// Known by its name or by the machine it is found on.
    Usable,
}

/// How a value came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleKind {
    Measured,
    /// Worked out from measured values.
    Derived,
    /// Out of a recording: no value of this host.
    Replay,
}

/// What there is to know of a value beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Remark {
    /// What `scaling_cur_freq` tells depends on the cpufreq driver.
    DriverDefinedFrequency,
    /// The mean of the last period by the CPU's own counters.
    CountedFrequency,
    /// Energy over the time it took.
    PowerFromEnergy,
    /// The two core clusters of a GB10 together.
    ClusterSum,
    /// The hottest of a GB10's core clusters.
    ClusterMaximum,
    /// The CPU packages and the GPUs together.
    TotalPower,
}

impl Remark {
    /// Its code in a snapshot document.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::DriverDefinedFrequency => "SCALING_CUR_FREQ_DRIVER_DEFINED",
            Self::CountedFrequency => "CPUINFO_AVG_FREQ_COUNTERS",
            Self::PowerFromEnergy => "FORMULA_ENERGY_DELTA",
            Self::ClusterSum => "FORMULA_GB10_CLUSTER_SUM",
            Self::ClusterMaximum => "FORMULA_GB10_CLUSTER_MAX",
            Self::TotalPower => "FORMULA_HOST_POWER_TOTAL",
        }
    }
}

/// Why there is no value. A missing value is never a zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    // Its source says so.
    Unsupported,
    PermissionDenied,
    TimedOut,
    Failed,
    /// The device or its file is gone.
    Removed,
    /// The sensor marks its own reading as wrong.
    SensorFault,
    /// The driver does not tell what its unit is (D-11).
    UnitUnverified,
    /// What was read is no such number.
    Invalid,
    // Nothing follows from what was read.
    /// The first of the two readings a rate needs.
    Warmup,
    /// The counter went backwards.
    CounterReset,
    /// The two readings are of one moment.
    IntervalNotPositive,
    /// The reading before is too old to tell the present.
    IntervalTooLong,
    /// Something it is worked out from has no value.
    NoInput,
    /// What it is worked out from is of different moments.
    InputsNotAligned,
    AvailableExceedsTotal,
    SwapFreeExceedsTotal,
    FreeExceedsTotal,
    ZeroCapacity,
    /// No I/O ended, so none took any time.
    NoCompletedIo,
    /// No clock tick passed.
    NoElapsedTicks,
    /// The driver tells no process's memory.
    NoProcessMemoryVisible,
}

impl Missing {
    /// Whether a source failed to give it, rather than a calculation.
    const fn read_code(self) -> Option<&'static str> {
        Some(match self {
            Self::Unsupported => "READ_UNSUPPORTED",
            Self::PermissionDenied => "READ_PERMISSION_DENIED",
            Self::TimedOut => "READ_TIMEOUT",
            Self::Failed => "READ_ERROR",
            Self::Removed => "SOURCE_REMOVED",
            Self::SensorFault => "DRIVER_FAULT",
            Self::UnitUnverified => "UNIT_UNVERIFIED",
            Self::Invalid => "INVALID_VALUE",
            _ => return None,
        })
    }

    /// Its codes in a snapshot document.
    #[must_use]
    pub fn codes(self) -> Vec<&'static str> {
        if let Some(code) = self.read_code() {
            return vec!["NO_ELIGIBLE_CANDIDATE", code];
        }
        vec![match self {
            Self::Warmup => "WARMUP",
            Self::CounterReset => "COUNTER_RESET",
            Self::IntervalNotPositive => "INTERVAL_NOT_POSITIVE",
            Self::IntervalTooLong => "INTERVAL_EXCEEDS_STALE_WINDOW",
            Self::InputsNotAligned => "INPUTS_NOT_ALIGNED",
            Self::AvailableExceedsTotal => "AVAILABLE_EXCEEDS_TOTAL",
            Self::SwapFreeExceedsTotal => "SWAP_FREE_EXCEEDS_TOTAL",
            Self::FreeExceedsTotal => "FREE_EXCEEDS_TOTAL",
            Self::ZeroCapacity => "ZERO_CAPACITY",
            Self::NoCompletedIo => "NO_COMPLETED_IO",
            Self::NoElapsedTicks => "NO_ELAPSED_TICKS",
            Self::NoProcessMemoryVisible => "NO_PROCESS_MEMORY_VISIBLE",
            _ => "MISSING_INPUT",
        }]
    }
}

/// A value, or why there is none.
pub type Answer = Result<Scalar, Missing>;

/// What a source gives in one reading.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sample {
    /// The value itself.
    Level(Scalar),
    /// A counter: the value is its growth in a second.
    Count(u64),
    /// Energy in microjoules, counted from zero again past `modulus`: the
    /// value is its growth in a second, in watts.
    Energy { counted: u64, modulus: u64 },
    /// Two counters: the value is the growth of the first for each one of
    /// the second. The time I/O took for each I/O that ended, or, as a
    /// percentage, the CPU's busy ticks of all its ticks.
    Share { part: u64, whole: u64 },
}

/// One place a series is read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: SourceId,
    pub series: Series,
    pub group: ReadGroup,
    /// Where several sources tell one series the lowest rank is shown, the
    /// next while that one gives nothing.
    pub rank: u8,
    pub quality: Quality,
    pub kind: SampleKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<Remark>,
}

impl Source {
    /// The one place `series` is read from, as it is measured there.
    #[must_use]
    pub fn new(id: impl Into<SourceId>, series: Series, group: ReadGroup) -> Self {
        Self {
            id: id.into(),
            series,
            group,
            rank: 0,
            quality: Quality::Verified,
            kind: SampleKind::Measured,
            remark: None,
        }
    }

    /// Its value follows from what is measured there.
    #[must_use]
    pub const fn derived(mut self) -> Self {
        self.kind = SampleKind::Derived;
        self
    }

    /// Nobody documents that it tells the series.
    #[must_use]
    pub const fn usable(mut self) -> Self {
        self.quality = Quality::Usable;
        self
    }

    #[must_use]
    pub const fn ranked(mut self, rank: u8) -> Self {
        self.rank = rank;
        self
    }

    #[must_use]
    pub const fn remarked(mut self, remark: Remark) -> Self {
        self.remark = Some(remark);
        self
    }
}

/// Something this host does not offer, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Absence {
    pub what: String,
    pub why: String,
}

/// Everything an adapter can read here.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub entities: Vec<Entity>,
    pub sources: Vec<Source>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent: Vec<Absence>,
}

impl Catalog {
    /// Nothing to read here, because of `why`.
    #[must_use]
    pub fn nothing(what: &str, why: impl Into<String>) -> Self {
        Self {
            absent: vec![Absence {
                what: what.to_owned(),
                why: why.into(),
            }],
            ..Self::default()
        }
    }

    /// Adds a source and returns its place, which its readings name.
    pub fn add(&mut self, source: Source) -> u32 {
        let place = u32::try_from(self.sources.len()).unwrap_or(u32::MAX);
        self.sources.push(source);
        place
    }
}

/// What one source gave.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// Its place in the adapter's catalog.
    pub source: u32,
    pub sample: Result<Sample, Missing>,
}

/// What sources gave at a moment between two readings. The charts and the
/// histories are drawn as fine as that; the value shown is of the whole time
/// between the two readings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    /// Boot clock.
    pub at_ns: u64,
    pub values: Vec<Reading>,
}

/// What a process's descendants, at any depth, use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DescendantFacts {
    /// Descendants running now.
    pub processes: u64,
    /// Clock ticks of the descendants running now and of those reaped since
    /// the process started, so the sum only grows while they stay in the
    /// tree. `None` while one's time is unknown: the next sum would count
    /// that one's whole time as new.
    pub cpu_ticks: Option<u64>,
    /// `None` while one's is unknown.
    pub rss_bytes: Option<u64>,
}

/// One process as the kernel lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessFacts {
    pub pid: Pid,
    /// Clock ticks after the boot.
    pub start_ticks: u64,
    /// What it is called: its script or module where it runs one.
    pub name: String,
    /// Its command line, cleaned and cut; empty when unknown.
    pub command: String,
    pub uid: Option<u32>,
    /// The state letter, `R` or `S`.
    pub state: Option<char>,
    pub cpu_ticks: u64,
    pub rss_bytes: Option<u64>,
    /// `None` where the parents are unknown.
    pub descendants: Option<DescendantFacts>,
}

/// What one process uses of one GPU.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuProcess {
    pub pid: Pid,
    pub usage: GpuUsageKind,
    /// `None` where the driver does not tell.
    pub memory_bytes: Option<u64>,
    /// Of the GPU's cores, its encoder and its decoder over the driver's
    /// last sample; `None` while it took none.
    pub utilization_percent: Option<f64>,
    pub encoder_percent: Option<f64>,
    pub decoder_percent: Option<f64>,
}

/// The processes one GPU's driver lists, each once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuProcessList {
    pub gpu: EntityId,
    pub processes: Result<Vec<GpuProcess>, Missing>,
}

/// One reading of one group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Readings {
    pub group: ReadGroup,
    /// When its counters were read, on the boot clock.
    pub at_ns: u64,
    /// The moments since the reading before that were looked at too, the
    /// oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Moment>,
    pub values: Vec<Reading>,
    /// With [`ReadGroup::Process`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<ProcessFacts>,
    /// With [`ReadGroup::GpuProcess`]: each GPU, also one without a process.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpu_lists: Vec<GpuProcessList>,
}

impl Readings {
    #[must_use]
    pub const fn new(group: ReadGroup, at_ns: u64) -> Self {
        Self {
            group,
            at_ns,
            earlier: Vec::new(),
            values: Vec::new(),
            processes: Vec::new(),
            gpu_lists: Vec::new(),
        }
    }

    /// What the source at the place `source` of the catalog gave.
    pub fn tell(&mut self, source: u32, sample: Result<Sample, Missing>) {
        self.values.push(Reading { source, sample });
    }

    /// The same for a value that is a level already.
    pub fn level(&mut self, source: u32, answer: Answer) {
        self.tell(source, answer.map(Sample::Level));
    }
}

/// Reads one interface of the host. It owns its files and its driver, and
/// changes nothing there.
pub trait Adapter: Send {
    /// What there is to read, when that differs from the last answer.
    fn discover(&mut self) -> Option<Catalog>;
    /// What the sources of `group` give now; of the processes only
    /// `processes`, the ones someone asks about.
    fn read(&mut self, group: ReadGroup, processes: &[Pid]) -> Readings;
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_group_belongs_to_one_live_adapter() {
        let live: Vec<ReadGroup> = AdapterId::LIVE
            .iter()
            .flat_map(|adapter| adapter.groups())
            .copied()
            .collect();
        let distinct: BTreeSet<ReadGroup> = live.iter().copied().collect();
        assert_eq!(live.len(), distinct.len());
        let replayed: BTreeSet<ReadGroup> = AdapterId::Replay.groups().iter().copied().collect();
        assert_eq!(replayed, distinct, "a replay can play every group");
    }

    #[test]
    fn a_short_interval_does_not_hurry_a_device() {
        assert_eq!(ReadGroup::Cpu.period_ms(100), 100);
        assert_eq!(ReadGroup::Gpu.period_ms(100), 1_000);
        assert_eq!(ReadGroup::Gpu.period_ms(2_000), 2_000);
        assert_eq!(ReadGroup::Capacity.period_ms(1_000), 5_000);
        assert_eq!(ReadGroup::Capacity.period_ms(10_000), 10_000);
        assert_eq!(ReadGroup::Cpu.stale_ns(7, 1_000), 3_000_000_007);
        assert_eq!(ReadGroup::Capacity.stale_ns(0, 1_000), 15_000_000_000);
    }

    #[test]
    fn a_document_says_who_failed() {
        assert_eq!(
            Missing::Unsupported.codes(),
            ["NO_ELIGIBLE_CANDIDATE", "READ_UNSUPPORTED"]
        );
        assert_eq!(Missing::NoCompletedIo.codes(), ["NO_COMPLETED_IO"]);
        assert_eq!(Missing::NoInput.codes(), ["MISSING_INPUT"]);
    }

    /// Readings cross the pipe of an adapter that runs in its own process.
    #[test]
    fn readings_survive_the_pipe() {
        let mut readings = Readings::new(ReadGroup::GpuProcess, 5);
        readings.earlier = vec![Moment {
            at_ns: 3,
            values: vec![Reading {
                source: 0,
                sample: Ok(Sample::Count(7)),
            }],
        }];
        readings.values = vec![
            Reading {
                source: 0,
                sample: Ok(Sample::Count(u64::MAX)),
            },
            Reading {
                source: 1,
                sample: Ok(Sample::Level(Scalar::Real(-0.5))),
            },
            Reading {
                source: 9,
                sample: Err(Missing::TimedOut),
            },
        ];
        readings.gpu_lists = vec![GpuProcessList {
            gpu: "gpu:GPU-1".into(),
            processes: Ok(vec![GpuProcess {
                pid: Pid::new(42).unwrap(),
                usage: GpuUsageKind::Compute,
                memory_bytes: Some(1 << 30),
                utilization_percent: Some(94.0),
                encoder_percent: None,
                decoder_percent: None,
            }]),
        }];
        let line = serde_json::to_string(&readings).unwrap();
        assert!(!line.contains("processes\":[]"), "{line}");
        assert_eq!(serde_json::from_str::<Readings>(&line).unwrap(), readings);
    }
}
