//! Independent readers for the short power trace. Neither a slow board
//! refresh nor a stuck GPU driver should hold up the package counters.

use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::{NANOS_PER_MILLI, NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::event::power::Frame;
use dgxtop_core::reading::Missing;

use crate::files::Root;
use crate::hwmon::{clusters::Clusters, rails::Rails};
pub use crate::nvml::GpuReader;
use crate::powercap::quick::Package;

pub(crate) fn frame(clock: &dyn TimeProvider) -> Frame {
    let millis = clock.now_utc_ns() / i128::from(NANOS_PER_MILLI);
    Frame {
        at_ms: i64::try_from(millis).unwrap_or_default(),
        ..Frame::default()
    }
}

pub(crate) const fn why(error: Missing) -> &'static str {
    match error {
        Missing::PermissionDenied => "permission denied",
        Missing::Unsupported => "not supported",
        Missing::Removed => "device removed",
        Missing::Invalid => "invalid reading",
        Missing::TimedOut => "timed out",
        _ => "read failed",
    }
}

/// The CPU package counters or, where available, the two GB10 clusters.
pub struct HostReader {
    clock: Arc<dyn TimeProvider>,
    packages: Vec<Package>,
    clusters: Option<Clusters>,
    limits_due_ns: u64,
    buffer: Vec<u8>,
}

impl fmt::Debug for HostReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostReader")
            .field("packages", &self.packages)
            .field("clusters", &self.clusters)
            .finish_non_exhaustive()
    }
}

impl HostReader {
    #[must_use]
    pub fn new(clock: Arc<dyn TimeProvider>) -> Self {
        let root = Root::host();
        let packages = Package::all(&root);
        let clusters = if packages.is_empty() {
            Clusters::find(&root)
        } else {
            None
        };
        Self {
            clock,
            packages,
            clusters,
            limits_due_ns: 0,
            buffer: Vec::new(),
        }
    }

    /// The interval of each energy-derived reading comes from the boot clock.
    pub fn read(&mut self) -> Frame {
        let mut reading = frame(&*self.clock);
        let now_ns = self.clock.now_boot_ns();
        let limits_due = now_ns >= self.limits_due_ns;
        if limits_due {
            self.limits_due_ns = now_ns.saturating_add(NANOS_PER_SECOND);
        }
        for package in &mut self.packages {
            package.read(&mut reading, &mut self.buffer, &*self.clock, limits_due);
        }
        if let Some(clusters) = &mut self.clusters {
            clusters.read(&mut reading, &mut self.buffer);
        } else if self.packages.is_empty() {
            reading.issues.push("No CPU power sensor".to_owned());
        }
        reading
    }
}

/// Read the board's voltage channels and latched alarms independently.
pub struct BoardReader {
    clock: Arc<dyn TimeProvider>,
    rails: Rails,
}

impl fmt::Debug for BoardReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoardReader")
            .field("rails", &self.rails)
            .finish_non_exhaustive()
    }
}

impl BoardReader {
    #[must_use]
    pub fn new(clock: Arc<dyn TimeProvider>) -> Self {
        Self {
            clock,
            rails: Rails::new(&Root::host()),
        }
    }

    /// Timestamp when the values became available. Some chips can take a
    /// full polling period to refresh even one of their channels.
    pub fn read(&mut self) -> Frame {
        let mut issues = Vec::new();
        let rails = self.rails.poll(&mut issues);
        Frame {
            rails,
            issues,
            ..frame(&*self.clock)
        }
    }
}
