//! What the system itself writes down about its trouble, and the store of
//! the events (D-177).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Logged;
use super::figures::{Moment, Survived};
use super::log::LogChanges;
use super::timeline::Window;
use super::trace::Versions;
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
    /// Optional local records of power policy changes. Keeping this cursor
    /// separate lets existing installations recover historical transitions
    /// without re-numbering incidents or advancing the crash recorder.
    fn power_after(&mut self, _cursor: Option<&str>) -> SystemLines {
        SystemLines::default()
    }
    /// The last lines of `boot`, whoever wrote them, with their times.
    fn end_of(&mut self, boot: &str) -> Vec<(i64, String)>;
    /// Empty where no drive tells or nobody may ask.
    fn drives(&mut self) -> Vec<DriveCounters>;
    /// The end of what a kernel that crashed left behind since `from_ms`.
    fn crash_dump(&mut self, from_ms: i64) -> Vec<String>;
}

/// The standstill or crash that is still told of: what the system says next
/// of it belongs to the same event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Incident {
    pub number: i64,
    pub last_ms: i64,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incident: Option<Incident>,
    #[serde(skip_serializing_if = "Versions::is_empty")]
    pub versions: Versions,
}

/// A boot that ended, of which lines can still come: after a sudden stop the
/// journal mixes its last ones with the first of the next boot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EndedBoot {
    pub boot: BootSeen,
    /// The event that tells of its end.
    pub number: i64,
}

/// Last observed limits in a single boot. An absent device keeps its last
/// value so a GPU coming back from another driver can still be compared.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitBaseline {
    pub boot: String,
    pub readings: BTreeMap<String, (i64, f64)>,
    /// Model names in the order of a journal snapshot, where available.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

/// What is known from one run to the next beside the events.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// How the journal was understood. After a change it is read again, so
    /// that what happened before is told as well as what comes.
    pub rules: u32,
    pub cursor: Option<String>,
    pub boot: BootSeen,
    /// The last ones before it, the earliest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<EndedBoot>,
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
    pub limits: LimitBaseline,
    pub journal_limits: LimitBaseline,
    pub limit_cursor: Option<String>,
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
    /// What is still there of `window`, the earliest first: every value and
    /// the programs only where `is_full`, for they take long to read.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the file cannot be read.
    fn moments(&mut self, window: Window, is_full: bool) -> Result<Vec<Moment>, InfraError>;
    /// # Errors
    ///
    /// Returns an `InfraError` when nothing was written.
    fn save(&mut self, changes: &LogChanges, progress: &Progress) -> Result<(), InfraError>;
}
