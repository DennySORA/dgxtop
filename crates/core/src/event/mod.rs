//! What went wrong with the machine (D-177).
//!
//! The events, how long each kind is kept, the machine's last minutes before
//! one ([`figures`]) and what they say about the part to blame ([`clues`]).

pub mod clues;
pub mod figures;
pub mod log;
pub mod report;
pub mod system;
pub mod timeline;

use serde::{Deserialize, Serialize};

use self::clues::Clue;
use self::figures::Record;

/// Lines kept with an event at most, and the bytes of one.
pub const MOST_LINES: usize = 48;
pub const LINE_BYTES: usize = 400;

/// Where an event is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventClass {
    /// The machine went down, or stood still.
    Power,
    Hardware,
    Gpu,
    Programs,
}

impl EventClass {
    pub const ALL: [Self; 4] = [Self::Power, Self::Hardware, Self::Gpu, Self::Programs];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Power => "Power & crashes",
            Self::Hardware => "Hardware",
            Self::Gpu => "GPU",
            Self::Programs => "Programs",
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
    SuddenStop = "sudden_stop", Power, Keep::Forever, true, "sudden stop",
        "The machine stopped without shutting down: the power went, it was reset, or it froze.";
    KernelCrash = "kernel_crash", Power, Keep::Forever, true, "kernel crash",
        "The kernel itself failed: a driver's mistake, or memory or a CPU that computes wrongly.";
    Lockup = "lockup", Power, Keep::Forever, true, "standstill",
        "A CPU or a task did not go on for long: a driver, a drive that does not answer, or a CPU that is not stable.";
    Restart = "restart", Power, Keep::Days(365), false, "restart",
        "The machine was shut down properly and started again.";
    CpuError = "cpu_error", Hardware, Keep::Forever, true, "CPU error",
        "The CPU found an error in itself (machine check). Several of them, or several on one core, mean that it is not stable.";
    MemoryError = "memory_error", Hardware, Keep::Forever, true, "memory error",
        "The RAM gave back something else than what was written. A memory test tells which module it is.";
    HardwareError = "hardware_error", Hardware, Keep::Forever, true, "hardware error",
        "The firmware or the kernel reported a part that failed.";
    VoltageOff = "voltage_off", Hardware, Keep::Forever, true, "voltage off",
        "A voltage of the power supply left the 5 % the ATX standard allows: suspect the power supply and its cables.";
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
    KernelMessage = "kernel_message", Programs, Keep::Days(7), false, "kernel message",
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
        !matches!(self, Self::SuddenStop | Self::Restart)
    }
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
    /// Why what the system writes down cannot be read.
    pub trouble: Option<String>,
    /// The journal was read to its end.
    pub is_ready: bool,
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
            assert_eq!(kind.is_serious(), kind.keep() == Keep::Forever, "{kind:?}");
        }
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
