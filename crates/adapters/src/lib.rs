//! # dgxtop-adapters
//!
//! What dgxtop reads of the host, one [`Adapter`] for each interface, and
//! apart from them [`process_action`], the only code that signals a process.

pub mod files;
pub mod filesystem;
pub mod hwmon;
pub mod network;
pub mod nvml;
pub mod power;
pub mod powercap;
pub mod process_action;
pub mod procfs;
pub mod replay;
mod rows;
pub mod system_log;
pub mod thermal;
mod told;

use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::reading::{Adapter, AdapterId};

use crate::files::Root;

/// What reads this host for `adapter`; `None` for a recording, which is
/// none of this host.
#[must_use]
pub fn live(adapter: AdapterId, clock: Arc<dyn TimeProvider>) -> Option<Box<dyn Adapter>> {
    let root = Root::host();
    Some(match adapter {
        AdapterId::Procfs => Box::new(procfs::Procfs::new(root, clock)),
        AdapterId::Hwmon => Box::new(hwmon::Hwmon::new(root, clock)),
        AdapterId::Thermal => Box::new(thermal::Thermal::new(root, clock)),
        AdapterId::Powercap => Box::new(powercap::Powercap::new(root, clock)),
        AdapterId::Nvml => Box::new(nvml::Nvml::new(root, clock)),
        AdapterId::Network => Box::new(network::Network::new(root, clock)),
        AdapterId::Filesystem => Box::new(filesystem::Filesystem::new(root, clock)),
        AdapterId::Replay => return None,
    })
}
