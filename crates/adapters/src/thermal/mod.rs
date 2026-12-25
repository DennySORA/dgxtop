//! Linux thermal-zone adapter (`/sys/class/thermal`).
//!
//! Emits one `mdegC` gauge per mapped zone in read group `fast`.
//! `x86_pkg_temp` maps to `cpu.temperature.package` only on single-package
//! hosts with a single such zone, with confirmed origin `x86_pkg_therm:0`
//! (the same physical sensor as coretemp `Package id 0`, so the collector
//! treats both as aliases); `SoC` zones map to `soc.temperature`, GB10's ACPI
//! zones by path (D-68); every other zone is not catalogued (D-92). Trip
//! points are bounded entity attributes; a `disabled` zone is unsupported
//! (re-probed with throttling).

mod profile;
mod scan;

use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::HostId;
use dgxtop_core::naming;

use self::scan::ThermalScanner;
use crate::common::SystemFiles;
use crate::hwmon::engine::{SysfsAdapter, sysfs_telemetry_port};
use crate::registry::{AdapterOptions, compile_time_adapter_id};

/// Thermal-zone telemetry adapter.
pub struct ThermalAdapter {
    inner: SysfsAdapter<ThermalScanner>,
}

impl std::fmt::Debug for ThermalAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ThermalAdapter")
            .finish_non_exhaustive()
    }
}

impl ThermalAdapter {
    /// `files` is rooted at `/` in production and at a fake tree in tests.
    pub fn new(
        clock: Arc<dyn TimeProvider>,
        host_id: HostId,
        files: Arc<dyn SystemFiles>,
        options: &AdapterOptions,
    ) -> Self {
        Self {
            inner: SysfsAdapter::new(
                compile_time_adapter_id(naming::adapters::THERMAL),
                clock,
                host_id,
                files,
                options,
                ThermalScanner::new(),
            ),
        }
    }

    /// Number of currently catalogued sources.
    #[must_use]
    pub fn source_count(&self) -> usize {
        self.inner.source_count()
    }
}

sysfs_telemetry_port!(ThermalAdapter);
