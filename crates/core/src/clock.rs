//! Injectable time.
//!
//! `boot_ns` is Linux `CLOCK_BOOTTIME` (includes suspend) and is the only clock
//! used for ages, deadlines and sample deltas, and only within one boot. UTC is
//! for display and cross-boot indexing; it may jump and never produces a rate.

use std::time::Duration;

/// Nanoseconds per millisecond.
pub const NANOS_PER_MILLI: u64 = 1_000_000;
/// Nanoseconds per second.
pub const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// The boot clock and the wall clock. Implemented with
/// `clock_gettime(CLOCK_BOOTTIME)` in the runtime crate and by a fake in tests.
pub trait TimeProvider: Send + Sync {
    /// Monotonic boot clock in nanoseconds (includes suspend).
    fn now_boot_ns(&self) -> u64;
    /// Wall clock in nanoseconds since the Unix epoch; may step backwards.
    fn now_utc_ns(&self) -> i128;
}

/// The moments everything is read at and drawn from: the whole multiples of
/// a period on the wall clock, told on the boot clock.
///
/// A beat a second is then a second of the wall clock, and a bar of one
/// second holds exactly what one beat told. The wall clock is looked at
/// once: set later, it moves no beat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grid {
    /// The wall clock is this far ahead of the boot clock.
    ahead_ns: u64,
}

impl Grid {
    #[must_use]
    pub fn of(clock: &dyn TimeProvider) -> Self {
        let ahead_ns = clock.now_utc_ns() - i128::from(clock.now_boot_ns());
        Self {
            ahead_ns: u64::try_from(ahead_ns).unwrap_or(0),
        }
    }

    /// How many whole periods lie before `at_ns`.
    #[must_use]
    pub const fn count(self, at_ns: u64, period_ns: u64) -> u64 {
        match at_ns.saturating_add(self.ahead_ns).checked_div(period_ns) {
            Some(periods) => periods,
            None => 0,
        }
    }

    /// The moment `periods` whole periods end at.
    #[must_use]
    pub const fn moment(self, periods: u64, period_ns: u64) -> u64 {
        periods
            .saturating_mul(period_ns)
            .saturating_sub(self.ahead_ns)
    }

    /// The latest moment that is not after `at_ns`.
    #[must_use]
    pub const fn latest(self, at_ns: u64, period_ns: u64) -> u64 {
        self.moment(self.count(at_ns, period_ns), period_ns)
    }

    /// The first moment that is not before `at_ns`.
    #[must_use]
    pub const fn next(self, at_ns: u64, period_ns: u64) -> u64 {
        let latest_ns = self.latest(at_ns, period_ns);
        if latest_ns < at_ns {
            latest_ns.saturating_add(period_ns)
        } else {
            latest_ns
        }
    }
}

/// Converts milliseconds to nanoseconds, saturating at `u64::MAX`.
#[must_use]
pub const fn ms_to_ns(milliseconds: u64) -> u64 {
    milliseconds.saturating_mul(NANOS_PER_MILLI)
}

/// Converts a nanosecond count to whole milliseconds (floor).
#[must_use]
pub const fn ns_to_ms(nanoseconds: u64) -> u64 {
    nanoseconds / NANOS_PER_MILLI
}

/// Duration until `deadline_boot_ns`, zero if already due.
#[must_use]
pub const fn until(now_boot_ns: u64, deadline_boot_ns: u64) -> Duration {
    Duration::from_nanos(deadline_boot_ns.saturating_sub(now_boot_ns))
}

/// Returns the first `base + k*period` strictly greater than `now` (k >= 1 when
/// `now >= base`). Missed slots are skipped, never replayed.
#[must_use]
pub const fn next_due_after(base_boot_ns: u64, period_ns: u64, now_boot_ns: u64) -> u64 {
    if period_ns == 0 {
        return now_boot_ns.saturating_add(1);
    }
    if now_boot_ns < base_boot_ns {
        return base_boot_ns;
    }
    let elapsed_periods = (now_boot_ns - base_boot_ns) / period_ns;
    base_boot_ns.saturating_add(elapsed_periods.saturating_add(1).saturating_mul(period_ns))
}

/// Gregorian date of a day count since 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_due_skips_missed_slots_without_replay() {
        // base 0, period 1000: at 3500 the next slot is 4000, not 1000/2000/3000.
        assert_eq!(next_due_after(0, 1000, 3500), 4000);
        assert_eq!(next_due_after(0, 1000, 4000), 5000);
        assert_eq!(next_due_after(500, 1000, 100), 500);
        // A clock jump far ahead schedules exactly one future slot.
        assert_eq!(next_due_after(0, 1000, 1_000_000_500), 1_000_001_000);
    }

    #[test]
    fn a_grid_lies_on_the_wall_clock() {
        // The host started 0.7 s after a full second.
        let clock = crate::testing::FakeClock::new(5 * NANOS_PER_SECOND);
        clock.step_utc_ns(-300_000_000);
        let grid = Grid::of(&*clock);
        let ms = |ns: u64| ns / NANOS_PER_MILLI;
        let second = NANOS_PER_SECOND;
        assert_eq!(ms(grid.latest(5 * second, second)), 4_300);
        assert_eq!(ms(grid.next(5 * second, second)), 5_300);
        assert_eq!(ms(grid.next(5_300_000_000, second)), 5_300, "it is one");
        assert_eq!(ms(grid.next(5 * second, second / 4)), 5_050);
        let count = grid.count(5 * second, second);
        assert_eq!(grid.moment(count, second), grid.latest(5 * second, second));
        assert_eq!(Grid::default().next(7, 5), 10);
        assert_eq!(Grid::default().count(7, 0), 0);
    }

    #[test]
    fn a_day_count_has_its_date() {
        for (days, date) in [
            (0, (1970, 1, 1)),
            (-1, (1969, 12, 31)),
            (11_016, (2000, 2, 29)),
            (20_717, (2026, 9, 21)),
        ] {
            assert_eq!(civil_from_days(days), date);
        }
    }
}
