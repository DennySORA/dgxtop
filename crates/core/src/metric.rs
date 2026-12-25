//! Every metric dgxtop knows, its unit and its label, and the number a
//! source gives for it.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::num::ToF64Lossy;

/// A number: whole where it counts something, bytes or errors, so a
/// document writes it without a point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    Whole(u64),
    Real(f64),
}

impl Scalar {
    /// `value` where it is a number a chart and a JSON document can hold.
    #[must_use]
    pub const fn real(value: f64) -> Option<Self> {
        if value.is_finite() {
            Some(Self::Real(value))
        } else {
            None
        }
    }

    /// The exact count; `None` for a real number.
    #[must_use]
    pub const fn whole(self) -> Option<u64> {
        match self {
            Self::Whole(value) => Some(value),
            Self::Real(_) => None,
        }
    }

    /// A whole number above 2^53 loses its last digits, which no display
    /// shows.
    #[must_use]
    pub fn to_f64_lossy(self) -> f64 {
        match self {
            Self::Whole(value) => value.to_f64_lossy(),
            Self::Real(value) => value,
        }
    }
}

/// The unit of a metric. Adapters convert to it as they read, so nothing
/// past them knows what a driver counts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Unit {
    #[serde(rename = "degC")]
    DegC,
    #[serde(rename = "watts")]
    Watts,
    #[serde(rename = "bytes")]
    Bytes,
    #[serde(rename = "bytes_per_second")]
    BytesPerSecond,
    #[serde(rename = "percent")]
    Percent,
    #[serde(rename = "MHz")]
    MHz,
    #[serde(rename = "count")]
    Count,
    #[serde(rename = "count_per_second")]
    CountPerSecond,
    #[serde(rename = "milliseconds")]
    Milliseconds,
    #[serde(rename = "joules")]
    Joules,
}

impl Unit {
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::DegC => "°C",
            Self::Watts => "W",
            Self::Bytes => "B",
            Self::BytesPerSecond => "B/s",
            Self::Percent => "%",
            Self::MHz => "MHz",
            Self::Count => "",
            Self::CountPerSecond => "/s",
            Self::Milliseconds => "ms",
            Self::Joules => "J",
        }
    }
}

/// What the table below says of one metric.
struct Facts {
    id: &'static str,
    unit: Unit,
    label: &'static str,
}

macro_rules! metrics {
    ($($(#[doc = $doc:literal])* $name:ident = $id:literal, $unit:ident, $label:literal;)+) => {
        /// Everything a source can tell, by name.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Metric {
            $($(#[doc = $doc])* $name,)+
        }

        impl Metric {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];

            const fn facts(self) -> Facts {
                match self {
                    $(Self::$name => Facts {
                        id: $id,
                        unit: Unit::$unit,
                        label: $label,
                    },)+
                }
            }

            /// The metric a stored history, a document or a replay names.
            #[must_use]
            pub fn from_id(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Self::$name),)+
                    _ => None,
                }
            }
        }
    };
}

metrics! {
    CpuUtilizationTotal = "cpu.utilization.total", Percent, "CPU total";
    CpuUtilizationUser = "cpu.utilization.user", Percent, "CPU user";
    CpuUtilizationSystem = "cpu.utilization.system", Percent, "CPU system";
    CpuUtilizationIowait = "cpu.utilization.iowait", Percent, "CPU iowait";
    CpuUtilizationSteal = "cpu.utilization.steal", Percent, "CPU steal";
    CpuFrequencyCurrent = "cpu.frequency.current", MHz, "CPU frequency";
    CpuFrequencyMaximum = "cpu.frequency.maximum", MHz, "CPU max frequency";
    /// The highest frequency the cpufreq policy lets a CPU run at now (`scaling_max_freq`,
    /// D-136): the hardware maximum unless the user, the firmware or a thermal daemon lowered
    /// it.
    CpuFrequencyLimit = "cpu.frequency.limit", MHz, "CPU frequency limit";
    CpuTemperaturePackage = "cpu.temperature.package", DegC, "CPU package temperature";
    CpuTemperatureCore = "cpu.temperature.core", DegC, "CPU core temperature";
    /// A sensor of a group of a package's cores, scope `cluster:<name>` (D-68).
    CpuTemperatureCluster = "cpu.temperature.cluster", DegC, "CPU cluster temperature";

    SocTemperature = "soc.temperature", DegC, "SoC temperature";

    CpuPowerPackage = "cpu.power.package", Watts, "CPU package power";
    CpuPowerPlatform = "cpu.power.platform", Watts, "Platform power";

    /// What the CPU packages and every GPU draw together (D-106), only while each of
    /// them reports. Not the power at the wall socket: fans, drives, memory
    /// and the supply's loss are not in it.
    HostPowerTotal = "host.power.total", Watts, "CPU + GPU power";

    CpuLoad1m = "cpu.load.1m", Count, "Load 1m";
    CpuLoad5m = "cpu.load.5m", Count, "Load 5m";
    CpuLoad15m = "cpu.load.15m", Count, "Load 15m";
    CpuTasksRunning = "cpu.tasks.running", Count, "Tasks running";
    CpuTasksTotal = "cpu.tasks.total", Count, "Tasks total";
    /// What a group of a package's cores draws, scope `cluster:p` or `cluster:e` (GB10); a
    /// package without a sensor of its own draws the two together.
    CpuPowerCluster = "cpu.power.cluster", Watts, "CPU cluster power";

    MemoryTotal = "memory.total", Bytes, "RAM total";
    MemoryAvailable = "memory.available", Bytes, "RAM available";
    MemoryUsed = "memory.used", Bytes, "RAM used";
    MemoryBuffers = "memory.buffers", Bytes, "Buffers";
    MemoryCached = "memory.cached", Bytes, "Cached";
    MemorySwapTotal = "memory.swap_total", Bytes, "Swap total";
    MemorySwapUsed = "memory.swap_used", Bytes, "Swap used";
    /// What is read back from swap and written out to it each second (D-135), from the kernel's
    /// page counters.
    MemorySwapInBps = "memory.swap_in.bytes_per_second", BytesPerSecond, "Swap in";
    MemorySwapOutBps = "memory.swap_out.bytes_per_second", BytesPerSecond, "Swap out";
    /// Processes the kernel's OOM killer killed since boot (D-135).
    MemoryOomKills = "memory.oom_kills", Count, "OOM kills";

    CpuPressureSomeAvg10 = "cpu.pressure.some.avg10", Percent, "CPU pressure 10 s";
    CpuPressureSomeAvg60 = "cpu.pressure.some.avg60", Percent, "CPU pressure 60 s";
    CpuPressureSomeAvg300 = "cpu.pressure.some.avg300", Percent, "CPU pressure 300 s";

    MemoryPressureSomeAvg10 = "memory.pressure.some.avg10", Percent, "Memory pressure 10 s";
    MemoryPressureSomeAvg60 = "memory.pressure.some.avg60", Percent, "Memory pressure 60 s";
    MemoryPressureSomeAvg300 = "memory.pressure.some.avg300", Percent, "Memory pressure 300 s";
    MemoryPressureFullAvg10 = "memory.pressure.full.avg10", Percent, "Memory full pressure 10 s";
    MemoryPressureFullAvg60 = "memory.pressure.full.avg60", Percent, "Memory full pressure 60 s";
    MemoryPressureFullAvg300 = "memory.pressure.full.avg300", Percent, "Memory full pressure 300 s";

    IoPressureSomeAvg10 = "io.pressure.some.avg10", Percent, "I/O pressure 10 s";
    IoPressureSomeAvg60 = "io.pressure.some.avg60", Percent, "I/O pressure 60 s";
    IoPressureSomeAvg300 = "io.pressure.some.avg300", Percent, "I/O pressure 300 s";
    IoPressureFullAvg10 = "io.pressure.full.avg10", Percent, "I/O full pressure 10 s";
    IoPressureFullAvg60 = "io.pressure.full.avg60", Percent, "I/O full pressure 60 s";
    IoPressureFullAvg300 = "io.pressure.full.avg300", Percent, "I/O full pressure 300 s";

    GpuUtilizationCompute = "gpu.utilization.compute", Percent, "GPU compute";
    GpuUtilizationMemoryBusy = "gpu.utilization.memory_busy", Percent, "GPU memory busy";
    GpuTemperature = "gpu.temperature", DegC, "GPU temperature";
    GpuPowerDraw = "gpu.power.draw", Watts, "GPU power";
    GpuPowerLimit = "gpu.power.limit", Watts, "GPU power limit";
    GpuClockGraphics = "gpu.clock.graphics", MHz, "Graphics clock";
    GpuClockMemory = "gpu.clock.memory", MHz, "Memory clock";
    GpuClockSm = "gpu.clock.sm", MHz, "SM clock";
    GpuClockVideo = "gpu.clock.video", MHz, "Video clock";
    /// Scope names the clock domain (`graphics`, `memory`, `sm`, `video`).
    GpuClockMaximum = "gpu.clock.maximum", MHz, "Max clock";
    GpuFanSpeed = "gpu.fan.speed", Percent, "Fan";
    GpuMemoryFbUsed = "gpu.memory.framebuffer.used", Bytes, "Framebuffer used";
    GpuMemoryFbFree = "gpu.memory.framebuffer.free", Bytes, "Framebuffer free";
    GpuMemoryFbTotal = "gpu.memory.framebuffer.total", Bytes, "Framebuffer total";
    GpuMemoryFbReserved = "gpu.memory.framebuffer.reserved", Bytes, "Framebuffer reserved";
    GpuMemoryProcessAllocated = "gpu.memory.process_allocated", Bytes, "Process allocations";
    GpuPcieTx = "gpu.pcie.tx", BytesPerSecond, "PCIe TX";
    GpuPcieRx = "gpu.pcie.rx", BytesPerSecond, "PCIe RX";
    /// The same as the driver counts it, in a "KB/s" whose size it does not tell (D-11, D-55):
    /// shown as its own figure, never converted.
    GpuPcieTxDriver = "gpu.pcie.tx.driver", CountPerSecond, "PCIe TX, driver KB/s";
    GpuPcieRxDriver = "gpu.pcie.rx.driver", CountPerSecond, "PCIe RX, driver KB/s";
    GpuEnergyTotal = "gpu.energy.total", Joules, "GPU energy";
    GpuEccCorrected = "gpu.ecc.corrected", Count, "ECC corrected";
    GpuEccUncorrected = "gpu.ecc.uncorrected", Count, "ECC uncorrected";
    GpuRetiredPagesSingle = "gpu.retired_pages.single", Count, "Retired pages (SBE)";
    GpuRetiredPagesDouble = "gpu.retired_pages.double", Count, "Retired pages (DBE)";
    GpuEncoderUtilization = "gpu.encoder.utilization", Percent, "Encoder";
    GpuDecoderUtilization = "gpu.decoder.utilization", Percent, "Decoder";
    GpuNvlinkActive = "gpu.nvlink.active", Count, "NVLink active links";
    /// Performance state, 0 (maximum performance) to 15 (minimum).
    GpuPerformanceState = "gpu.performance_state", Count, "GPU performance state";
    /// Why the clocks are held below their target, as the bits of
    /// [`crate::gpu_state::THROTTLE_REASONS`].
    GpuThrottleReasons = "gpu.throttle_reasons", Count, "GPU clock limits";
    /// Scope names the threshold (`slowdown`, `shutdown`, `max_operating`, `target`).
    GpuTemperatureThreshold = "gpu.temperature.threshold", DegC, "GPU temperature threshold";
    GpuPcieLinkGeneration = "gpu.pcie.link.generation", Count, "PCIe link generation";
    GpuPcieLinkWidth = "gpu.pcie.link.width", Count, "PCIe link width";
    /// Scope names the link attribute (`generation`, `width`).
    GpuPcieLinkMaximum = "gpu.pcie.link.maximum", Count, "PCIe link maximum";
    GpuCores = "gpu.cores", Count, "CUDA cores";
    /// Width of the device-memory bus in bits.
    GpuMemoryBusWidth = "gpu.memory.bus_width", Count, "Memory bus width";
    GpuMemoryBar1Total = "gpu.memory.bar1.total", Bytes, "BAR1 size";
    GpuMemoryBar1Used = "gpu.memory.bar1.used", Bytes, "BAR1 used";
    GpuPowerLimitDefault = "gpu.power.limit.default", Watts, "Default power limit";
    GpuPowerLimitMinimum = "gpu.power.limit.minimum", Watts, "Minimum power limit";
    GpuPowerLimitMaximum = "gpu.power.limit.maximum", Watts, "Maximum power limit";
    /// The limit set for the GPU, which other limiters may lower to the enforced one (D-54).
    GpuPowerLimitRequested = "gpu.power.limit.requested", Watts, "Requested power limit";
    /// The driver's instantaneous power reading; `gpu.power.draw` is a one-second average on
    /// Ampere and newer GPUs (D-54).
    GpuPowerInstant = "gpu.power.instant", Watts, "GPU instant power";
    GpuEncoderSessions = "gpu.encoder.sessions", Count, "Encoder sessions";
    GpuEncoderFps = "gpu.encoder.fps", CountPerSecond, "Encoder frame rate";
    GpuEncoderLatency = "gpu.encoder.latency", Milliseconds, "Encoder latency";
    /// `PCIe` link-level retransmissions since the GPU was reset.
    GpuPcieReplays = "gpu.pcie.replays", Count, "PCIe replays";
    /// Time the clocks were held back since the driver loaded; scope names the cause (`power`,
    /// `thermal`, `sync_boost`, `board_limit`, `reliability`).
    GpuThrottleTime = "gpu.throttle.time", Milliseconds, "Clock throttle time";

    DiskReadBps = "disk.read.bytes_per_second", BytesPerSecond, "Disk read";
    DiskWriteBps = "disk.write.bytes_per_second", BytesPerSecond, "Disk write";
    DiskReadIops = "disk.read.iops", CountPerSecond, "Read IOPS";
    DiskWriteIops = "disk.write.iops", CountPerSecond, "Write IOPS";
    DiskAwait = "disk.await", Milliseconds, "Await";
    /// A drive's own temperature (`NVMe` `Composite`, SATA/SAS `drivetemp`) on each block
    /// device of the drive, scope `device` (D-92).
    DiskTemperature = "disk.temperature", DegC, "Drive temperature";

    FsTotal = "filesystem.total", Bytes, "FS total";
    FsUsed = "filesystem.used", Bytes, "FS used";
    FsFree = "filesystem.free", Bytes, "FS free";
    FsAvailable = "filesystem.available", Bytes, "FS available";
    FsUsePercent = "filesystem.use_percent", Percent, "FS use%";

    NetRxBps = "network.rx.bytes_per_second", BytesPerSecond, "RX";
    NetTxBps = "network.tx.bytes_per_second", BytesPerSecond, "TX";
    NetRxPackets = "network.rx.packets", Count, "RX packets";
    NetTxPackets = "network.tx.packets", Count, "TX packets";
    NetRxErrors = "network.rx.errors", Count, "RX errors";
    NetTxErrors = "network.tx.errors", Count, "TX errors";
    NetRxDrops = "network.rx.drops", Count, "RX drops";
    NetTxDrops = "network.tx.drops", Count, "TX drops";
}

impl Metric {
    /// Its name in the history and in documents.
    #[must_use]
    pub const fn id(self) -> &'static str {
        self.facts().id
    }

    #[must_use]
    pub const fn unit(self) -> Unit {
        self.facts().unit
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        self.facts().label
    }
}

impl fmt::Display for Metric {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.id())
    }
}

impl Serialize for Metric {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for Metric {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ById;

        impl Visitor<'_> for ById {
            type Value = Metric;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("the id of a metric")
            }

            fn visit_str<E: de::Error>(self, id: &str) -> Result<Metric, E> {
                Metric::from_id(id).ok_or_else(|| E::custom(format_args!("no metric {id:?}")))
            }
        }

        deserializer.deserialize_str(ById)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_metric_is_found_by_its_id() {
        let ids: BTreeSet<&str> = Metric::ALL.iter().map(|metric| metric.id()).collect();
        assert_eq!(ids.len(), Metric::ALL.len(), "an id is written twice");
        for metric in Metric::ALL {
            assert_eq!(Metric::from_id(metric.id()), Some(*metric));
            let json = serde_json::to_string(metric).unwrap();
            assert_eq!(serde_json::from_str::<Metric>(&json).unwrap(), *metric);
        }
        assert_eq!(Metric::from_id("cpu.utilisation"), None);
        assert!(serde_json::from_str::<Metric>("\"nothing\"").is_err());
    }

    /// A counter crosses a process boundary as the number it is.
    #[test]
    fn a_count_stays_exact_and_a_level_stays_real() {
        for scalar in [
            Scalar::Whole(u64::MAX),
            Scalar::Whole(0),
            Scalar::Real(34.0),
            Scalar::Real(-12.5),
        ] {
            let json = serde_json::to_string(&scalar).unwrap();
            assert_eq!(serde_json::from_str::<Scalar>(&json).unwrap(), scalar);
        }
        assert_eq!(Scalar::real(f64::NAN), None);
        assert_eq!(Scalar::real(f64::INFINITY), None);
        assert_eq!(Scalar::Whole(7).whole(), Some(7));
        assert_eq!(Scalar::Real(7.0).whole(), None);
    }
}
