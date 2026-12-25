//! Pressure stall information (PSI, D-135).
//!
//! For a resource, the share of time tasks stalled waiting for it, as the
//! kernel averages it over its last 10, 60 and 300 seconds
//! (`/proc/pressure/<resource>`). `some` counts the time at least one task
//! stalled, `full` the time every task that was not idle stalled at once.
//! It measures time lost waiting, never how much of the resource is in use:
//! memory can be nearly full with no pressure.

use crate::metric::Metric;

/// A resource the kernel reports stall time for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PressureResource {
    Cpu,
    Memory,
    Io,
}

/// Which tasks a pressure line counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PressureKind {
    /// At least one task stalled.
    Some,
    /// Every task that was not idle stalled at once.
    Full,
}

/// The time a kernel average spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PressureWindow {
    Avg10,
    Avg60,
    Avg300,
}

/// The averages of a pressure line, shortest first.
pub const PRESSURE_WINDOWS: [PressureWindow; 3] = [
    PressureWindow::Avg10,
    PressureWindow::Avg60,
    PressureWindow::Avg300,
];

impl PressureResource {
    pub const ALL: [Self; 3] = [Self::Cpu, Self::Memory, Self::Io];

    /// The file under `/proc/pressure`.
    #[must_use]
    pub const fn kernel_name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Io => "io",
        }
    }

    /// The kinds read for the whole system. The CPU has no `full`: the
    /// kernel defines it only inside a control group and writes zeros for
    /// the system.
    #[must_use]
    pub const fn kinds(self) -> &'static [PressureKind] {
        match self {
            Self::Cpu => &[PressureKind::Some],
            Self::Memory | Self::Io => &[PressureKind::Some, PressureKind::Full],
        }
    }

    /// The metric of one average; `None` for a kind the resource does not
    /// report ([`Self::kinds`]).
    #[must_use]
    pub const fn metric(self, kind: PressureKind, window: PressureWindow) -> Option<Metric> {
        use PressureKind::{Full, Some as SomeTasks};
        use PressureWindow::{Avg10, Avg60, Avg300};
        let metric = match (self, kind, window) {
            (Self::Cpu, SomeTasks, Avg10) => Metric::CpuPressureSomeAvg10,
            (Self::Cpu, SomeTasks, Avg60) => Metric::CpuPressureSomeAvg60,
            (Self::Cpu, SomeTasks, Avg300) => Metric::CpuPressureSomeAvg300,
            (Self::Cpu, Full, _) => return None,
            (Self::Memory, SomeTasks, Avg10) => Metric::MemoryPressureSomeAvg10,
            (Self::Memory, SomeTasks, Avg60) => Metric::MemoryPressureSomeAvg60,
            (Self::Memory, SomeTasks, Avg300) => Metric::MemoryPressureSomeAvg300,
            (Self::Memory, Full, Avg10) => Metric::MemoryPressureFullAvg10,
            (Self::Memory, Full, Avg60) => Metric::MemoryPressureFullAvg60,
            (Self::Memory, Full, Avg300) => Metric::MemoryPressureFullAvg300,
            (Self::Io, SomeTasks, Avg10) => Metric::IoPressureSomeAvg10,
            (Self::Io, SomeTasks, Avg60) => Metric::IoPressureSomeAvg60,
            (Self::Io, SomeTasks, Avg300) => Metric::IoPressureSomeAvg300,
            (Self::Io, Full, Avg10) => Metric::IoPressureFullAvg10,
            (Self::Io, Full, Avg60) => Metric::IoPressureFullAvg60,
            (Self::Io, Full, Avg300) => Metric::IoPressureFullAvg300,
        };
        Some(metric)
    }

    /// Every metric the resource reports: each kind's averages, shortest
    /// first.
    pub fn metrics(self) -> impl Iterator<Item = Metric> {
        self.kinds().iter().flat_map(move |kind| {
            PRESSURE_WINDOWS
                .into_iter()
                .filter_map(move |window| self.metric(*kind, window))
        })
    }
}

impl PressureKind {
    /// The word a pressure line starts with.
    #[must_use]
    pub const fn kernel_name(self) -> &'static str {
        match self {
            Self::Some => "some",
            Self::Full => "full",
        }
    }
}

impl PressureWindow {
    /// The key of the average on a pressure line.
    #[must_use]
    pub const fn kernel_name(self) -> &'static str {
        match self {
            Self::Avg10 => "avg10",
            Self::Avg60 => "avg60",
            Self::Avg300 => "avg300",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metric::Unit;

    /// Every average is a percentage named after its resource, kind and
    /// window as the kernel spells them.
    #[test]
    fn every_average_is_named_as_the_kernel_spells_it() {
        for resource in PressureResource::ALL {
            for kind in resource.kinds() {
                for window in PRESSURE_WINDOWS {
                    let metric = resource.metric(*kind, window).unwrap();
                    let name = format!(
                        "{}.pressure.{}.{}",
                        resource.kernel_name(),
                        kind.kernel_name(),
                        window.kernel_name()
                    );
                    assert_eq!(metric.id(), name);
                    assert_eq!(metric.unit(), Unit::Percent, "{name}");
                }
            }
        }
        assert_eq!(PressureResource::Cpu.metrics().count(), 3);
        assert_eq!(PressureResource::Memory.metrics().count(), 6);
        let whole_cpu = PressureResource::Cpu.metric(PressureKind::Full, PressureWindow::Avg10);
        assert_eq!(whole_cpu, None, "the CPU's `full` says nothing");
    }
}
