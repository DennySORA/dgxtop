//! The parts of the host values are read of, and how they are spelled.
//!
//! An adapter names what it found with these, the panels and the documents
//! find it by the same words.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::identity::{EntityId, Scope};
use crate::text::sanitize_display;

/// What an entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Host,
    CpuPackage,
    CpuCore,
    Soc,
    SystemMemory,
    Gpu,
    BlockDevice,
    Filesystem,
    NetworkInterface,
    PowerDomain,
    Sensor,
    /// Of the machine; a GPU's own ones are scopes of the GPU.
    Fan,
}

/// One part of the host, as the adapter that found it describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub id: EntityId,
    pub kind: EntityKind,
    pub name: String,
    pub parent: Option<EntityId>,
    /// By the keys of [`attributes`].
    pub attributes: BTreeMap<String, String>,
}

impl Entity {
    /// An entity of the host with nothing told about it yet.
    #[must_use]
    pub fn new(id: impl Into<EntityId>, kind: EntityKind, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind,
            name: name.into(),
            parent: (kind != EntityKind::Host).then(|| HOST.into()),
            attributes: BTreeMap::new(),
        }
    }

    /// A physical CPU package, the same whichever adapter finds it.
    #[must_use]
    pub fn cpu_package(package: u32) -> Self {
        let name = format!("CPU package {package}");
        Self::new(cpu_package(package), EntityKind::CpuPackage, name)
            .with(attributes::PHYSICAL_PACKAGE, package.to_string())
    }

    #[must_use]
    pub fn within(mut self, parent: impl Into<EntityId>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    #[must_use]
    pub fn with(mut self, attribute: &str, value: impl Into<String>) -> Self {
        self.attributes.insert(attribute.to_owned(), value.into());
        self
    }

    #[must_use]
    pub fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes.get(key).map(String::as_str)
    }

    /// An attribute that is a number.
    #[must_use]
    pub fn number(&self, key: &str) -> Option<u64> {
        self.attribute(key)?.trim().parse().ok()
    }

    /// A GPU's label: `GPU 0` by the driver's index, which orders and names
    /// the GPUs while their id tells them apart.
    #[must_use]
    pub fn gpu_label(&self) -> String {
        gpu_label(&self.id, self.number(attributes::NVML_INDEX))
    }
}

pub const HOST: &str = "host";
/// All logical CPUs together.
pub const CPU: &str = "cpu";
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
pub const SCOPE_PLATFORM: &str = "platform";
/// Scopes of a GPU's temperature thresholds and of its `PCIe` link's best.
pub const SCOPE_SLOWDOWN: &str = "slowdown";
pub const SCOPE_SHUTDOWN: &str = "shutdown";
/// Hottest the GPU runs before it slows below its base clock.
pub const SCOPE_MAX_OPERATING: &str = "max_operating";
/// The temperature the fan control aims for.
pub const SCOPE_TARGET: &str = "target";
pub const SCOPE_LINK_GENERATION: &str = "generation";
pub const SCOPE_LINK_WIDTH: &str = "width";
/// Scopes of the time a GPU's clocks were held back: why.
pub const SCOPE_THROTTLE_POWER: &str = "power";
pub const SCOPE_THROTTLE_THERMAL: &str = "thermal";
pub const SCOPE_THROTTLE_SYNC_BOOST: &str = "sync_boost";
pub const SCOPE_THROTTLE_BOARD_LIMIT: &str = "board_limit";
pub const SCOPE_THROTTLE_RELIABILITY: &str = "reliability";
/// So hot that the chip itself halves its clocks, and a power supply that
/// asks it to.
pub const SCOPE_THROTTLE_HARDWARE_THERMAL: &str = "hardware_thermal";
pub const SCOPE_THROTTLE_POWER_BRAKE: &str = "power_brake";
/// Scopes of the errors on a GPU's `PCIe` link: how bad they were.
pub const SCOPE_ERROR_CORRECTABLE: &str = "correctable";
pub const SCOPE_ERROR_NON_FATAL: &str = "non_fatal";
pub const SCOPE_ERROR_FATAL: &str = "fatal";

/// Leads the id of every GPU.
pub const GPU_PREFIX: &str = "gpu:";
/// Leads the id of every physical CPU package.
pub const PACKAGE_PREFIX: &str = "cpu.package.";
/// Leads the id of every logical CPU.
pub const CORE_PREFIX: &str = "cpu.core.";

/// Logical CPU `cpu`, the kernel's `cpuN`.
#[must_use]
pub fn cpu_core(cpu: u32) -> EntityId {
    format!("{CORE_PREFIX}{cpu}").into()
}

/// The scope of a logical CPU, and of a physical core inside a package.
#[must_use]
pub fn scope_core(core: u32) -> Scope {
    format!("core:{core}").into()
}

#[must_use]
pub fn cpu_package(package: u32) -> EntityId {
    format!("{PACKAGE_PREFIX}{package}").into()
}

#[must_use]
pub fn scope_package(package: u32) -> Scope {
    format!("package:{package}").into()
}

/// A GPU by its UUID, never by its place in a list.
#[must_use]
pub fn gpu(uuid: &str) -> EntityId {
    format!("{GPU_PREFIX}{uuid}").into()
}

/// The UUID in a GPU's id.
#[must_use]
pub fn gpu_uuid(entity: &EntityId) -> Option<&str> {
    entity.as_str().strip_prefix(GPU_PREFIX)
}

#[must_use]
pub fn scope_gpu_fan(fan: u32) -> Scope {
    format!("fan:{fan}").into()
}

/// A block device by its number, which no other has within a boot.
#[must_use]
pub fn block_device(major: u32, minor: u32) -> EntityId {
    format!("blockdev:{major}:{minor}").into()
}

/// A mounted filesystem by its mount namespace and mount id.
#[must_use]
pub fn filesystem(mount_namespace: &str, mount_id: u64) -> EntityId {
    format!("fs:{mount_namespace}:{mount_id}").into()
}

/// An interface by its network namespace and number.
#[must_use]
pub fn network_interface(net_namespace: &str, ifindex: u32) -> EntityId {
    format!("netif:{net_namespace}:{ifindex}").into()
}

/// What a sensor tells of itself (a thermal zone's type and trip points),
/// below the entity it measures.
#[must_use]
pub fn sensor(adapter: &str, device: &str, channel: &str) -> EntityId {
    format!("sensor:{adapter}:{device}:{channel}").into()
}

/// A fan of the machine.
#[must_use]
pub fn fan(adapter: &str, device: &str, channel: &str) -> EntityId {
    format!("fan:{adapter}:{device}:{channel}").into()
}

/// A powercap domain.
#[must_use]
pub fn power_domain(domain: &str) -> EntityId {
    format!("power:{domain}").into()
}

/// Characters of the UUID a GPU without an index is labelled by.
const SHORT_UUID_CHARS: usize = 8;
const MAX_GPU_LABEL_BYTES: usize = 128;

/// `GPU 0` by the driver's index, else `GPU 1a2b3c4d` from the UUID.
#[must_use]
pub fn gpu_label(gpu: &EntityId, index: Option<u64>) -> String {
    if let Some(index) = index {
        return format!("GPU {index}");
    }
    let uuid = gpu_uuid(gpu).unwrap_or_else(|| gpu.as_str());
    let short: String = uuid
        .strip_prefix("GPU-")
        .unwrap_or(uuid)
        .chars()
        .take(SHORT_UUID_CHARS)
        .collect();
    sanitize_display(&format!("GPU {short}"), MAX_GPU_LABEL_BYTES)
}

/// `RTX 5080` of `NVIDIA GeForce RTX 5080`, `GB10` of `NVIDIA GB10`: a GPU's
/// model without the maker's and the product line's words, so a narrow
/// place still tells two GPUs apart (D-122).
fn short_gpu_model(name: &str) -> &str {
    let name = name.trim();
    let name = name.strip_prefix("NVIDIA ").unwrap_or(name);
    name.strip_prefix("GeForce ").unwrap_or(name).trim()
}

/// `GPU 0 · RTX 5080`: a GPU's label with its short model; the label alone
/// when the model is unknown.
#[must_use]
pub fn gpu_with_model(label: &str, name: &str) -> String {
    match short_gpu_model(name) {
        "" => label.to_owned(),
        model => format!("{label} · {model}"),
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
    /// What the maker calls a drive.
    pub const MODEL: &str = "model";
    /// The `PCIe` link of a drive as it is now (`Gen5 x4`).
    pub const PCIE_LINK: &str = "pcie_link";
    pub const IFNAME: &str = "ifname";
    /// Of a network interface, in Mb/s; absent without a link.
    pub const LINK_SPEED: &str = "link_speed";
    pub const OPERSTATE: &str = "operstate";
    // The machine and what it runs (D-167).
    /// Its maker and model, or its mainboard's.
    pub const PRODUCT: &str = "product";
    /// The firmware's version and date (`5.36_0ACUM028 2026-09-04`).
    pub const FIRMWARE: &str = "firmware";
    pub const OPERATING_SYSTEM: &str = "operating_system";
    /// The release of NVIDIA's software for a DGX (`7.6.0`).
    pub const DGX_RELEASE: &str = "dgx_release";
    /// An update asks for a restart.
    pub const RESTART_REQUIRED: &str = "restart_required";
    /// How the CPUs' clocks are steered (`performance`), and by which driver.
    pub const CPU_GOVERNOR: &str = "cpu_governor";
    pub const CPU_FREQUENCY_DRIVER: &str = "cpu_frequency_driver";
    pub const CLK_TCK: &str = "clk_tck";
    pub const CPU_MODEL: &str = "cpu_model";
    pub const PHYSICAL_PACKAGE: &str = "physical_package";
    /// The physical core of its package a logical CPU is on.
    pub const CORE_ID: &str = "core_id";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gpu_is_labelled_by_its_index_or_else_by_its_uuid() {
        let indexed = Entity::new(gpu("GPU-1a2b3c4d-5e6f"), EntityKind::Gpu, "Acme 9000")
            .with(attributes::NVML_INDEX, "0");
        assert_eq!(indexed.gpu_label(), "GPU 0");
        assert_eq!(indexed.parent, Some(HOST.into()));
        assert_eq!(gpu_uuid(&indexed.id), Some("GPU-1a2b3c4d-5e6f"));
        assert_eq!(gpu_label(&indexed.id, None), "GPU 1a2b3c4d");
        assert_eq!(gpu_label(&"gpu:\u{7}x".into(), None), "GPU x");
    }

    /// A GPU reads by its label and short model, so `GPU 0` and `GPU 1`
    /// tell which card each is (D-122).
    #[test]
    fn a_gpu_reads_by_label_and_model() {
        assert_eq!(short_gpu_model("NVIDIA GeForce RTX 5080"), "RTX 5080");
        assert_eq!(short_gpu_model("NVIDIA GB10"), "GB10");
        assert_eq!(short_gpu_model("NVIDIA H100 80GB HBM3"), "H100 80GB HBM3");
        assert_eq!(
            short_gpu_model("Tesla V100-SXM2-16GB"),
            "Tesla V100-SXM2-16GB"
        );
        assert_eq!(
            gpu_with_model("GPU 1", "NVIDIA GeForce RTX 3060"),
            "GPU 1 · RTX 3060"
        );
        assert_eq!(gpu_with_model("GPU 1", ""), "GPU 1");
    }
}
