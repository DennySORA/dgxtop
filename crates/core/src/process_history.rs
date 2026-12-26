//! The process history (D-76).
//!
//! Every GPU process dgxtop saw, as a *run* (one [`ProcessKey`]: a PID with
//! its start time on one boot), with what it ran, where, on which GPUs, when
//! it started and ended and why, and what it used over its life.
//!
//! What it used from moment to moment is recorded with everything else
//! ([`crate::recorded`]).

use serde::{Deserialize, Serialize};

use crate::action::Signal;
use crate::bars::Bar;
use crate::identity::ProcessKey;
use crate::metric::Unit;

/// Runs followed at once (live, probed every cycle).
pub const MAX_LIVE_RUNS: usize = crate::process_probe::MAX_PROBED_PROCESSES;
/// Runs the history lists; the oldest ended ones give way.
pub const MAX_LISTED_RUNS: usize = 512;

/// What a run used. The file knows them by their place: a new one goes to
/// the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RunMetric {
    /// CPU time over wall time, percent of one core.
    Cpu,
    /// Resident memory, bytes.
    Memory,
    /// Utilization summed over its GPUs, percent.
    GpuUtilization,
    /// GPU memory summed over its GPUs, bytes.
    GpuMemory,
    /// Bytes per second it made the storage layer read.
    DiskRead,
    /// Bytes per second it made the storage layer write.
    DiskWrite,
    /// Bytes per second the host received while it ran (not per process:
    /// the kernel does not count traffic per process).
    HostNetworkReceive,
    /// Bytes per second the host sent while it ran.
    HostNetworkTransmit,
    /// Its threads (D-77).
    Threads,
    /// Its descendant processes, at any depth.
    Children,
    /// CPU time of its descendants over wall time (those still running and
    /// those reaped since), percent of one core.
    ChildrenCpu,
    /// Resident memory of its running descendants, bytes.
    ChildrenMemory,
    /// Its memory swapped out, bytes.
    Swap,
    /// Its open file descriptors (readable for one's own processes only).
    OpenFiles,
    /// Its utilization of the first GPU it used (`RunInfo::gpus[0]`),
    /// percent of that GPU (D-120).
    Gpu0Utilization,
    /// The memory it held on that GPU, bytes.
    Gpu0Memory,
    /// That GPU's own utilization while it ran, every process's: what the
    /// run page shows where the driver samples no process (GB10).
    Gpu0Device,
    /// The same of the second GPU it used.
    Gpu1Utilization,
    Gpu1Memory,
    Gpu1Device,
    /// The same of the third.
    Gpu2Utilization,
    Gpu2Memory,
    Gpu2Device,
    /// The same of the fourth.
    Gpu3Utilization,
    Gpu3Memory,
    Gpu3Device,
}

/// What a run's figures of one of its GPUs are (D-120), in the order of
/// each GPU's metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GpuFigure {
    /// Its utilization of the GPU.
    Utilization,
    /// The memory it held on the GPU.
    Memory,
    /// The GPU's own utilization, every process's.
    Device,
}

impl GpuFigure {
    pub const ALL: [Self; 3] = [Self::Utilization, Self::Memory, Self::Device];
}

impl RunMetric {
    pub const ALL: [Self; RUN_METRICS] = [
        Self::Cpu,
        Self::Memory,
        Self::GpuUtilization,
        Self::GpuMemory,
        Self::DiskRead,
        Self::DiskWrite,
        Self::HostNetworkReceive,
        Self::HostNetworkTransmit,
        Self::Threads,
        Self::Children,
        Self::ChildrenCpu,
        Self::ChildrenMemory,
        Self::Swap,
        Self::OpenFiles,
        Self::Gpu0Utilization,
        Self::Gpu0Memory,
        Self::Gpu0Device,
        Self::Gpu1Utilization,
        Self::Gpu1Memory,
        Self::Gpu1Device,
        Self::Gpu2Utilization,
        Self::Gpu2Memory,
        Self::Gpu2Device,
        Self::Gpu3Utilization,
        Self::Gpu3Memory,
        Self::Gpu3Device,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The `figure` of the run's GPU in `slot`, its place in
    /// [`RunInfo::gpus`]; `None` past the GPUs kept apart.
    #[must_use]
    pub const fn of_gpu(slot: usize, figure: GpuFigure) -> Option<Self> {
        if slot >= RUN_GPU_SLOTS {
            return None;
        }
        Some(Self::ALL[SHARED_METRICS + slot * GpuFigure::ALL.len() + figure as usize])
    }

    #[must_use]
    pub const fn unit(self) -> Unit {
        match (self, self.gpu_slot()) {
            (_, Some((_, GpuFigure::Memory)))
            | (Self::Memory | Self::GpuMemory | Self::ChildrenMemory | Self::Swap, _) => {
                Unit::Bytes
            }
            (_, Some(_)) | (Self::Cpu | Self::GpuUtilization | Self::ChildrenCpu, _) => {
                Unit::Percent
            }
            (
                Self::DiskRead
                | Self::DiskWrite
                | Self::HostNetworkReceive
                | Self::HostNetworkTransmit,
                _,
            ) => Unit::BytesPerSecond,
            _ => Unit::Count,
        }
    }

    /// Whether a reading is what it was at that moment, not over the time
    /// since the one before.
    #[must_use]
    pub const fn is_of_a_moment(self) -> bool {
        matches!(self.unit(), Unit::Bytes | Unit::Count)
    }

    /// The slot and figure of the run's GPU this metric is of; `None` for
    /// a metric of the whole run.
    #[must_use]
    pub const fn gpu_slot(self) -> Option<(usize, GpuFigure)> {
        let Some(offset) = self.index().checked_sub(SHARED_METRICS) else {
            return None;
        };
        let figures = GpuFigure::ALL.len();
        Some((offset / figures, GpuFigure::ALL[offset % figures]))
    }
}

/// GPUs whose figures a run keeps apart, in the order it used them
/// (D-120); its sums cover every GPU.
pub const RUN_GPU_SLOTS: usize = 4;
/// The metrics before the GPUs' own.
const SHARED_METRICS: usize = 14;
pub const RUN_METRICS: usize = SHARED_METRICS + GpuFigure::ALL.len() * RUN_GPU_SLOTS;

/// What a run used, metric by metric.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RunFigures([Bar; RUN_METRICS]);

impl RunFigures {
    #[must_use]
    pub const fn of(&self, metric: RunMetric) -> &Bar {
        &self.0[metric.index()]
    }

    pub const fn of_mut(&mut self, metric: RunMetric) -> &mut Bar {
        &mut self.0[metric.index()]
    }
}

/// How a run ended, as far as dgxtop can tell without root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EndCause {
    /// dgxtop sent it this signal, and it ended within a minute.
    SignaledByDgxtop(Signal),
    /// Its wait status says this signal ended it (another process, or the
    /// kernel).
    Signal(u8),
    /// Its wait status says it exited with this code.
    Exit(u8),
    /// The kernel's OOM-kill count rose as it ended: most likely the OOM
    /// killer.
    OutOfMemory,
    /// The driver reported this error of one of its GPUs just before
    /// ([`crate::gpu_error`]).
    GpuError(u16),
    /// It ended without a cause dgxtop could see (its parent reaped it
    /// before a probe).
    NotVisible,
    /// It ended while dgxtop was not running.
    WhileAway,
    /// The host restarted.
    HostRestarted,
}

impl EndCause {
    /// Short text for the list and the detail page.
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::SignaledByDgxtop(signal) => format!("{} by dgxtop", signal.name()),
            Self::Signal(signal) => signal_name(signal).map_or_else(
                || format!("killed by signal {signal}"),
                |name| format!("killed by {name}"),
            ),
            Self::Exit(0) => "exited (code 0)".to_owned(),
            Self::Exit(code) => format!("exited with code {code}"),
            Self::OutOfMemory => "OOM killer (likely)".to_owned(),
            Self::GpuError(code) => format!("GPU error (Xid {code})"),
            Self::NotVisible => "ended".to_owned(),
            Self::WhileAway => "ended while dgxtop was off".to_owned(),
            Self::HostRestarted => "host restarted".to_owned(),
        }
    }

    /// Whether it ended of itself before it was done: it gave an error, it
    /// crashed, or the memory or its GPU failed it.
    #[must_use]
    pub const fn is_failure(self) -> bool {
        match self {
            // More than 128 is what a shell says of a program that a signal
            // ended.
            Self::Exit(code) => !matches!(code, 0 | 129 | 130 | 137 | 143),
            Self::Signal(signal) => matches!(signal, 4 | 6 | 7 | 8 | 11),
            Self::OutOfMemory | Self::GpuError(_) => true,
            Self::SignaledByDgxtop(_)
            | Self::NotVisible
            | Self::WhileAway
            | Self::HostRestarted => false,
        }
    }

    /// Whether something ended the run before it was done: a signal
    /// (dgxtop's, another's or the kernel's) or an error of its GPU.
    #[must_use]
    pub const fn was_killed(self) -> bool {
        matches!(
            self,
            Self::SignaledByDgxtop(_) | Self::Signal(_) | Self::OutOfMemory | Self::GpuError(_)
        )
    }
}

/// The names of the signals that commonly end a process.
#[must_use]
pub const fn signal_name(signal: u8) -> Option<&'static str> {
    Some(match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        15 => "SIGTERM",
        _ => return None,
    })
}

/// When and how a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEnd {
    /// When dgxtop found it ended (within a cycle of the end), UTC.
    pub utc_ns: i64,
    pub cause: EndCause,
}

/// What a run was: kept for as long as the run is listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInfo {
    pub key: ProcessKey,
    pub name: String,
    /// The full command line, cleaned and bounded; empty when unread.
    pub command: String,
    /// The working folder; empty when unread.
    pub cwd: String,
    pub uid: Option<u32>,
    /// The GPUs it used, as labelled when it used them (`GPU 0`), in the
    /// order it first used them: the order of its figures of each GPU
    /// (D-120), so a GPU used later never moves them.
    pub gpus: Vec<String>,
    /// What the probe read of it once, beside its command (D-77).
    pub details: RunDetails,
    /// When it started, UTC.
    pub started_utc_ns: i64,
    /// When dgxtop last saw it, UTC.
    pub last_seen_utc_ns: i64,
    pub end: Option<RunEnd>,
}

/// What a run is beside its command line, read once while it runs (D-77);
/// empty or `None` where unread.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RunDetails {
    /// Its parent when first read: PID and name.
    pub parent_pid: Option<i32>,
    pub parent_name: String,
    /// The program file it runs (readable for one's own processes only).
    pub executable: String,
    /// Its control group (`/user.slice/…`, a container's scope).
    pub cgroup: String,
    /// Its scheduling niceness, -20 to 19.
    pub nice: Option<i8>,
}

impl RunInfo {
    /// Whether it still runs, as far as dgxtop has seen.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        self.end.is_none()
    }

    /// How long it ran (so far, while it runs).
    #[must_use]
    pub fn runtime_ns(&self) -> u64 {
        let until = self.end.map_or(self.last_seen_utc_ns, |end| end.utc_ns);
        u64::try_from(until.saturating_sub(self.started_utc_ns)).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever stopped it knows; what failed of itself is worth a word.
    #[test]
    fn a_run_that_was_stopped_did_not_fail() {
        for failed in [
            EndCause::Exit(1),
            EndCause::Exit(139),
            EndCause::Signal(11),
            EndCause::Signal(6),
            EndCause::OutOfMemory,
            EndCause::GpuError(79),
        ] {
            assert!(failed.is_failure(), "{failed:?}");
        }
        for stopped in [
            EndCause::Exit(0),
            EndCause::Exit(130),
            EndCause::Exit(143),
            EndCause::Signal(15),
            EndCause::Signal(9),
            EndCause::SignaledByDgxtop(Signal::Sigkill),
            EndCause::NotVisible,
            EndCause::HostRestarted,
        ] {
            assert!(!stopped.is_failure(), "{stopped:?}");
        }
    }

    /// Each GPU a run keeps apart has its utilization, memory and the
    /// GPU's own utilization, after the shared metrics, in slot order
    /// (D-120).
    #[test]
    fn each_gpu_slot_has_its_three_figures() {
        assert_eq!(
            RunMetric::of_gpu(0, GpuFigure::Utilization),
            Some(RunMetric::Gpu0Utilization)
        );
        assert_eq!(
            RunMetric::of_gpu(1, GpuFigure::Memory),
            Some(RunMetric::Gpu1Memory)
        );
        assert_eq!(
            RunMetric::of_gpu(3, GpuFigure::Device),
            Some(RunMetric::Gpu3Device)
        );
        assert_eq!(RunMetric::of_gpu(RUN_GPU_SLOTS, GpuFigure::Memory), None);
        assert_eq!(RunMetric::Gpu3Device.index(), RUN_METRICS - 1);
        for (index, metric) in RunMetric::ALL.iter().enumerate() {
            assert_eq!(metric.index(), index, "{metric:?}");
            if let Some((slot, figure)) = metric.gpu_slot() {
                assert_eq!(RunMetric::of_gpu(slot, figure), Some(*metric));
            }
        }
        assert_eq!(RunMetric::OpenFiles.gpu_slot(), None);
        assert_eq!(
            RunMetric::Gpu2Memory.gpu_slot(),
            Some((2, GpuFigure::Memory))
        );
    }

    #[test]
    fn end_causes_read_as_text() {
        assert_eq!(
            EndCause::SignaledByDgxtop(Signal::Sigkill).text(),
            "SIGKILL by dgxtop"
        );
        assert_eq!(EndCause::Signal(9).text(), "killed by SIGKILL");
        assert_eq!(EndCause::Signal(40).text(), "killed by signal 40");
        assert_eq!(EndCause::Exit(1).text(), "exited with code 1");
        assert_eq!(EndCause::Exit(0).text(), "exited (code 0)");
        assert_eq!(EndCause::GpuError(31).text(), "GPU error (Xid 31)");
        assert!(EndCause::OutOfMemory.was_killed());
        assert!(!EndCause::NotVisible.was_killed());
    }
}
