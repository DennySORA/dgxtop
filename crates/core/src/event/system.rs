//! What the system itself writes down about its trouble, and the store of
//! the events (D-177).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Logged;
use super::figures::{Moment, Survived};
use super::log::LogChanges;
use crate::errors::InfraError;

/// Who wrote a line, and what about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineOf {
    Kernel,
    /// A daemon that decodes the errors of the hardware.
    HardwareWatch,
    JournalStarted,
    /// The last thing of a boot that ends as it should.
    JournalStopped,
    UnitFailed,
    /// systemd ended a program for the memory's sake.
    MemoryWatch,
}

/// One line of the system's journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemLine {
    pub at_ms: i64,
    pub boot: String,
    pub of: LineOf,
    /// 0 is an emergency, 3 an error, 7 talk.
    pub priority: u8,
    pub unit: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemLines {
    pub lines: Vec<SystemLine>,
    /// Where the next reading goes on.
    pub cursor: Option<String>,
}

/// What a drive counts of its own trouble.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveCounters {
    pub name: String,
    /// The same drive has the same one in any slot.
    pub serial: String,
    pub power_cycles: u64,
    /// How often its power went without a word before.
    pub unsafe_stops: u64,
    pub media_errors: u64,
}

/// The journal, the drives and the dumps of a crash.
pub trait SystemLog: Send {
    /// The lines after `cursor`, or all there are.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the journal cannot be read.
    fn after(&mut self, cursor: Option<&str>) -> Result<SystemLines, InfraError>;
    /// The last lines of `boot`, whoever wrote them, with their times.
    fn end_of(&mut self, boot: &str) -> Vec<(i64, String)>;
    /// Empty where no drive tells or nobody may ask.
    fn drives(&mut self) -> Vec<DriveCounters>;
    /// The end of what a kernel that crashed left behind since `from_ms`.
    fn crash_dump(&mut self, from_ms: i64) -> Vec<String>;
}

/// The boot that is being read.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BootSeen {
    pub id: String,
    /// It was shut down as it should be.
    pub is_closed: bool,
    pub last_ms: i64,
    /// The last serious trouble in it: when, and the id of its kind.
    pub trouble: Option<(i64, String)>,
}

/// What is known from one run to the next beside the events.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub cursor: Option<String>,
    pub boot: BootSeen,
    pub survived: Survived,
    /// Up to when the black box was counted to that.
    pub stood_ms: i64,
    pub drives: Vec<DriveCounters>,
    /// When dgxtop was last closed, and not cut off.
    pub closed_ms: i64,
    /// Boot IDs and numbers of stops seen only by the recorder, so a
    /// returning journal can confirm them without creating another copy.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provisional_stops: BTreeMap<String, i64>,
    /// Beginning of an interruption of a previously readable journal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outage_ms: Option<i64>,
}

/// Everything the store has.
#[derive(Debug, Clone, Default)]
pub struct StoredEvents {
    pub events: Vec<Logged>,
    pub progress: Progress,
    /// The black box, the earliest moment first.
    pub moments: Vec<Moment>,
}

/// The file of the events.
pub trait EventStore: Send {
    /// # Errors
    ///
    /// Returns an `InfraError` when the file cannot be read.
    fn load(&mut self) -> Result<StoredEvents, InfraError>;
    /// Writes `moment` so that it is there after the power went, and lets go
    /// those before `from_ms`.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when it was not written.
    fn keep(&mut self, moment: &Moment, from_ms: i64) -> Result<(), InfraError>;
    /// # Errors
    ///
    /// Returns an `InfraError` when nothing was written.
    fn save(&mut self, changes: &LogChanges, progress: &Progress) -> Result<(), InfraError>;
}
