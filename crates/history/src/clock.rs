//! The boot and the wall clock at one moment, and the wall clock being set
//! back.

use dgxtop_core::clock::TimeProvider;

/// A wall clock set back further than this starts the history over from
/// there; within it the readings go on in the minute they were in.
const SET_BACK_NS: i64 = 60_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Now {
    pub(crate) boot_ns: u64,
    pub(crate) utc_ns: i64,
}

impl Now {
    pub(crate) fn of(clock: &dyn TimeProvider) -> Self {
        Self {
            boot_ns: clock.now_boot_ns(),
            utc_ns: i64::try_from(clock.now_utc_ns()).unwrap_or(i64::MAX),
        }
    }

    pub(crate) const fn utc_s(self) -> i64 {
        self.utc_ns.div_euclid(1_000_000_000)
    }

    /// The time of the boot clock `boot_ns` on the wall clock.
    pub(crate) fn utc_of(self, boot_ns: u64) -> i64 {
        let signed = |ns: u64| i64::try_from(ns).unwrap_or(i64::MAX);
        self.utc_ns
            .saturating_sub(signed(self.boot_ns))
            .saturating_add(signed(boot_ns))
    }
}

/// Notices the wall clock being set back.
#[derive(Debug)]
pub(crate) struct ClockWatch {
    latest_utc_ns: i64,
}

impl ClockWatch {
    pub(crate) const fn new() -> Self {
        Self {
            latest_utc_ns: i64::MIN,
        }
    }

    /// Whether the clock was set back since the last look: what lies after
    /// `now` is to be forgotten, that time comes again.
    pub(crate) const fn was_set_back(&mut self, now: Now) -> bool {
        let set_back = now.utc_ns < self.latest_utc_ns.saturating_sub(SET_BACK_NS);
        self.latest_utc_ns = now.utc_ns;
        set_back
    }
}
