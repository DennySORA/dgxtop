//! What went wrong with the machine (D-177).
//!
//! The events, how long each kind is kept, the machine's last minutes before
//! one ([`figures`]) and what they say about the part to blame ([`clues`]).

pub mod clues;
pub mod comparison;
pub mod evidence;
pub mod figures;
pub mod folds;
pub mod limits_before;
pub mod log;
pub mod package;
pub mod power;
pub mod problems;
pub mod report;
pub mod system;
pub mod timeline;
pub mod trace;

use serde::{Deserialize, Serialize};

use self::clues::Clue;
use self::figures::Record;
use self::folds::Fold;
use self::problems::Problem;
use self::trace::{Trace, Versions};

/// Lines kept with an event at most, and the bytes of one.
pub const MOST_LINES: usize = 48;
pub const LINE_BYTES: usize = 400;
/// What a stop's summary says after what it was: another time every time.
const AWAY: &str = ", back after ";
/// Words of a line that tells of a failure, in small letters, or how they
/// begin.
pub const FAILURES: [&str; 24] = [
    "fail",
    "error",
    "assert",
    "invalid",
    "mismatch",
    "unable",
    "cannot",
    "can't",
    "could not",
    "timeout",
    "timed out",
    "unknown symbol",
    "disagrees",
    "fallen off",
    "corrupt",
    "refus",
    "denied",
    "non-zero usage",
    "warning",
    "not responding",
    "stuck",
    "out of memory",
    "not called",
    "none of the nvidia",
];
/// How the kernel names the place it was in: on x86, and on arm.
const PLACES: [&str; 2] = ["RIP: ", "pc : "];
/// Who wrote a line of a boot's end, where the kernel did.
const THE_KERNEL: &str = "kernel: ";

/// Where an event is looked for: each has one place alone (D-182).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventClass {
    /// The machine went down, or stood still.
    Crashes,
    Gpu,
    /// The other parts, and what the kernel says that has no kind here.
    Hardware,
    Programs,
}

impl EventClass {
    pub const ALL: [Self; 4] = [Self::Crashes, Self::Gpu, Self::Hardware, Self::Programs];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Crashes => "Crashes & hangs",
            Self::Gpu => "GPU & driver",
            Self::Hardware => "Hardware & kernel",
            Self::Programs => "Apps & services",
        }
    }
}

/// How long the events of a kind are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    Forever,
    Days(u16),
}

impl Keep {
    #[must_use]
    pub fn words(self) -> String {
        match self {
            Self::Forever => "for good".to_owned(),
            Self::Days(days) => format!("{days} days"),
        }
    }
}

struct Facts {
    id: &'static str,
    title: &'static str,
    class: EventClass,
    keep: Keep,
    /// The owner should hear of it.
    is_serious: bool,
    meaning: &'static str,
}

macro_rules! kinds {
    ($($name:ident = $id:literal, $class:ident, $keep:expr, $serious:literal, $title:literal,
        $meaning:literal;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum EventKind {
            $($name,)+
        }

        impl EventKind {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];

            const fn facts(self) -> Facts {
                match self {
                    $(Self::$name => Facts {
                        id: $id,
                        title: $title,
                        class: EventClass::$class,
                        keep: $keep,
                        is_serious: $serious,
                        meaning: $meaning,
                    },)+
                }
            }
        }
    };
}

kinds! {
    SuddenStop = "sudden_stop", Crashes, Keep::Forever, true, "sudden stop",
        "The machine stopped without shutting down: the power went, it was reset, or it froze.";
    KernelCrash = "kernel_crash", Crashes, Keep::Forever, true, "kernel crash",
        "The kernel itself failed: a driver's mistake, or memory or a CPU that computes wrongly.";
    Lockup = "lockup", Crashes, Keep::Forever, true, "standstill",
        "A CPU or a task did not go on for long: a driver, a drive that does not answer, or a CPU that is not stable.";
    Restart = "restart", Crashes, Keep::Days(365), false, "restart",
        "The machine was shut down properly and started again.";
    CpuError = "cpu_error", Hardware, Keep::Forever, true, "CPU error",
        "The CPU found an error in itself (machine check). Several of them, or several on one core, mean that it is not stable.";
    MemoryError = "memory_error", Hardware, Keep::Forever, true, "memory error",
        "The RAM gave back something else than what was written. A memory test tells which module it is.";
    HardwareError = "hardware_error", Hardware, Keep::Forever, true, "hardware error",
        "The firmware or the kernel reported a part that failed.";
    VoltageOff = "voltage_off", Hardware, Keep::Forever, true, "voltage off",
        "A supply rail left its expected range or the board reported an alarm. A latched alarm can outlast a dip.";
    PowerLimit = "power_limit", Hardware, Keep::Forever, false, "power limit changed",
        "A measured CPU or GPU power limit changed. Check the new watts against the intended setting. Nearby system activity is context, not proof of the cause.";
    DriveError = "drive_error", Hardware, Keep::Forever, true, "drive error",
        "A drive did not answer or could not read or write. Save its data and check it and its cable.";
    FileSystemError = "file_system_error", Hardware, Keep::Forever, true, "file system error",
        "What a drive holds does not fit together: often after a sudden stop, or a drive that fails.";
    PcieError = "pcie_error", Hardware, Keep::Days(90), false, "PCIe error",
        "The connection to a card or a drive had errors that were corrected. Many of them mean a bad slot, riser or contact.";
    CpuHeat = "cpu_heat", Hardware, Keep::Days(90), false, "CPU too warm",
        "The CPU was slowed down because it was too warm: check its cooler.";
    GpuFailure = "gpu_failure", Gpu, Keep::Forever, true, "GPU failure",
        "The driver reported an error of the GPU itself.";
    DriverError = "driver_error", Gpu, Keep::Days(90), false, "driver error",
        "The GPU's driver reported an error of its own. Some do no harm; before a standstill or a crash they are its first signs.";
    GpuProgramError = "gpu_program_error", Gpu, Keep::Days(90), false, "GPU program error",
        "A program's own work on the GPU failed; the GPU is well.";
    GpuHeldBack = "gpu_held_back", Gpu, Keep::Days(90), false, "GPU held back",
        "The GPU was slowed down by its heat or by the power supply.";
    OutOfMemory = "out_of_memory", Programs, Keep::Forever, true, "out of memory",
        "The RAM was full and the kernel ended a program to go on.";
    ProgramCrash = "program_crash", Programs, Keep::Days(30), false, "program crash",
        "A program used memory it must not use and was ended. Many different programs that crash mean bad RAM or a CPU that is not stable.";
    ServiceFailure = "service_failure", Programs, Keep::Days(30), false, "service failed",
        "A service of the system ended with an error; its own log says why.";
    KernelMessage = "kernel_message", Hardware, Keep::Days(30), false, "kernel message",
        "The kernel reported an error that has no kind of its own here.";
}

impl EventKind {
    /// Its name in files and documents.
    #[must_use]
    pub const fn id(self) -> &'static str {
        self.facts().id
    }

    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|kind| kind.id() == id)
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        self.facts().title
    }

    /// What it means and what helps.
    #[must_use]
    pub const fn meaning(self) -> &'static str {
        self.facts().meaning
    }

    #[must_use]
    pub const fn class(self) -> EventClass {
        self.facts().class
    }

    #[must_use]
    pub const fn keep(self) -> Keep {
        self.facts().keep
    }

    #[must_use]
    pub const fn is_serious(self) -> bool {
        self.facts().is_serious
    }

    /// Whether one is told of together with the same one shortly before.
    #[must_use]
    pub const fn is_counted(self) -> bool {
        !matches!(self, Self::SuddenStop | Self::Restart | Self::PowerLimit)
    }

    /// Whether it is looked into where it happened, who took part and what
    /// was measured just before it (D-181).
    #[must_use]
    pub const fn is_examined(self) -> bool {
        matches!(self, Self::Lockup | Self::KernelCrash | Self::DriverError)
    }
}

/// How often the memory of a GPU was nearly full when it happened (D-181).
/// What is so each time is more than chance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FullMemory {
    pub times: u32,
    /// How often it was measured then.
    pub of: u32,
}

/// Two actual readings of a power limit. The write may be anywhere between
/// them, particularly when a GPU was unavailable to the host in between.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitChange {
    #[serde(default)]
    pub boot: String,
    pub id: String,
    pub before_w: f64,
    pub after_w: f64,
    pub previous_ms: i64,
    pub observed_ms: i64,
    pub source: String,
}

/// Something that happened to the machine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// When it happened first and last, and how often until then. A stop
    /// lasts until the machine is back.
    pub at_ms: i64,
    pub last_ms: i64,
    pub times: u32,
    /// What it happened to: `sdb`, `GPU 0`, a program.
    pub subject: String,
    pub summary: String,
    /// What the system wrote about it.
    pub lines: Vec<String>,
    /// What speaks for one part or another.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clues: Vec<Clue>,
    /// The machine's last minutes before it, where dgxtop watched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<Record>,
    /// A boot-specific trace recovered independently of the journal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<std::sync::Arc<power::Trace>>,
    /// Where the kernel or a driver stood, as its report says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace: Option<Trace>,
    #[serde(skip_serializing_if = "Versions::is_empty")]
    pub versions: Versions,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_memory_full: Option<FullMemory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_change: Option<LimitChange>,
}

impl Event {
    #[must_use]
    pub fn new(at_ms: i64, subject: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            at_ms,
            last_ms: at_ms,
            times: 1,
            subject: subject.into(),
            summary: summary.into(),
            ..Self::default()
        }
    }

    /// Adds a line that says what no other one says: numbers alone are
    /// nothing new.
    pub fn add_new_line(&mut self, line: &str) {
        let words = || log::without_numbers(line);
        if !self
            .lines
            .iter()
            .any(|it| log::without_numbers(it).eq(words()))
        {
            self.add_line(line);
        }
    }

    /// The summary without for how long the machine was away: what equal
    /// stops have in common.
    #[must_use]
    pub fn how(&self) -> &str {
        let summary = self.summary.as_str();
        summary.split_once(AWAY).map_or(summary, |(how, _)| how)
    }

    /// What finds the reports of others about the same trouble.
    #[must_use]
    pub fn search(&self, kind: EventKind) -> Option<String> {
        let of_the_trace = self.trace.as_ref().and_then(Trace::search);
        of_the_trace.or_else(|| {
            let lines = self.lines.iter().map(String::as_str);
            self.is_of_the_driver(kind)
                .then(|| trace::names_in(lines))?
        })
    }

    /// Where NVIDIA wants to hear of it, if its driver takes part.
    #[must_use]
    pub fn tracker(&self, kind: EventKind) -> Option<&'static str> {
        self.is_of_the_driver(kind).then(|| self.versions.tracker())
    }

    /// Whether NVIDIA's driver reported it, or stood in it.
    #[must_use]
    pub fn is_of_the_driver(&self, kind: EventKind) -> bool {
        let is_reported = kind == EventKind::DriverError && self.subject.starts_with(trace::NVIDIA);
        is_reported || self.trace.as_ref().is_some_and(Trace::is_of_nvidia)
    }

    /// The lines that say what went wrong, which a person reads: each once,
    /// however often it came. The others are for a program that looks for the
    /// cause (D-182).
    #[must_use]
    pub fn telling_lines(&self, kind: EventKind) -> Vec<&str> {
        if kind == EventKind::PowerLimit {
            return self.lines.iter().map(String::as_str).collect();
        }
        // The last words of a boot are of whoever happened to speak.
        let is_of_everyone = matches!(kind, EventKind::SuddenStop | EventKind::Restart);
        let is_telling = |line: &&str| {
            let is_heard = !is_of_everyone || line.starts_with(THE_KERNEL);
            let is_place = PLACES.iter().any(|place| line.trim().starts_with(place));
            is_heard && (is_place || says_a_failure(line))
        };
        let mut told: Vec<&str> = Vec::new();
        for line in self.lines.iter().map(String::as_str).filter(is_telling) {
            let is_new = |it: &&str| !log::without_numbers(it).eq(log::without_numbers(line));
            if told.iter().all(is_new) {
                told.push(line);
            }
        }
        told
    }

    /// Adds a line of the system's, unless there are enough.
    pub fn add_line(&mut self, line: &str) {
        if self.lines.len() < MOST_LINES {
            let line = crate::text::sanitize_display(line, LINE_BYTES);
            self.lines.push(line);
        }
    }
}

/// An event with its number and its kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Logged {
    pub number: i64,
    pub kind: EventKind,
    pub event: Event,
}

/// What the screen shows of the events.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EventsView {
    /// The latest first.
    pub events: Vec<Logged>,
    /// Each trouble among them once.
    pub problems: Vec<Problem>,
    /// What the pages list of those.
    pub folds: Vec<Fold>,
    /// Compact summaries of the machine's stops, shared across draws.
    pub comparison: comparison::History,
    /// Why what the system writes down cannot be read.
    pub trouble: Option<String>,
    /// The journal was read to its end.
    pub is_ready: bool,
}

/// Whether the words of `line` tell of a failure.
#[must_use]
pub fn says_a_failure(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    FAILURES.iter().any(|words| line.contains(words))
}

/// `once`, `twice`, `9 times`
#[must_use]
pub fn times_words(times: u64) -> String {
    match times {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        times => format!("{times} times"),
    }
}

/// `26 s`, `11 min`, `5 h 12 min`, `3 days`
#[must_use]
pub fn span_words(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match (seconds / 3_600, seconds / 60) {
        (0, 0..=1) => format!("{seconds} s"),
        (0, minutes) => format!("{minutes} min"),
        (1..=47, minutes) => format!("{} h {} min", minutes / 60, minutes % 60),
        (hours, _) => format!("{} days", hours / 24),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_kind_has_a_name_of_its_own() {
        let ids: BTreeSet<_> = EventKind::ALL.iter().map(|kind| kind.id()).collect();
        assert_eq!(ids.len(), EventKind::ALL.len());
        for kind in EventKind::ALL {
            assert_eq!(EventKind::from_id(kind.id()), Some(*kind));
            assert!(kind.meaning().ends_with('.'), "{kind:?}");
        }
        assert_eq!(EventKind::from_id("unknown"), None);
    }

    #[test]
    fn what_the_owner_must_hear_of_is_kept_for_good() {
        for kind in EventKind::ALL {
            // A limit can be the last known setting before a stop, even
            // months later. Retain it without flagging a hardware failure.
            if *kind == EventKind::PowerLimit {
                assert!(!kind.is_serious());
                assert_eq!(kind.keep(), Keep::Forever);
                continue;
            }
            assert_eq!(kind.is_serious(), kind.keep() == Keep::Forever, "{kind:?}");
        }
    }

    #[test]
    fn a_person_reads_the_lines_that_tell_and_no_others() {
        let mut event = Event::new(1, "nvidia", "stuck");
        let telling = [
            "watchdog: BUG: soft lockup - CPU#15 stuck for 26s! [blender:77]",
            "RIP: 0010:btreeUnlink+0x1df/0x360 [nvidia]",
        ];
        for line in [
            telling[0],
            "Modules linked in: nvidia(O) xfs",
            telling[1],
            "RAX: ffff88db5c5ebe50 RBX: ffff88cde90b6198",
            "systemd[1]: Started session-5.scope",
        ] {
            event.add_line(line);
        }
        assert_eq!(event.telling_lines(EventKind::Lockup), telling);
    }

    /// The same words again and again are one line; of a boot's end only the
    /// kernel is heard.
    #[test]
    fn nothing_is_told_twice_and_no_bystander_is_heard() {
        let mut event = Event::new(1, "a.service", "it failed");
        for number in 0..3 {
            event.add_line(&format!("a.service: attempt {number} failed"));
        }
        event.add_line("kernel: nvme0: controller is down, failed to reset");
        let told = event.telling_lines(EventKind::ServiceFailure);
        assert_eq!((told.len(), told[0]), (2, "a.service: attempt 0 failed"));
        let told = event.telling_lines(EventKind::SuddenStop);
        assert_eq!(told, ["kernel: nvme0: controller is down, failed to reset"]);
    }

    #[test]
    fn an_event_holds_so_many_lines_and_no_more() {
        let mut event = Event::new(1, "sdb", "it does not answer");
        for _ in 0..=MOST_LINES {
            event.add_line("a\u{1b}[31m line");
        }
        assert_eq!(event.lines.len(), MOST_LINES);
        assert!(!event.lines[0].contains('\u{1b}'));
    }
}
