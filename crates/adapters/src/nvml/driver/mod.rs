//! The driver's library. Only this, [`super::gpm`] and [`super::errors`]
//! know its types.
//!
//! A handle of a GPU borrows the library, so each reading looks its GPU up:
//! by its place in the driver's list and then whether it is still the one
//! with that UUID, which together take a few microseconds.

pub(super) mod power;

use std::cell::{Cell, OnceCell};
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::attributes;
use dgxtop_core::gpu_state::{GpuLink, GpuPeer, PeerAccess, format_peers};
use dgxtop_core::reading::Missing;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{
    Brand, Clock, ComputeMode, EccCounter, MemoryError, P2pCapabilitiesIndex, P2pStatus,
    PcieUtilCounter, PerformanceState, Sampling, TemperatureSensor, TemperatureThreshold,
    TopologyLevel,
};
use nvml_wrapper::enums::device::{DeviceArchitecture, SampleValue, UsedGpuMemory};
use nvml_wrapper::error::{Bits, NvmlError};
use nvml_wrapper::struct_wrappers::device::{MemoryInfo, ProcessInfo};
use nvml_wrapper::structs::device::FieldId;
use nvml_wrapper::sys_exports::field_id as field;
use nvml_wrapper::{Device, Nvml, cuda_driver_version_major, cuda_driver_version_minor};

use super::activity::Means;
use super::busy::{Part, Worked};
use super::errors::{Errors, Trouble};
use super::gpm::{self, Gpm};
use super::processes::{Listed, Sampled};

const MAX_GPUS: u32 = 64;
const MAX_NVLINKS: u32 = 18;
/// The peers a GPU's attribute has room for.
const MAX_PEERS: usize = 16;
/// Of 64 bits each: 1,024 CPUs and 128 NUMA nodes.
const CPU_MASK_WORDS: usize = 16;
const NUMA_MASK_WORDS: usize = 2;
const BY_NUMA_NODE: u32 = 0;
const BYTES_PER_MEGABYTE: u64 = 1_000_000;
pub(super) const NO_GPU: &str = "the NVIDIA driver finds no GPU";

// The parts of the answers that have several, in the order of their
// channels.
const CLOCKS: [Clock; 4] = [Clock::Graphics, Clock::Memory, Clock::SM, Clock::Video];
const THRESHOLDS: [TemperatureThreshold; 4] = [
    TemperatureThreshold::Slowdown,
    TemperatureThreshold::Shutdown,
    TemperatureThreshold::GpuMax,
    TemperatureThreshold::AcousticCurr,
];
const ECC_ERRORS: [(MemoryError, EccCounter); 4] = [
    (MemoryError::Corrected, EccCounter::Volatile),
    (MemoryError::Corrected, EccCounter::Aggregate),
    (MemoryError::Uncorrected, EccCounter::Volatile),
    (MemoryError::Uncorrected, EccCounter::Aggregate),
];
const POWER: [u32; 2] = [
    field::NVML_FI_DEV_POWER_AVERAGE,
    field::NVML_FI_DEV_POWER_INSTANT,
];
const POWER_LIMITS: [u32; 5] = [
    field::NVML_FI_DEV_POWER_CURRENT_LIMIT,
    field::NVML_FI_DEV_POWER_DEFAULT_LIMIT,
    field::NVML_FI_DEV_POWER_MIN_LIMIT,
    field::NVML_FI_DEV_POWER_MAX_LIMIT,
    field::NVML_FI_DEV_POWER_REQUESTED_LIMIT,
];
const RETIRED_PAGES: [u32; 2] = [
    field::NVML_FI_DEV_RETIRED_SBE,
    field::NVML_FI_DEV_RETIRED_DBE,
];
/// The numbers the vendor gives them today, which are not the crate's.
const HARDWARE_THERMAL: u32 = 270;
const POWER_BRAKE: u32 = 271;
const COUNTERS: [u32; 13] = [
    field::NVML_FI_DEV_TOTAL_ENERGY_CONSUMPTION,
    field::NVML_FI_DEV_PERF_POLICY_POWER,
    field::NVML_FI_DEV_PERF_POLICY_THERMAL,
    field::NVML_FI_DEV_PERF_POLICY_SYNC_BOOST,
    field::NVML_FI_DEV_PERF_POLICY_BOARD_LIMIT,
    field::NVML_FI_DEV_PERF_POLICY_RELIABILITY,
    HARDWARE_THERMAL,
    POWER_BRAKE,
    field::NVML_FI_DEV_PCIE_REPLAY_COUNTER,
    field::NVML_FI_DEV_PCIE_L0_TO_RECOVERY_COUNTER,
    field::NVML_FI_DEV_PCIE_COUNT_CORRECTABLE_ERRORS,
    field::NVML_FI_DEV_PCIE_COUNT_NON_FATAL_ERROR,
    field::NVML_FI_DEV_PCIE_COUNT_FATAL_ERROR,
];
/// The links to the CPU in one package with it, and what one of them moves.
const C2C_LINKS: [u32; 2] = [
    field::NVML_FI_DEV_C2C_LINK_COUNT,
    field::NVML_FI_DEV_C2C_LINK_GET_MAX_BW,
];

/// A value in the driver's own unit.
pub(super) type Raw = Result<u64, Missing>;

/// A GPU by its place in the driver's list, which can change, and by its
/// name for good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Gpu {
    pub(super) index: u32,
    pub(super) uuid: String,
}

/// What a GPU is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Description {
    pub(super) name: String,
    pub(super) fans: u32,
    /// Its chip lets its own counters be read.
    pub(super) has_activity: bool,
    pub(super) attributes: Vec<(&'static str, String)>,
}

/// One call to the driver, or those that belong together, with the values
/// it answers at once. They are listed in the order of their channels in
/// [`super::questions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Call {
    Utilization,
    Temperature,
    Power,
    PowerSamples,
    PerformanceState,
    ThrottleReasons,
    Clocks,
    Memory,
    Encoder,
    Decoder,
    Fan(u32),
    FanTurns(u32),
    PowerLimits,
    MaximumClocks,
    Thresholds,
    PcieLink,
    Cores,
    BusWidth,
    Bar1,
    EncoderSessions,
    EccErrors,
    RetiredPages,
    Nvlinks,
    Counters,
    PcieThroughput,
}

/// What the adapter needs of the driver, so that its tests need none.
pub(super) trait Driver: Send {
    fn gpus(&self) -> Result<Vec<Gpu>, Missing>;
    /// What `gpu` is and how it reaches the others among `gpus`.
    fn describe(&self, gpu: &Gpu, gpus: &[Gpu]) -> Result<Description, Missing>;
    /// The answers to each of `calls`, or why the GPU answers none.
    fn ask(&self, gpu: &Gpu, calls: &[Call]) -> Result<Vec<Vec<Raw>>, Missing>;
    /// What the chip's own counters say of the time since this was asked
    /// before; nothing the first time.
    fn activity(&self, gpu: &Gpu) -> Result<Option<Means>, Missing>;
    /// What the driver sampled of `part` after `since_us`, on its own clock.
    fn worked(&self, gpu: &Gpu, part: Part, since_us: u64) -> Result<Vec<Worked>, Missing>;
    fn compute_processes(&self, gpu: &Gpu) -> Result<Vec<Listed>, Missing>;
    fn graphics_processes(&self, gpu: &Gpu) -> Result<Vec<Listed>, Missing>;
    /// What the driver sampled of the processes after `since_us`, on its own
    /// clock.
    fn samples(&self, gpu: &Gpu, since_us: u64) -> Result<Vec<Sampled>, Missing>;
    /// What went wrong with `gpu`, also when it is gone since; `None` where
    /// the driver does not tell.
    fn trouble(&self, gpu: &Gpu) -> Option<Trouble>;
    /// Whether the driver went away or was replaced: nothing answers until
    /// it is opened again.
    fn is_lost(&self) -> bool;
}

/// Loads the library the system has, which finds the driver.
pub(super) fn open(clock: &Arc<dyn TimeProvider>) -> Result<Box<dyn Driver>, String> {
    Ok(Box::new(open_library(clock)?))
}

fn open_library(clock: &Arc<dyn TimeProvider>) -> Result<Library, String> {
    let nvml = Nvml::init().map_err(|error| why_not_open(&error))?;
    Ok(Library {
        clock: Arc::clone(clock),
        errors: OnceCell::new(),
        gpm: OnceCell::new(),
        nvml: Arc::new(nvml),
        is_lost: Cell::new(false),
    })
}

fn why_not_open(error: &NvmlError) -> String {
    match error {
        NvmlError::LibloadingError(_)
        | NvmlError::LibraryNotFound
        | NvmlError::DriverNotLoaded
        | NvmlError::FailedToLoadSymbol(_)
        | NvmlError::FunctionNotFound => "there is no NVIDIA driver".to_owned(),
        NvmlError::NoPermission => "the NVIDIA driver refuses this user".to_owned(),
        NvmlError::NotFound => NO_GPU.to_owned(),
        other => format!("the NVIDIA driver does not start: {other}"),
    }
}

/// Why there is no value; `None` where the whole driver is gone.
const fn why(error: &NvmlError) -> Option<Missing> {
    Some(match error {
        // A function that an older library does not have is something it
        // cannot do, and no failure.
        NvmlError::NotSupported
        | NvmlError::FunctionNotFound
        | NvmlError::FailedToLoadSymbol(_) => Missing::Unsupported,
        NvmlError::NoPermission => Missing::PermissionDenied,
        NvmlError::Timeout => Missing::TimedOut,
        NvmlError::GpuLost | NvmlError::ResetRequired => Missing::Removed,
        NvmlError::Uninitialized | NvmlError::DriverNotLoaded | NvmlError::LibRmVersionMismatch => {
            return None;
        }
        _ => Missing::Failed,
    })
}

/// The handle of `gpu`, or that it is lost: it may have left its place to
/// another one.
pub(super) fn device<'nvml>(nvml: &'nvml Nvml, gpu: &Gpu) -> Result<Device<'nvml>, NvmlError> {
    let device = match nvml.device_by_index(gpu.index) {
        Err(NvmlError::NotFound | NvmlError::InvalidArg) => Err(NvmlError::GpuLost),
        answer => answer,
    }?;
    if device.uuid()? == gpu.uuid {
        Ok(device)
    } else {
        Err(NvmlError::GpuLost)
    }
}

/// How far back the samples of the power count: more than from one reading
/// to the next, so none is missed.
const POWER_WINDOW_US: u64 = 2_500_000;
/// Within this a rise is one jump.
const JUMP_US: u64 = 100_000;

/// The highest of the latest `samples`, by their time in µs, and their
/// largest rise within [`JUMP_US`].
fn power_swing(mut samples: Vec<(u64, u64)>) -> Option<[u64; 2]> {
    samples.sort_unstable();
    let newest_us = samples.last()?.0;
    let from_us = newest_us.saturating_sub(POWER_WINDOW_US);
    samples.retain(|(at_us, _)| *at_us >= from_us);
    let peak = samples.iter().map(|(_, watts)| *watts).max()?;
    let rises = samples
        .iter()
        .enumerate()
        .flat_map(|(place, (at_us, watts))| {
            let after = samples.iter().skip(place + 1);
            after
                .take_while(move |(later_us, _)| later_us - at_us <= JUMP_US)
                .map(move |(_, later)| later.saturating_sub(*watts))
        });
    Some([peak, rises.max().unwrap_or(0)])
}

struct Library {
    clock: Arc<dyn TimeProvider>,
    /// Each since the first question to it; `None` where it does not start.
    errors: OnceCell<Option<Errors>>,
    gpm: OnceCell<Option<Gpm>>,
    nvml: Arc<Nvml>,
    is_lost: Cell<bool>,
}

impl Library {
    fn missing(&self, error: &NvmlError) -> Missing {
        why(error).unwrap_or_else(|| {
            self.is_lost.set(true);
            Missing::Failed
        })
    }

    fn told<T>(&self, answer: Result<T, NvmlError>) -> Result<T, Missing> {
        answer.map_err(|error| self.missing(&error))
    }

    fn device(&self, gpu: &Gpu) -> Result<Device<'_>, Missing> {
        self.told(device(&self.nvml, gpu))
    }

    fn one(&self, answer: Result<impl Into<u64>, NvmlError>) -> Raw {
        self.told(answer).map(Into::into)
    }

    /// The `N` values of one answer.
    fn each<T, const N: usize>(
        &self,
        answer: Result<T, NvmlError>,
        values: impl FnOnce(T) -> [u64; N],
    ) -> Vec<Raw> {
        match self.told(answer) {
            Ok(answer) => values(answer).map(Ok).to_vec(),
            Err(why) => vec![Err(why); N],
        }
    }

    /// The fields' values in one call: each has an error of its own.
    fn fields<const N: usize>(&self, device: &Device<'_>, fields: [u32; N]) -> Vec<Raw> {
        let samples = match self.told(device.field_values_for(&fields.map(FieldId))) {
            Ok(samples) => samples,
            Err(why) => return vec![Err(why); N],
        };
        let values = samples
            .into_iter()
            .map(|sample| match sample.and_then(|it| it.value) {
                Ok(SampleValue::U32(value)) => Ok(value.into()),
                Ok(SampleValue::U64(value)) => Ok(value),
                Ok(SampleValue::I64(_) | SampleValue::F64(_)) => Err(Missing::Invalid),
                // What an older library says of a field it does not know.
                Err(NvmlError::InvalidArg) => Err(Missing::Unsupported),
                Err(error) => Err(self.missing(&error)),
            });
        values.collect()
    }

    /// The driver gives power in milliwatts on its own microsecond clock.
    fn power_points(
        &self,
        device: &Device<'_>,
        since_us: Option<u64>,
    ) -> Result<Vec<(u64, u64)>, Missing> {
        let samples = match device.samples(Sampling::Power, since_us) {
            Err(NvmlError::NotFound) if since_us.is_some() => return Ok(Vec::new()),
            answer => self.told(answer)?,
        };
        let samples = samples.into_iter().filter_map(|sample| match sample.value {
            SampleValue::U32(milliwatts) => Some((sample.timestamp, milliwatts.into())),
            _ => None,
        });
        Ok(samples.collect())
    }

    /// The highest and the largest rise among the driver's own samples of
    /// the power.
    fn power_samples(&self, device: &Device<'_>) -> Vec<Raw> {
        let samples = match self.power_points(device, None) {
            Ok(samples) => samples,
            Err(why) => return vec![Err(why); 2],
        };
        power_swing(samples).map_or_else(
            || vec![Err(Missing::Unsupported); 2],
            |swing| swing.map(Ok).to_vec(),
        )
    }

    fn answer(&self, device: &Device<'_>, call: Call) -> Vec<Raw> {
        match call {
            Call::Utilization => self.each(device.utilization_rates(), |rates| {
                [rates.gpu.into(), rates.memory.into()]
            }),
            Call::Temperature => vec![self.one(device.temperature(TemperatureSensor::Gpu))],
            Call::Power => {
                let mut power = self.fields(device, POWER);
                // Before Ampere only the call tells it, which takes a
                // hundred times as long.
                if let Some(draw @ Err(Missing::Unsupported)) = power.first_mut() {
                    *draw = self.one(device.power_usage());
                }
                power
            }
            Call::PowerSamples => self.power_samples(device),
            Call::PerformanceState => {
                let state = self.told(device.performance_state());
                vec![state.and_then(performance_state)]
            }
            Call::ThrottleReasons => {
                let reasons = every_reason(device.current_throttle_reasons_strict());
                vec![self.told(reasons)]
            }
            Call::Clocks => CLOCKS.map(|it| self.one(device.clock_info(it))).into(),
            Call::MaximumClocks => CLOCKS.map(|it| self.one(device.max_clock_info(it))).into(),
            Call::Memory => framebuffer(self.told(device.memory_info())),
            Call::Encoder => vec![self.one(device.encoder_utilization().map(|it| it.utilization))],
            Call::Decoder => vec![self.one(device.decoder_utilization().map(|it| it.utilization))],
            Call::Fan(fan) => vec![self.one(device.fan_speed(fan))],
            Call::FanTurns(fan) => vec![self.one(device.fan_speed_rpm(fan))],
            Call::PowerLimits => self.fields(device, POWER_LIMITS),
            Call::Thresholds => THRESHOLDS
                .map(|it| self.one(device.temperature_threshold(it)))
                .into(),
            Call::PcieLink => vec![
                self.one(device.current_pcie_link_gen()),
                self.one(device.current_pcie_link_width()),
                self.one(device.max_pcie_link_gen()),
                self.one(device.max_pcie_link_width()),
            ],
            Call::Cores => vec![self.one(device.num_cores())],
            Call::BusWidth => vec![unless_zero(self.one(device.memory_bus_width()))],
            Call::Bar1 => self.each(device.bar1_memory_info(), |bar1| [bar1.total, bar1.used]),
            Call::EncoderSessions => self.each(device.encoder_stats(), |stats| {
                [
                    stats.session_count,
                    stats.average_fps,
                    stats.average_latency,
                ]
                .map(u64::from)
            }),
            // The fields for these say 0 of a GPU that counts none.
            Call::EccErrors => ECC_ERRORS
                .map(|(error, since)| self.one(device.total_ecc_errors(error, since)))
                .into(),
            Call::RetiredPages => self.fields(device, RETIRED_PAGES),
            Call::Nvlinks => vec![self.active_nvlinks(device)],
            Call::Counters => self.fields(device, COUNTERS),
            Call::PcieThroughput => {
                let sent = self.one(device.pcie_throughput(PcieUtilCounter::Send));
                let received = self.one(device.pcie_throughput(PcieUtilCounter::Receive));
                vec![sent, received, sent, received]
            }
        }
    }

    /// The first link says whether the GPU has any; the list ends at the
    /// first it does not have.
    fn active_nvlinks(&self, device: &Device<'_>) -> Raw {
        let is_active = |link| self.told(device.link_wrapper_for(link).is_active());
        let first = is_active(0)?;
        let others = (1..MAX_NVLINKS).map_while(|link| is_active(link).ok());
        Ok(u64::from(first) + others.map(u64::from).sum::<u64>())
    }

    /// How `gpu` reaches the others among `gpus`.
    fn peers(&self, gpu: &Gpu, device: &Device<'_>, gpus: &[Gpu]) -> Vec<GpuPeer> {
        let others = gpus.iter().filter(|other| *other != gpu);
        let peers = others.take(MAX_PEERS).map(|peer| {
            let other = self.device(peer).ok();
            let may = |access| {
                let status = device.p2p_status(other.as_ref()?, access).ok()?;
                Some(status == P2pStatus::Ok)
            };
            let read = may(P2pCapabilitiesIndex::Read);
            let write = may(P2pCapabilitiesIndex::Write);
            GpuPeer {
                index: peer.index,
                access: read
                    .zip(write)
                    .map(|(read, write)| PeerAccess { read, write }),
                link: other
                    .and_then(|other| device.topology_common_ancestor(other).ok())
                    .map(link),
            }
        });
        peers.collect()
    }
}

impl Driver for Library {
    fn gpus(&self) -> Result<Vec<Gpu>, Missing> {
        let count = self.told(self.nvml.device_count())?;
        let mut gpus: Vec<Gpu> = Vec::new();
        for index in 0..count.min(MAX_GPUS) {
            // One that fell off the bus answers nothing, not even its UUID.
            let device = self.told(self.nvml.device_by_index(index));
            let Ok(uuid) = device.and_then(|device| self.told(device.uuid())) else {
                continue;
            };
            if is_part_of_an_id(&uuid) && gpus.iter().all(|gpu| gpu.uuid != uuid) {
                gpus.push(Gpu { index, uuid });
            }
        }
        Ok(gpus)
    }

    fn describe(&self, gpu: &Gpu, gpus: &[Gpu]) -> Result<Description, Missing> {
        let device = self.device(gpu)?;
        let mut told = Vec::new();
        let mut tell = |key, value: Option<String>| told.extend(value.map(|value| (key, value)));
        let driver = &self.nvml;
        tell(attributes::DRIVER_VERSION, driver.sys_driver_version().ok());
        tell(attributes::NVML_VERSION, driver.sys_nvml_version().ok());
        let cuda = driver.sys_cuda_driver_version().ok().map(|version| {
            let major = cuda_driver_version_major(version);
            format!("{major}.{}", cuda_driver_version_minor(version))
        });
        tell(attributes::CUDA_DRIVER_VERSION, cuda);
        tell(attributes::SERIAL, device.serial().ok());
        let mode = device.compute_mode().ok().map(compute_mode);
        tell(attributes::COMPUTE_MODE, mode);
        let persistence = device.is_in_persistent_mode().ok();
        let persistence = persistence.map(|is_on| if is_on { "enabled" } else { "disabled" });
        tell(attributes::PERSISTENCE_MODE, persistence.map(str::to_owned));
        let architecture = device.architecture().ok().and_then(architecture);
        tell(attributes::ARCHITECTURE, architecture);
        tell(attributes::BRAND, device.brand().ok().and_then(brand));
        let capability = device.cuda_compute_capability().ok();
        let capability = capability.map(|it| format!("{}.{}", it.major, it.minor));
        tell(attributes::COMPUTE_CAPABILITY, capability);
        tell(attributes::VBIOS_VERSION, device.vbios_version().ok());
        let inforom = device.info_rom_image_version().ok();
        tell(attributes::INFOROM_IMAGE, inforom);
        tell(attributes::GSP_FIRMWARE, device.gsp_firmware_version().ok());
        tell(
            attributes::BOARD_PART_NUMBER,
            device.board_part_number().ok(),
        );
        let minor = device.minor_number().ok();
        tell(attributes::MINOR_NUMBER, minor.map(|it| it.to_string()));
        let nodes = device.memory_affinity(NUMA_MASK_WORDS, BY_NUMA_NODE).ok();
        tell(attributes::NUMA_NODES, nodes.and_then(|it| mask_list(&it)));
        let cpus = device.cpu_affinity(CPU_MASK_WORDS).ok();
        tell(attributes::CPU_AFFINITY, cpus.and_then(|it| mask_list(&it)));
        if let Ok(pci) = device.pci_info() {
            tell(attributes::PCI_BUS_ID, Some(pci.bus_id));
            tell(attributes::PCI_DEVICE_ID, Some(pci_id(pci.pci_device_id)));
            let subsystem = pci.pci_sub_system_id.map(pci_id);
            tell(attributes::PCI_SUBSYSTEM_ID, subsystem);
        }
        let peers = self.peers(gpu, &device, gpus);
        tell(attributes::GPU_PEERS, Some(format_peers(&peers)));
        if let [Ok(links @ 1..), megabytes] = self.fields(&device, C2C_LINKS)[..] {
            tell(attributes::C2C_LINKS, Some(links.to_string()));
            let bytes = unless_zero(megabytes).map(|it| it.saturating_mul(BYTES_PER_MEGABYTE));
            let bytes = bytes.ok().map(|it| it.to_string());
            tell(attributes::C2C_LINK_BANDWIDTH, bytes);
        }
        Ok(Description {
            name: device.name().unwrap_or_default(),
            fans: device.num_fans().unwrap_or_default(),
            has_activity: gpm::is_open(&device),
            attributes: told,
        })
    }

    fn ask(&self, gpu: &Gpu, calls: &[Call]) -> Result<Vec<Vec<Raw>>, Missing> {
        let device = self.device(gpu)?;
        let calls = calls.iter();
        Ok(calls.map(|call| self.answer(&device, *call)).collect())
    }

    fn trouble(&self, gpu: &Gpu) -> Option<Trouble> {
        let errors = self.errors.get_or_init(|| {
            let (nvml, clock) = (Arc::clone(&self.nvml), Arc::clone(&self.clock));
            Errors::start(nvml, self.gpus().unwrap_or_default(), clock)
        });
        errors.as_ref()?.of(gpu)
    }

    fn activity(&self, gpu: &Gpu) -> Result<Option<Means>, Missing> {
        let start = || Gpm::start(Arc::clone(&self.nvml));
        let gpm = self.gpm.get_or_init(start).as_ref();
        let compared = gpm.and_then(|gpm| gpm.means(gpu));
        let means = self.told(compared.ok_or(Missing::Failed)?)?;
        Ok(means.map(|means| means.map(|mean| self.told(mean))))
    }

    fn worked(&self, gpu: &Gpu, part: Part, since_us: u64) -> Result<Vec<Worked>, Missing> {
        let of_part = match part {
            Part::Cores => Sampling::GpuUtilization,
            Part::Memory => Sampling::MemoryUtilization,
        };
        let samples = match self.device(gpu)?.samples(of_part, since_us) {
            // None since then.
            Err(NvmlError::NotFound) => return Ok(Vec::new()),
            answer => self.told(answer)?,
        };
        let samples = samples.into_iter().filter_map(|sample| match sample.value {
            SampleValue::U32(percent @ 0..=100) => Some(Worked {
                at_us: sample.timestamp,
                percent,
            }),
            _ => None,
        });
        Ok(samples.collect())
    }

    fn compute_processes(&self, gpu: &Gpu) -> Result<Vec<Listed>, Missing> {
        let processes = self.told(self.device(gpu)?.running_compute_processes())?;
        Ok(processes.iter().map(listed).collect())
    }

    fn graphics_processes(&self, gpu: &Gpu) -> Result<Vec<Listed>, Missing> {
        let processes = self.told(self.device(gpu)?.running_graphics_processes())?;
        Ok(processes.iter().map(listed).collect())
    }

    fn samples(&self, gpu: &Gpu, since_us: u64) -> Result<Vec<Sampled>, Missing> {
        let samples = match self.device(gpu)?.process_utilization_stats(since_us) {
            // None since then.
            Err(NvmlError::NotFound) => return Ok(Vec::new()),
            answer => self.told(answer)?,
        };
        let samples = samples.into_iter().map(|sample| Sampled {
            pid: sample.pid,
            at_us: sample.timestamp,
            cores_percent: sample.sm_util,
            encoder_percent: sample.enc_util,
            decoder_percent: sample.dec_util,
        });
        Ok(samples.collect())
    }

    fn is_lost(&self) -> bool {
        self.is_lost.get()
    }
}

const fn listed(process: &ProcessInfo) -> Listed {
    Listed {
        pid: process.pid,
        memory_bytes: match process.used_gpu_memory {
            UsedGpuMemory::Used(bytes) => Some(bytes),
            UsedGpuMemory::Unavailable => None,
        },
    }
}

/// Used, free, all and reserved bytes. A GPU without any has none of its
/// own: the memory of a GB10 is the system's.
fn framebuffer(memory: Result<MemoryInfo, Missing>) -> Vec<Raw> {
    match memory {
        Ok(MemoryInfo { total: 0, .. }) => vec![Err(Missing::Unsupported); 4],
        Ok(memory) => [memory.used, memory.free, memory.total, memory.reserved]
            .map(Ok)
            .to_vec(),
        Err(why) => vec![Err(why); 4],
    }
}

/// A size or a width of nothing: there is no such thing here.
const fn unless_zero(raw: Raw) -> Raw {
    match raw {
        Ok(0) => Err(Missing::Unsupported),
        raw => raw,
    }
}

/// Also the reasons the wrapper has no name for, such as the voltage limit
/// that newer drivers tell of a GPU at full load.
fn every_reason(reasons: Result<ThrottleReasons, NvmlError>) -> Result<u64, NvmlError> {
    match reasons {
        Ok(reasons) => Ok(reasons.bits()),
        Err(NvmlError::IncorrectBits(Bits::U64(bits))) => Ok(bits),
        Err(error) => Err(error),
    }
}

/// Whether the parts of an id can be told apart with it among them.
fn is_part_of_an_id(uuid: &str) -> bool {
    let mut bytes = uuid.bytes();
    matches!(uuid.len(), 1..=96)
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// `vendor:device`, of a number that has the device in its upper half.
fn pci_id(number: u32) -> String {
    format!("{:04x}:{:04x}", number & 0xffff, number >> 16)
}

/// The bits that are set, as Linux writes such lists: `0-31,64`.
fn mask_list(words: &[u64]) -> Option<String> {
    let bits = words.len() * 64;
    let is_set = |bit: usize| {
        let word = words.get(bit / 64);
        word.is_some_and(|word| word >> (bit % 64) & 1 == 1)
    };
    let starts = (0..bits).filter(|bit| is_set(*bit) && (*bit == 0 || !is_set(bit - 1)));
    let ranges: Vec<String> = starts
        .map(|start| {
            let end = (start..bits).take_while(|bit| is_set(*bit)).count() + start - 1;
            if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            }
        })
        .collect();
    (!ranges.is_empty()).then(|| ranges.join(","))
}

fn performance_state(state: PerformanceState) -> Raw {
    match state {
        PerformanceState::Unknown => Err(Missing::Unsupported),
        state => Ok(state.as_c().into()),
    }
}

fn compute_mode(mode: ComputeMode) -> String {
    match mode {
        ComputeMode::Default => "default",
        ComputeMode::ExclusiveThread => "exclusive_thread",
        ComputeMode::Prohibited => "prohibited",
        ComputeMode::ExclusiveProcess => "exclusive_process",
    }
    .to_owned()
}

fn architecture(architecture: DeviceArchitecture) -> Option<String> {
    match architecture {
        DeviceArchitecture::Unknown => None,
        DeviceArchitecture::Ada => Some("Ada Lovelace".to_owned()),
        named => Some(format!("{named:?}")),
    }
}

/// The product line as the vendor writes it.
fn brand(brand: Brand) -> Option<String> {
    let name = match brand {
        Brand::Unknown => return None,
        Brand::VApps => "NVIDIA vApps",
        Brand::VPC => "NVIDIA vPC",
        Brand::VCS => "NVIDIA vCS",
        Brand::VWS => "NVIDIA vWS",
        Brand::CloudGaming => "NVIDIA Cloud Gaming",
        Brand::VGaming => "NVIDIA vGaming",
        Brand::QuadroRTX => "Quadro RTX",
        Brand::NvidiaRTX => "NVIDIA RTX",
        Brand::Nvidia => "NVIDIA",
        Brand::GeForceRTX => "GeForce RTX",
        Brand::TitanRTX => "Titan RTX",
        named => return Some(format!("{named:?}")),
    };
    Some(name.to_owned())
}

const fn link(level: TopologyLevel) -> GpuLink {
    match level {
        TopologyLevel::Internal => GpuLink::SameBoard,
        TopologyLevel::Single => GpuLink::OneSwitch,
        TopologyLevel::Multiple => GpuLink::Switches,
        TopologyLevel::HostBridge => GpuLink::HostBridge,
        TopologyLevel::Node => GpuLink::NumaNode,
        TopologyLevel::System => GpuLink::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jump_of_the_power_is_a_rise_within_a_tenth_of_a_second() {
        let samples = |watts: &[u64]| -> Vec<(u64, u64)> {
            (1..)
                .zip(watts)
                .map(|(nth, it)| (nth * 20_000, *it))
                .collect()
        };
        assert_eq!(power_swing(Vec::new()), None);
        assert_eq!(power_swing(samples(&[50])), Some([50, 0]));
        let shaken = samples(&[52, 161, 60, 51, 152]);
        assert_eq!(power_swing(shaken), Some([161, 109]));
        let slow = vec![(1, 50), (200_001, 250), (400_001, 300)];
        assert_eq!(power_swing(slow), Some([300, 0]), "it rose slowly");
        let old = vec![(1, 400), (9_000_000, 20), (9_020_000, 25)];
        assert_eq!(power_swing(old), Some([25, 5]), "long over");
    }

    #[test]
    fn what_a_driver_cannot_do_is_no_failure() {
        assert_eq!(why(&NvmlError::NotSupported), Some(Missing::Unsupported));
        let symbol = NvmlError::FailedToLoadSymbol("nvmlDeviceGetFanSpeed_v2".to_owned());
        assert_eq!(why(&symbol), Some(Missing::Unsupported));
        let denied = why(&NvmlError::NoPermission);
        assert_eq!(denied, Some(Missing::PermissionDenied));
        assert_eq!(why(&NvmlError::Timeout), Some(Missing::TimedOut));
        assert_eq!(why(&NvmlError::Unknown), Some(Missing::Failed));
    }

    #[test]
    fn a_lost_gpu_is_not_a_lost_driver() {
        assert_eq!(why(&NvmlError::GpuLost), Some(Missing::Removed));
        assert_eq!(why(&NvmlError::ResetRequired), Some(Missing::Removed));
        assert_eq!(why(&NvmlError::Uninitialized), None);
        assert_eq!(why(&NvmlError::DriverNotLoaded), None);
        assert_eq!(why(&NvmlError::LibRmVersionMismatch), None);
    }

    #[test]
    fn it_says_why_the_driver_does_not_open() {
        let missing = "there is no NVIDIA driver";
        assert_eq!(why_not_open(&NvmlError::LibraryNotFound), missing);
        assert_eq!(why_not_open(&NvmlError::DriverNotLoaded), missing);
        assert_eq!(why_not_open(&NvmlError::NotFound), NO_GPU);
        let refused = "the NVIDIA driver refuses this user";
        assert_eq!(why_not_open(&NvmlError::NoPermission), refused);
        assert!(why_not_open(&NvmlError::Unknown).starts_with("the NVIDIA driver does not"));
    }

    /// An RTX 5080 at full load tells `0x400`, for which the wrapper has no
    /// name.
    #[test]
    fn a_throttle_reason_without_a_name_is_kept() {
        let bits = |bits| Err(NvmlError::IncorrectBits(bits));
        assert_eq!(every_reason(Ok(ThrottleReasons::SW_POWER_CAP)).unwrap(), 4);
        assert_eq!(every_reason(bits(Bits::U64(0x404))).unwrap(), 0x404);
        assert!(every_reason(bits(Bits::U32(0x400))).is_err());
        assert!(every_reason(Err(NvmlError::NotSupported)).is_err());
    }

    #[test]
    fn a_gpu_without_a_framebuffer_has_no_empty_one() {
        let memory = |total| MemoryInfo {
            free: 5,
            reserved: 2,
            total,
            used: 3,
            version: 0,
        };
        let told = framebuffer(Ok(memory(10)));
        assert_eq!(told, [Ok(3), Ok(5), Ok(10), Ok(2)]);
        let none = [Err(Missing::Unsupported); 4];
        assert_eq!(framebuffer(Ok(memory(0))), none);
        assert_eq!(framebuffer(Err(Missing::Unsupported)), none);
        assert_eq!(unless_zero(Ok(0)), Err(Missing::Unsupported));
        assert_eq!(unless_zero(Ok(256)), Ok(256));
    }

    #[test]
    fn a_uuid_is_part_of_ids() {
        assert!(is_part_of_an_id("GPU-5e1d0a2c-0000-4000-8000-000000000001"));
        assert!(!is_part_of_an_id(""));
        assert!(!is_part_of_an_id("GPU-1:2"));
        assert!(!is_part_of_an_id(&"G".repeat(97)));
    }

    #[test]
    fn masks_are_written_as_lists() {
        assert_eq!(mask_list(&[0xffff_ffff, 0, 0]).as_deref(), Some("0-31"));
        assert_eq!(mask_list(&[1]).as_deref(), Some("0"));
        let across_words = [0b11 << 62, 0b1001, 1 << 63];
        let list = mask_list(&across_words);
        assert_eq!(list.as_deref(), Some("62-64,67,191"));
        assert_eq!(mask_list(&[u64::MAX, 1]).as_deref(), Some("0-64"));
        assert_eq!(mask_list(&[0, 0]), None);
        assert_eq!(mask_list(&[]), None);
    }

    #[test]
    fn names_are_the_vendors() {
        assert_eq!(pci_id(0x2c02_10de), "10de:2c02");
        let ada = architecture(DeviceArchitecture::Ada);
        assert_eq!(ada.as_deref(), Some("Ada Lovelace"));
        let blackwell = architecture(DeviceArchitecture::Blackwell);
        assert_eq!(blackwell.as_deref(), Some("Blackwell"));
        assert_eq!(architecture(DeviceArchitecture::Unknown), None);
        assert_eq!(brand(Brand::NvidiaRTX).as_deref(), Some("NVIDIA RTX"));
        assert_eq!(brand(Brand::GeForce).as_deref(), Some("GeForce"));
        assert_eq!(brand(Brand::Unknown), None);
    }
}
