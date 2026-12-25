//! What the screen asks of the Manager, and what it is told back.
//!
//! A [`Command`] says what the user wants. The Manager does it, and answers
//! with a [`CommandResult`] only where there is something to tell the user.
//! What cannot be undone was asked on the screen before its command left.

use serde::{Deserialize, Serialize};

use crate::action::Signal;
use crate::identity::{ModuleId, ProcessKey};
use crate::view::{BannerLevel, SessionState};

/// Longest filter in bytes.
pub const MAX_FILTER_BYTES: usize = 256;

/// The views the screen can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    Overview,
    GpuDetail,
    History,
    Settings,
}

impl ViewKind {
    pub const ALL: [Self; 4] = [
        Self::Overview,
        Self::GpuDetail,
        Self::History,
        Self::Settings,
    ];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::GpuDetail => "GPU",
            Self::History => "History",
            Self::Settings => "Settings",
        }
    }
}

/// Process table sort column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    GpuMemory,
    GpuUtil,
    CpuPercent,
    HostMemory,
    Pid,
}

impl SortKey {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::GpuMemory => Self::GpuUtil,
            Self::GpuUtil => Self::CpuPercent,
            Self::CpuPercent => Self::HostMemory,
            Self::HostMemory => Self::Pid,
            Self::Pid => Self::GpuMemory,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::GpuMemory => "GPU memory",
            Self::GpuUtil => "GPU util",
            Self::CpuPercent => "CPU %",
            Self::HostMemory => "RSS",
            Self::Pid => "PID",
        }
    }
}

/// What the user wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Show this view, with its selection, filter, order and bar sizes.
    Show(SessionState),
    /// End a process: the user answered the question for it.
    StopProcess { target: ProcessKey, signal: Signal },
    /// Change a setting, from now on.
    Set(Setting),
    /// Delete these runs from the Process History, its list and its stores.
    /// One that is still running stays.
    DeleteRuns(Vec<ProcessKey>),
    /// Delete every ended run whose name or PID holds `filter`, in any case
    /// (all of them when it is empty). The Manager looks for them in the
    /// whole run list: the screen holds only the newest.
    DeleteAllRuns { filter: String },
}

/// One setting and its new value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    /// The sampling interval in milliseconds.
    Interval(u32),
    /// Whether a panel shows.
    Module { id: ModuleId, shown: bool },
    /// The panels folded away, all of them.
    Folded(Vec<String>),
}

/// What became of a command, in words for the user. At `Info` it happened;
/// anything louder says why it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub about: About,
    pub level: BannerLevel,
    pub text: String,
}

/// What a [`CommandResult`] is about: a later one about the same replaces it
/// on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum About {
    /// The end of this process.
    Stop(ProcessKey),
    /// A changed setting.
    Setting,
    /// The deletion of runs.
    Deletion,
}
