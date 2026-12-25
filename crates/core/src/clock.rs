//! Injectable time.
//!
//! `boot_ns` is Linux `CLOCK_BOOTTIME` (includes suspend) and is the only clock
//! used for ages, deadlines and sample deltas, and only within one boot. UTC is
//! for display and cross-boot indexing; it may jump and never produces a rate.

use std::time::Duration;

use crate::identity::BootId;

/// Nanoseconds per millisecond.
pub const NANOS_PER_MILLI: u64 = 1_000_000;
/// Nanoseconds per second.
pub const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// Source of boot identity, boot clock and wall clock. Implemented with
/// `clock_gettime(CLOCK_BOOTTIME)` in the runtime crate and by a fake in tests.
pub trait TimeProvider: Send + Sync {
    /// Current kernel boot identity.
    fn boot_id(&self) -> BootId;
    /// Monotonic boot clock in nanoseconds (includes suspend).
    fn now_boot_ns(&self) -> u64;
    /// Wall clock in nanoseconds since the Unix epoch; may step backwards.
    fn now_utc_ns(&self) -> i128;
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

/// Deterministic phase offset in `[0, period)` derived from a stable label, so
/// that hosts do not all fire on the same instant.
#[must_use]
pub fn stable_phase(label: &str, period_ns: u64) -> u64 {
    if period_ns == 0 {
        return 0;
    }
    // FNV-1a: stable across runs and platforms.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in label.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash % period_ns
}

/// `YYYY-MM-DDTHH:MM:SSZ` for a wall-clock instant.
///
/// The instant is in nanoseconds since the Unix epoch, clamped to years
/// 0000..=9999 so the text keeps a fixed width and its lexical order
/// (the archive's `*_utc` columns and retention cutoffs). UTC is
/// display/index only; it never yields a duration inside a boot.
#[must_use]
pub fn format_utc_rfc3339(unix_ns: i128) -> String {
    const SECONDS_PER_DAY: i64 = 86_400;
    const MIN_UNIX_SECONDS: i64 = -62_167_219_200;
    const MAX_UNIX_SECONDS: i64 = 253_402_300_799;
    let seconds = unix_ns.div_euclid(i128::from(NANOS_PER_SECOND));
    let clamped = i64::try_from(seconds)
        .unwrap_or(if seconds < 0 {
            MIN_UNIX_SECONDS
        } else {
            MAX_UNIX_SECONDS
        })
        .clamp(MIN_UNIX_SECONDS, MAX_UNIX_SECONDS);
    let days = clamped.div_euclid(SECONDS_PER_DAY);
    let second_of_day = clamped.rem_euclid(SECONDS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        second_of_day / 3600,
        (second_of_day / 60) % 60,
        second_of_day % 60
    )
}

/// RFC 3339 UTC text with nanoseconds, as the archive stores boot-time rows.
///
/// For example `2026-10-04T12:00:00.000000000Z`; `None` past the
/// representable range (no clamping, so a stored instant always reads back
/// as itself).
#[must_use]
pub fn format_utc_ns(utc_ns: i128) -> Option<String> {
    let seconds = utc_ns.div_euclid(i128::from(NANOS_PER_SECOND));
    let nanos = utc_ns.rem_euclid(i128::from(NANOS_PER_SECOND));
    let days = i64::try_from(seconds.div_euclid(86_400)).ok()?;
    // civil_from_days shifts the day count; refuse what would overflow it.
    days.checked_add(719_468)?;
    let second_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = second_of_day / 3600;
    let minute = second_of_day % 3600 / 60;
    let second = second_of_day % 60;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{nanos:09}Z"
    ))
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
    fn phase_is_stable_and_bounded() {
        let first = stable_phase("nvml/fast", 1_000_000_000);
        assert_eq!(first, stable_phase("nvml/fast", 1_000_000_000));
        assert!(first < 1_000_000_000);
        assert_eq!(stable_phase("x", 0), 0);
    }

    #[test]
    fn utc_formatting_is_fixed_width_and_ordered() {
        assert_eq!(format_utc_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_utc_rfc3339(1_790_000_000 * 1_000_000_000),
            "2026-09-21T14:13:20Z"
        );
        assert_eq!(format_utc_rfc3339(-1), "1969-12-31T23:59:59Z");
        assert_eq!(format_utc_rfc3339(i128::MAX), "9999-12-31T23:59:59Z");
        assert_eq!(format_utc_rfc3339(i128::MIN), "0000-01-01T00:00:00Z");
        assert!(format_utc_rfc3339(1_000_000_000) < format_utc_rfc3339(2_000_000_000));
    }

    #[test]
    fn utc_formatting_matches_known_instants() {
        assert_eq!(format_utc_ns(0).unwrap(), "1970-01-01T00:00:00.000000000Z");
        assert_eq!(
            format_utc_ns(1_790_000_000_123_456_789).unwrap(),
            "2026-09-21T14:13:20.123456789Z"
        );
        assert_eq!(format_utc_ns(-1).unwrap(), "1969-12-31T23:59:59.999999999Z");
        assert_eq!(
            format_utc_ns(951_782_400_000_000_000).unwrap(),
            "2000-02-29T00:00:00.000000000Z"
        );
        assert_eq!(format_utc_ns(i128::MAX), None);
    }
}
