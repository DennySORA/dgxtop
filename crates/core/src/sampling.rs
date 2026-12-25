//! How often everything is read, and how long a reading is current.

use crate::clock::ms_to_ns;

/// Period of the groups that read what changes slowly: how full something is
/// and how healthy it is. Everything else is read each interval.
pub const SLOW_INTERVAL_MS: u32 = 5000;
/// Longest wait for one reading.
pub const READ_DEADLINE_MS: u32 = 500;
/// Periods after which a value without a newer reading is stale.
pub const STALE_FACTOR: u32 = 3;

/// When a value read at `time_ns`, every `period_ms`, is stale.
#[must_use]
pub fn stale_deadline(time_ns: u64, period_ms: u32) -> u64 {
    time_ns.saturating_add(u64::from(STALE_FACTOR).saturating_mul(ms_to_ns(u64::from(period_ms))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_stale_after_three_periods_without_another() {
        assert_eq!(stale_deadline(10, 5), 15_000_010);
        assert_eq!(stale_deadline(u64::MAX - 1, 3), u64::MAX);
    }
}
