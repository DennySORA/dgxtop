//! Builds the live adapters by their names, with the options they share.

use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{AdapterId, HostId};
use dgxtop_core::naming::adapters;
use dgxtop_core::observation::MAX_CATALOG_PAGE;
use dgxtop_core::ports::TelemetryPort;

use crate::common::{RootedFiles, SystemFiles};

/// Most sources one adapter reports, whatever a broken or hostile tree
/// holds.
pub const MAX_SOURCE_LIMIT: u32 = 2048;

/// Options shared by the live adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterOptions {
    /// Minimum interval between re-probes of an unsupported or
    /// permission-denied capability.
    pub unsupported_probe_ms: u64,
    /// Most sources (1..=[`MAX_SOURCE_LIMIT`]).
    pub max_sources: u32,
    /// Upserts per discovery page and records per read page (1..=256).
    pub page_size: usize,
}

impl Default for AdapterOptions {
    fn default() -> Self {
        Self {
            unsupported_probe_ms: 60_000,
            max_sources: MAX_SOURCE_LIMIT,
            page_size: MAX_CATALOG_PAGE,
        }
    }
}

impl AdapterOptions {
    #[must_use]
    pub fn source_limit(&self) -> u32 {
        self.max_sources.clamp(1, MAX_SOURCE_LIMIT)
    }

    #[must_use]
    pub fn effective_page_size(&self) -> usize {
        self.page_size.clamp(1, MAX_CATALOG_PAGE)
    }
}

/// The live adapter called `name`, reading this host; `None` for any other
/// name.
#[must_use]
pub fn build_live_adapter(
    name: &str,
    clock: Arc<dyn TimeProvider>,
    host_id: HostId,
    options: AdapterOptions,
) -> Option<Box<dyn TelemetryPort>> {
    let files: Arc<dyn SystemFiles> = Arc::new(RootedFiles::host());
    let adapter: Box<dyn TelemetryPort> = match name {
        adapters::PROCFS => Box::new(crate::procfs::ProcfsAdapter::new(
            clock, host_id, files, options,
        )),
        adapters::HWMON => Box::new(crate::hwmon::HwmonAdapter::new(
            clock, host_id, files, &options,
        )),
        adapters::THERMAL => Box::new(crate::thermal::ThermalAdapter::new(
            clock, host_id, files, &options,
        )),
        adapters::POWERCAP => Box::new(crate::powercap::PowercapAdapter::new(
            clock, host_id, files, &options,
        )),
        adapters::NVML => Box::new(crate::nvml::NvmlAdapter::new(clock, host_id)),
        adapters::NETWORK => Box::new(crate::network::NetworkAdapter::new(
            clock, host_id, files, options,
        )),
        adapters::FILESYSTEM => Box::new(crate::filesystem::FilesystemAdapter::new(
            clock, host_id, files, options,
        )),
        _ => return None,
    };
    Some(adapter)
}

/// Typed id of a compiled-in adapter; the names are literals covered by
/// tests, so a failure is a programming error.
pub(crate) fn compile_time_adapter_id(adapter_id: &'static str) -> AdapterId {
    crate::procfs::mechanics::invariant(AdapterId::new(adapter_id), adapter_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_limit_and_page_size_are_clamped() {
        let options = AdapterOptions {
            unsupported_probe_ms: 1,
            max_sources: 0,
            page_size: 0,
        };
        assert_eq!(options.source_limit(), 1);
        assert_eq!(options.effective_page_size(), 1);
        let options = AdapterOptions {
            unsupported_probe_ms: 1,
            max_sources: 100_000,
            page_size: 100_000,
        };
        assert_eq!(options.source_limit(), 2048);
        assert_eq!(options.effective_page_size(), 256);
    }
}
