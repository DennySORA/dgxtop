//! What the screen asks of the Manager, and what it is told back.
//!
//! A [`Command`] says what the user wants. The Manager does it, and answers
//! with a [`CommandResult`] only where there is something to tell the user.
//! What cannot be undone was asked on the screen before its command left.

use serde::{Deserialize, Serialize};

use crate::action::{Signal, Stopping};
use crate::config::{Motion, OverviewPanel, Theme};
use crate::identity::ProcessKey;
use crate::view::{BannerLevel, SessionState};

/// Longest filter in bytes.
pub const MAX_FILTER_BYTES: usize = 256;

/// The views the screen can show.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    #[default]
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

/// What the user wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Read for this view: its run, its filter and its bar sizes.
    Show(SessionState),
    /// End a process: the user answered the question for it.
    StopProcess { target: ProcessKey, signal: Signal },
    /// Change a setting, from now on and for the next runs.
    Set(Setting),
    /// Delete these runs from the Process History, its list and its stores.
    /// One that is still running stays.
    DeleteRuns(Vec<ProcessKey>),
    /// Delete every ended run whose name or PID holds `filter`, in any case
    /// (all of them when it is empty). The Manager looks for them in the
    /// whole run list: the screen holds only the newest.
    DeleteAllRuns { filter: String },
}

/// One of the [`Settings`](crate::config::Settings) and its new value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    /// Milliseconds between two readings.
    Interval(u32),
    GpuEnabled(bool),
    ArchiveEnabled(bool),
    Stopping(Stopping),
    Theme(Theme),
    Motion(Motion),
    /// Whether a panel shows on the Overview.
    Panel(OverviewPanel, bool),
    /// The panels folded away, all of them.
    Folded(Vec<&'static str>),
    /// Network interfaces shown at most.
    NetworkRows(u32),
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
