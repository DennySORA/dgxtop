//! Telemetry naming contract shared by adapters, collectors, the store and the
//! presentation layer.
//!
//! Adapter/collector ids, read groups, entity id and scope spellings, source
//! id format and the routing of read groups to collectors.
//!
//! Adapters emit raw records keyed by these names; collectors only accept
//! records whose `(adapter, read_group)` they consume and whose metric ids
//! appear in [`crate::metric::METRIC_CATALOG`].
//!
//! | Adapter | Read group | Period | Emits (metric id, native unit) |
//! |---|---|---|---|
//! | procfs | `cpu` | 1 s | `cpu.time.*` (ticks, counter; entity `cpu`, scope `host` for the aggregate line and entity `cpu.core.N`, scope `core:N` per logical CPU; guest fields are NOT emitted because they are already inside user/nice), `cpu.load.{1m,5m,15m}` and `cpu.tasks.{running,total}` (count; entity `host`, scope `host`), `cpu.frequency.current` (kHz, gauge, per core: `cpuinfo_avg_freq` where the kernel offers it, else `scaling_cur_freq`, D-67), `cpu.pressure.some.{avg10,avg60,avg300}` (percent; entity `host`, scope `host`, D-135) |
//! | procfs | `memory` | 1 s | `memory.{total,available,buffers,cached,swap_total}`, `memory.swap_free` (KiB; entity `memory`, scope `system`), `memory.swap_{in,out}.bytes` (bytes counters from `pswpin`/`pswpout` pages), `memory.oom_kills` (count), `memory.pressure.{some,full}.{avg10,avg60,avg300}` (percent, D-135) |
//! | procfs | `disk` | 1 s | `disk.{reads.completed,sectors.read,read.time,writes.completed,sectors.written,write.time}` (count / sectors_512 / milliseconds counters; entity `blockdev:MAJ:MIN`, scope `device` or `partition`), `io.pressure.{some,full}.{avg10,avg60,avg300}` (percent; entity `host`, scope `host`, D-135) |
//! | procfs | `process` | 1 s, paged | one `process.cpu.ticks` record (ticks counter) per process the plan names (`ReadPlan::processes`: the GPUs' and the followed runs', D-150), entity its `ProcessKey` (`process:NS:PID:START`, scope `process`), the rest of its `stat`, its owner and what its descendants use as `proc.*` tags ([`crate::process_stat`], D-86) |
//! | hwmon | `fast` | 1 s | temperatures (mdegC) and power (uW) mapped by profile: `cpu.temperature.package`/`core`, `cpu.power.package`, `cpu.power.cluster`, `cpu.power.platform`; unproven channels, fans and energy counters are not read (D-92); thermal-zone mirrors (`acpitz`) are left to `thermal` (D-81) |
//! | hwmon | `disk` | 1 s | `disk.temperature` (mdegC): an NVMe controller's `Composite` or a `drivetemp` disk's `temp1` on every whole block device of that drive (entity `blockdev:MAJ:MIN`, scope `device`), mapped through the hwmon `device` link (D-92) |
//! | thermal | `fast` | 1 s | zone temperatures (mdegC): `cpu.temperature.package` only when the profile proves the package, `soc.temperature` for SoC zones, GB10's `acpitz` zones by ACPI path (`cpu.temperature.cluster` scopes `cluster:0e`…`cluster:1p`, `soc.temperature`, D-68); other zones are not read (D-92) |
//! | powercap | `fast` | 1 s | `cpu.energy.package` / `cpu.energy.platform` (uJ counters with declared modulus); subdomains are not read (D-92) |
//! | nvml | `fast` | 1 s | GPU utilization/temperature/power/clocks/fan/framebuffer/encoder/decoder/process_allocated (entity `gpu:UUID`) |
//! | nvml | `slow_health` | 5 s | ECC, retired pages, `gpu.nvlink.active`, `gpu.power.limit`, `gpu.clock.maximum`, framebuffer total/reserved |
//! | nvml | `counters` | 5 s, on demand | `gpu.energy.total` (mJ counter), `gpu.throttle.time` (D-152) |
//! | nvml | `pcie` | 1 s, on demand | `gpu.pcie.{tx,rx}`: the driver measures each for 20 ms (D-152) |
//! | nvml | `process` | 1 s | `process.gpu.memory_allocated` (bytes), `process.gpu.utilization`, `process.gpu.encoder` and `process.gpu.decoder` (percent, the three read from one sample, D-139): entity `gpupid:UUID:PID`, scope `gpu:UUID` (the PID is joined to a ProcessKey by the process collector) |
//! | network | `fast` | 1 s | `network.{rx,tx}.bytes` (bytes counters), `network.{rx,tx}.{packets,errors,drops}` (count counters): entity `netif:NETNS:IFINDEX`, scope `interface` |
//! | filesystem | `capacity` | 5 s | `filesystem.{total,free,available}` (bytes): entity `fs:MNTNS:MOUNT_ID`, scope `filesystem` |

use crate::identity::{AdapterId, CollectorId, EntityId, IdentityError, Scope};

/// Adapter ids.
/// Between a process's display name and its command line in the channel of
/// its procfs record (D-73): the channel is the only string a record
/// carries.
pub const PROCESS_COMMAND_SEPARATOR: char = '\u{1f}';
/// Longest the channel of a record may be (observation schema), so the
/// longest a process's name and command line together may be.
pub const MAX_CHANNEL_BYTES: usize = 256;

/// The channel of a process's procfs record (D-73): its display name, then
/// its command line after [`PROCESS_COMMAND_SEPARATOR`] when it has one.
#[must_use]
pub fn process_channel(name: &str, command: &str) -> String {
    if command.is_empty() {
        name.to_owned()
    } else {
        format!("{name}{PROCESS_COMMAND_SEPARATOR}{command}")
    }
}

/// The display name and the command line of a process record's channel,
/// as [`process_channel`] joined them; the command line is empty when the
/// channel has none.
#[must_use]
pub fn split_process_channel(channel: &str) -> (&str, &str) {
    channel
        .split_once(PROCESS_COMMAND_SEPARATOR)
        .unwrap_or((channel, ""))
}

pub mod adapters {
    pub const PROCFS: &str = "procfs";
    pub const HWMON: &str = "hwmon";
    pub const THERMAL: &str = "thermal";
    pub const POWERCAP: &str = "powercap";
    pub const NVML: &str = "nvml";
    pub const NETWORK: &str = "network";
    pub const FILESYSTEM: &str = "filesystem";
    pub const REPLAY: &str = "replay";

    /// The seven live adapters, in host start order.
    pub const LIVE: [&str; 7] = [PROCFS, HWMON, THERMAL, POWERCAP, NVML, NETWORK, FILESYSTEM];
}

/// Collector ids.
pub mod collectors {
    pub const CPU: &str = "cpu";
    pub const GPU: &str = "gpu";
    pub const MEMORY: &str = "memory";
    pub const DISK: &str = "disk";
    pub const NETWORK: &str = "network";
    pub const PROCESS: &str = "process";

    pub const ALL: [&str; 6] = [CPU, GPU, MEMORY, DISK, NETWORK, PROCESS];
}

/// Read group names.
pub mod groups {
    pub const CPU: &str = "cpu";
    pub const MEMORY: &str = "memory";
    pub const DISK: &str = "disk";
    pub const PROCESS: &str = "process";
    pub const FAST: &str = "fast";
    pub const SLOW_HEALTH: &str = "slow_health";
    pub const PCIE: &str = "pcie";
    pub const COUNTERS: &str = "counters";
    pub const CAPACITY: &str = "capacity";
}

/// Which period class a read group follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeriodClass {
    /// `sampling.interval_ms`.
    Fast,
    /// `sampling.capacity_interval_ms`.
    Capacity,
    /// `sampling.slow_health_interval_ms`.
    SlowHealth,
}

/// When a read group is read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Demand {
    /// On each of its slots.
    Always,
    /// Only while the GPU view shows what it reads, or for the one-shot
    /// snapshot: the driver takes milliseconds for each of its values.
    GpuDetails,
}

/// One schedulable read group of one adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadGroupSpec {
    pub adapter: &'static str,
    pub group: &'static str,
    pub period: PeriodClass,
    pub demand: Demand,
    /// Whether the group may return several pages per cycle.
    pub paged: bool,
    /// Collectors fed by this group.
    pub collectors: &'static [&'static str],
}

/// Every scheduled read group of the live adapters. The groups of one
/// adapter that are due together are read in this order: what every view
/// shows first.
pub const READ_GROUPS: &[ReadGroupSpec] = &[
    ReadGroupSpec {
        adapter: adapters::PROCFS,
        group: groups::CPU,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::CPU],
    },
    ReadGroupSpec {
        adapter: adapters::PROCFS,
        group: groups::MEMORY,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: false,
        collectors: &[collectors::MEMORY],
    },
    ReadGroupSpec {
        adapter: adapters::PROCFS,
        group: groups::DISK,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::DISK],
    },
    ReadGroupSpec {
        adapter: adapters::PROCFS,
        group: groups::PROCESS,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::PROCESS],
    },
    ReadGroupSpec {
        adapter: adapters::HWMON,
        group: groups::FAST,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::CPU],
    },
    ReadGroupSpec {
        adapter: adapters::HWMON,
        group: groups::DISK,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::DISK],
    },
    ReadGroupSpec {
        adapter: adapters::THERMAL,
        group: groups::FAST,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: false,
        collectors: &[collectors::CPU],
    },
    ReadGroupSpec {
        adapter: adapters::POWERCAP,
        group: groups::FAST,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: false,
        collectors: &[collectors::CPU],
    },
    ReadGroupSpec {
        adapter: adapters::NVML,
        group: groups::FAST,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::GPU],
    },
    ReadGroupSpec {
        adapter: adapters::NVML,
        group: groups::PROCESS,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::PROCESS, collectors::GPU],
    },
    ReadGroupSpec {
        adapter: adapters::NVML,
        group: groups::SLOW_HEALTH,
        period: PeriodClass::SlowHealth,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::GPU],
    },
    ReadGroupSpec {
        adapter: adapters::NVML,
        group: groups::COUNTERS,
        period: PeriodClass::SlowHealth,
        demand: Demand::GpuDetails,
        paged: true,
        collectors: &[collectors::GPU],
    },
    ReadGroupSpec {
        adapter: adapters::NVML,
        group: groups::PCIE,
        period: PeriodClass::Fast,
        demand: Demand::GpuDetails,
        paged: true,
        collectors: &[collectors::GPU],
    },
    ReadGroupSpec {
        adapter: adapters::NETWORK,
        group: groups::FAST,
        period: PeriodClass::Fast,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::NETWORK],
    },
    ReadGroupSpec {
        adapter: adapters::FILESYSTEM,
        group: groups::CAPACITY,
        period: PeriodClass::Capacity,
        demand: Demand::Always,
        paged: true,
        collectors: &[collectors::DISK],
    },
];

/// Read groups of one adapter.
pub fn read_groups_of(adapter: &str) -> impl Iterator<Item = &'static ReadGroupSpec> + '_ {
    READ_GROUPS
        .iter()
        .filter(move |spec| spec.adapter == adapter)
}

/// Collectors fed by `(adapter, read_group)`; `read_group` without page suffix.
///
/// Replay adapters (ids starting with `replay`) mirror live groups with the
/// read group spelling `<live adapter>.<group>` (e.g. `hwmon.fast`) and are
/// routed exactly like the live group they imitate.
#[must_use]
pub fn collectors_for(adapter: &str, read_group: &str) -> &'static [&'static str] {
    let (adapter, read_group) = if is_replay_adapter(adapter) {
        match read_group.split_once('.') {
            Some((live_adapter, live_group)) => (live_adapter, live_group),
            None => return &[],
        }
    } else {
        (adapter, read_group)
    };
    READ_GROUPS
        .iter()
        .find(|spec| spec.adapter == adapter && spec.group == read_group)
        .map_or(&[], |spec| spec.collectors)
}

/// Whether an adapter id denotes a replay adapter (simulated/replay namespace).
#[must_use]
pub fn is_replay_adapter(adapter: &str) -> bool {
    adapter == adapters::REPLAY || adapter.starts_with("replay-")
}

/// Replay read group mirroring a live group (`<live adapter>.<group>`).
#[must_use]
pub fn replay_group(live_adapter: &str, live_group: &str) -> String {
    format!("{live_adapter}.{live_group}")
}

/// Key of `PolicySnapshot::effective_periods_ms` for a read group.
#[must_use]
pub fn period_key(adapter: &str, read_group: &str) -> String {
    format!("{adapter}/{read_group}")
}

/// Key of `PolicySnapshot::effective_periods_ms` used for `RawKind::Static`
/// sources, whose values are refreshed by discovery (static metadata).
#[must_use]
pub fn static_period_key(adapter: &str) -> String {
    format!("{adapter}/discovery")
}

/// Builds a source id `adapter:device:channel` (bounded, control-free).
///
/// # Errors
///
/// Returns an `IdentityError` when the value breaks the rules of its kind: its
/// length, a control character or its syntax.
pub fn source_id(
    adapter: &str,
    device: &str,
    channel: &str,
) -> Result<crate::identity::SourceId, IdentityError> {
    crate::identity::SourceId::new(format!("{adapter}:{device}:{channel}"))
}

/// Entity and scope spellings.
pub mod entity {
    use super::{EntityId, IdentityError, Scope};

    pub const HOST: &str = "host";
    pub const CPU_AGGREGATE: &str = "cpu";
    pub const MEMORY: &str = "memory";
    pub const SOC: &str = "soc";

    pub const SCOPE_HOST: &str = "host";
    pub const SCOPE_SYSTEM: &str = "system";
    pub const SCOPE_SOC: &str = "soc";
    pub const SCOPE_GPU: &str = "gpu";
    pub const SCOPE_DEVICE: &str = "device";
    pub const SCOPE_PARTITION: &str = "partition";
    pub const SCOPE_FILESYSTEM: &str = "filesystem";
    pub const SCOPE_INTERFACE: &str = "interface";
    pub const SCOPE_PROCESS: &str = "process";
    /// Scopes of `gpu.temperature.threshold` and `gpu.pcie.link.maximum`.
    pub const SCOPE_SLOWDOWN: &str = "slowdown";
    pub const SCOPE_SHUTDOWN: &str = "shutdown";
    /// Hottest the GPU runs before it slows below its base clock.
    pub const SCOPE_MAX_OPERATING: &str = "max_operating";
    /// The temperature the fan control aims for.
    pub const SCOPE_TARGET: &str = "target";
    pub const SCOPE_LINK_GENERATION: &str = "generation";
    pub const SCOPE_LINK_WIDTH: &str = "width";
    /// Scopes of `gpu.throttle.time`: why the clocks were held back.
    pub const SCOPE_THROTTLE_POWER: &str = "power";
    pub const SCOPE_THROTTLE_THERMAL: &str = "thermal";
    pub const SCOPE_THROTTLE_SYNC_BOOST: &str = "sync_boost";
    pub const SCOPE_THROTTLE_BOARD_LIMIT: &str = "board_limit";
    pub const SCOPE_THROTTLE_RELIABILITY: &str = "reliability";

    fn entity(value: String) -> Result<EntityId, IdentityError> {
        EntityId::new(value)
    }

    fn scope(value: String) -> Result<Scope, IdentityError> {
        Scope::new(value)
    }

    /// Logical CPU `N` (the kernel `cpuN`, not the read order).
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn cpu_core(cpu: u32) -> Result<EntityId, IdentityError> {
        entity(format!("cpu.core.{cpu}"))
    }

    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn scope_core(cpu: u32) -> Result<Scope, IdentityError> {
        scope(format!("core:{cpu}"))
    }

    /// Physical package `P`.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn cpu_package(package: u32) -> Result<EntityId, IdentityError> {
        entity(format!("cpu.package.{package}"))
    }

    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn scope_package(package: u32) -> Result<Scope, IdentityError> {
        scope(format!("package:{package}"))
    }

    /// Per-physical-core temperature scope inside a package.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn scope_physical_core(core: u32) -> Result<Scope, IdentityError> {
        scope(format!("core:{core}"))
    }

    /// GPU identified by UUID (never by enumeration index).
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn gpu(uuid: &str) -> Result<EntityId, IdentityError> {
        entity(format!("gpu:{uuid}"))
    }

    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn scope_gpu_fan(fan: u32) -> Result<Scope, IdentityError> {
        scope(format!("fan:{fan}"))
    }

    /// GPU-side process association before joining to a `ProcessKey`.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn gpu_pid(uuid: &str, pid: i32) -> Result<EntityId, IdentityError> {
        entity(format!("gpupid:{uuid}:{pid}"))
    }

    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn scope_gpu_of(uuid: &str) -> Result<Scope, IdentityError> {
        scope(format!("gpu:{uuid}"))
    }

    /// Block device by `major:minor` (stable within a boot).
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn block_device(major: u32, minor: u32) -> Result<EntityId, IdentityError> {
        entity(format!("blockdev:{major}:{minor}"))
    }

    /// Mounted filesystem by mount namespace and mount id.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn filesystem(mount_namespace: &str, mount_id: u64) -> Result<EntityId, IdentityError> {
        entity(format!("fs:{mount_namespace}:{mount_id}"))
    }

    /// Network interface by network namespace and ifindex.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn network_interface(net_namespace: &str, ifindex: u32) -> Result<EntityId, IdentityError> {
        entity(format!("netif:{net_namespace}:{ifindex}"))
    }

    /// The metadata entity of one sensor (a thermal zone's type and trip
    /// points), below the entity it measures.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn sensor(adapter: &str, device: &str, channel: &str) -> Result<EntityId, IdentityError> {
        entity(format!("sensor:{adapter}:{device}:{channel}"))
    }

    /// Powercap/RAPL domain.
    ///
    /// # Errors
    ///
    /// Returns an `IdentityError` when the value breaks the rules of its kind:
    /// its length, a control character or its syntax.
    pub fn power_domain(domain: &str) -> Result<EntityId, IdentityError> {
        entity(format!("power:{domain}"))
    }

    /// Parses `gpupid:UUID:PID` back into `(uuid, pid)`.
    #[must_use]
    pub fn parse_gpu_pid(entity_id: &str) -> Option<(&str, i32)> {
        let rest = entity_id.strip_prefix("gpupid:")?;
        let (uuid, pid) = rest.rsplit_once(':')?;
        Some((uuid, pid.parse().ok()?))
    }

    /// Parses `gpu:UUID` back into the UUID.
    #[must_use]
    pub fn parse_gpu(entity_id: &str) -> Option<&str> {
        entity_id.strip_prefix("gpu:")
    }

    /// Characters of the UUID a GPU without an NVML index is labelled by.
    const SHORT_UUID_CHARS: usize = 8;
    /// Longest GPU label kept (the presentation's label bound).
    const MAX_GPU_LABEL_BYTES: usize = 128;

    /// The label of GPU `entity_id`: `GPU 0` by its NVML index, else
    /// `GPU 1a2b3c4d` from `gpu:GPU-1a2b3c4d-...`, sanitized for display.
    #[must_use]
    pub fn gpu_label(entity_id: &str, nvml_index: Option<u32>) -> String {
        if let Some(index) = nvml_index {
            return format!("GPU {index}");
        }
        let uuid = parse_gpu(entity_id).unwrap_or(entity_id);
        let short: String = uuid
            .strip_prefix("GPU-")
            .unwrap_or(uuid)
            .chars()
            .take(SHORT_UUID_CHARS)
            .collect();
        crate::text::sanitize_display(&format!("GPU {short}"), MAX_GPU_LABEL_BYTES)
    }
}

/// Values of [`attributes::BLOCK_LAYER`] (D-124), read from sysfs.
pub mod block_layer {
    /// A whole disk (an `NVMe` namespace, a SATA or virtio disk): the bottom
    /// of its stack, whose I/O counts everything stacked on it.
    pub const DISK: &str = "disk";
    /// A partition of a disk.
    pub const PARTITION: &str = "partition";
    /// Built on other block devices (its `slaves`): device-mapper, md RAID.
    pub const STACKED: &str = "stacked";
    /// A software device on no other (`/sys/devices/virtual/block`): zram,
    /// nbd.
    pub const VIRTUAL: &str = "virtual";
}

/// Well-known entity attribute keys.
pub mod attributes {
    pub const UUID: &str = "uuid";
    pub const PCI_BUS_ID: &str = "pci_bus_id";
    pub const DRIVER_VERSION: &str = "driver_version";
    pub const NVML_INDEX: &str = "nvml_index";
    pub const SERIAL: &str = "serial";
    pub const MEMORY_MODEL: &str = "memory_model";
    pub const COMPUTE_MODE: &str = "compute_mode";
    pub const PERSISTENCE_MODE: &str = "persistence_mode";
    // GPU identity and firmware (D-48).
    pub const ARCHITECTURE: &str = "architecture";
    pub const BRAND: &str = "brand";
    /// CUDA compute capability, `major.minor` (`12.0` is `sm_120`).
    pub const COMPUTE_CAPABILITY: &str = "compute_capability";
    pub const VBIOS_VERSION: &str = "vbios_version";
    pub const INFOROM_IMAGE: &str = "inforom_image";
    pub const GSP_FIRMWARE: &str = "gsp_firmware";
    pub const BOARD_PART_NUMBER: &str = "board_part_number";
    /// `N` of `/dev/nvidiaN`.
    pub const MINOR_NUMBER: &str = "minor_number";
    /// `vendor:device` PCI ids (`10de:2c02`).
    pub const PCI_DEVICE_ID: &str = "pci_device_id";
    pub const PCI_SUBSYSTEM_ID: &str = "pci_subsystem_id";
    // The driver and CUDA stack the GPU runs on (D-48).
    pub const NVML_VERSION: &str = "nvml_version";
    /// Newest CUDA version the driver supports (`13.2`).
    pub const CUDA_DRIVER_VERSION: &str = "cuda_driver_version";
    /// `open` or `proprietary`, with the compiler that built it.
    pub const KERNEL_MODULE: &str = "kernel_module";
    /// The default CUDA toolkit (`/usr/local/cuda`), its version and path.
    pub const CUDA_TOOLKIT: &str = "cuda_toolkit";
    pub const CUDA_TOOLKIT_PATH: &str = "cuda_toolkit_path";
    /// The default toolkit's `nvcc` version.
    pub const NVCC_VERSION: &str = "nvcc_version";
    /// Every toolkit found, newest first (`13.4, 12.8`).
    pub const CUDA_TOOLKITS: &str = "cuda_toolkits";
    // Where the GPU sits (D-54).
    /// NUMA nodes nearest the GPU's memory (`0`, `0,1`).
    pub const NUMA_NODES: &str = "numa_nodes";
    /// CPUs nearest the GPU, as a Linux CPU list (`0-31`).
    pub const CPU_AFFINITY: &str = "cpu_affinity";
    /// The path to and peer access with each other GPU
    /// ([`crate::gpu_state::format_peers`]).
    pub const GPU_PEERS: &str = "gpu_peers";
    /// Active NVLink-C2C links to the CPU (`8`, D-56).
    pub const C2C_LINKS: &str = "c2c_links";
    /// The highest bandwidth of one C2C link in bytes per second.
    pub const C2C_LINK_BANDWIDTH: &str = "c2c_link_bandwidth";
    pub const MOUNT_POINT: &str = "mount_point";
    pub const DEVICE: &str = "device";
    pub const FS_TYPE: &str = "fs_type";
    pub const MAJOR_MINOR: &str = "major_minor";
    /// Where a block device sits in its stack (D-124), one of
    /// [`super::block_layer`]; absent when sysfs cannot tell.
    pub const BLOCK_LAYER: &str = "block_layer";
    pub const IFNAME: &str = "ifname";
    pub const OPERSTATE: &str = "operstate";
    pub const CLK_TCK: &str = "clk_tck";
    pub const CPU_MODEL: &str = "cpu_model";
    pub const PHYSICAL_PACKAGE: &str = "physical_package";
}

/// Typed ids for the built-in adapters/collectors.
///
/// # Errors
///
/// Returns an `IdentityError` when the value breaks the rules of its kind: its
/// length, a control character or its syntax.
pub fn adapter_id(name: &str) -> Result<AdapterId, IdentityError> {
    AdapterId::new(name)
}

/// # Errors
///
/// Returns an `IdentityError` when the value breaks the rules of its kind: its
/// length, a control character or its syntax.
pub fn collector_id(name: &str) -> Result<CollectorId, IdentityError> {
    CollectorId::new(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_channel_splits_back_into_name_and_command() {
        let channel = process_channel("acme_llm.train", "python -m acme_llm.train --lr 3e-4");
        assert_eq!(
            split_process_channel(&channel),
            ("acme_llm.train", "python -m acme_llm.train --lr 3e-4")
        );
        assert_eq!(process_channel("systemd", ""), "systemd");
        assert_eq!(split_process_channel("systemd"), ("systemd", ""));
    }

    #[test]
    fn routing_covers_every_collector() {
        for collector in collectors::ALL {
            assert!(
                READ_GROUPS
                    .iter()
                    .any(|spec| spec.collectors.contains(&collector)),
                "{collector} receives no read group"
            );
        }
        assert_eq!(
            collectors_for(adapters::NVML, groups::PROCESS),
            &[collectors::PROCESS, collectors::GPU]
        );
        assert_eq!(collectors_for("unknown", "x").len(), 0);
        assert_eq!(collectors_for("replay-3", "hwmon.fast"), &[collectors::CPU]);
        assert_eq!(
            collectors_for("replay", "procfs.memory"),
            &[collectors::MEMORY]
        );
        assert_eq!(collectors_for("replay", "fast").len(), 0);
        assert!(is_replay_adapter("replay-1"));
        assert!(!is_replay_adapter("replayer"));
        assert_eq!(read_groups_of(adapters::PROCFS).count(), 4);
        // Drive temperatures feed the disk collector (D-92).
        assert_eq!(
            collectors_for(adapters::HWMON, groups::DISK),
            &[collectors::DISK]
        );
        assert_eq!(collectors_for("replay", "hwmon.disk"), &[collectors::DISK]);
    }

    #[test]
    fn entity_spellings_are_valid_identities() {
        assert_eq!(entity::cpu_core(3).unwrap().as_str(), "cpu.core.3");
        assert_eq!(entity::gpu("GPU-1").unwrap().as_str(), "gpu:GPU-1");
        assert_eq!(entity::parse_gpu("gpu:GPU-1"), Some("GPU-1"));
        let pid = entity::gpu_pid("GPU-abc", 42).unwrap();
        assert_eq!(entity::parse_gpu_pid(pid.as_str()), Some(("GPU-abc", 42)));
        assert!(entity::parse_gpu_pid("gpupid:x").is_none());
        assert_eq!(
            source_id("hwmon", "coretemp.0", "temp1").unwrap().as_str(),
            "hwmon:coretemp.0:temp1"
        );
    }
}
