//! What a probe of a followed GPU process gives its run's samples (D-76,
//! D-77): how much it reads and writes, and its threads, swap and open
//! files as they are.

use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_probe::{IoCounters, ProbeReading, ProbeState};

use crate::change::per_second;

/// The values of a running process's `reading`, made at `read_boot_ns`, and
/// what the next reading's rates count from.
#[must_use]
pub fn derive_probed(
    previous: &ProbeState,
    reading: &ProbeReading,
    read_boot_ns: u64,
) -> ProbeState {
    let mut next = *previous;
    next.values.disk = disk_rates(previous.bases.io, reading.io, read_boot_ns);
    next.bases.io = reading.io.map(|io| (io, read_boot_ns));
    next.values.threads = reading.threads.map(ToF64Lossy::to_f64_lossy);
    next.values.swap = reading.swap_bytes.map(ToF64Lossy::to_f64_lossy);
    next.values.open_files = reading.open_files.map(ToF64Lossy::to_f64_lossy);
    next
}

/// Read and written bytes in a second; none before the second reading, nor
/// after a counter that went back.
fn disk_rates(
    before: Option<(IoCounters, u64)>,
    now: Option<IoCounters>,
    now_ns: u64,
) -> [Option<f64>; 2] {
    let Some(((before, then_ns), now)) = before.zip(now) else {
        return [None, None];
    };
    let elapsed_ns = now_ns.saturating_sub(then_ns);
    [
        (before.read_bytes, now.read_bytes),
        (before.write_bytes, now.write_bytes),
    ]
    .map(|(before, now)| {
        let bytes = now.checked_sub(before).filter(|_| elapsed_ns > 0)?;
        Some(per_second(bytes, elapsed_ns))
    })
}

#[cfg(test)]
mod tests {
    use dgxtop_core::clock::NANOS_PER_SECOND;
    use dgxtop_core::process_probe::{IoCounters, ProbeLiveness, ProbeReading};
    use dgxtop_core::testing::test_process_key;

    use super::*;

    const SECOND: u64 = NANOS_PER_SECOND;

    fn running(io: Option<(u64, u64)>) -> ProbeReading {
        ProbeReading {
            liveness: ProbeLiveness::Running,
            io: io.map(|(read_bytes, write_bytes)| IoCounters {
                read_bytes,
                write_bytes,
            }),
            ..ProbeReading::gone(test_process_key(9))
        }
    }

    fn with_counts() -> ProbeReading {
        let mut reading = running(None);
        reading.threads = Some(24);
        reading.swap_bytes = Some(4096);
        reading.open_files = Some(31);
        reading
    }

    /// Derives `reading` read at `second` from `state`.
    fn derive(state: &ProbeState, reading: &ProbeReading, second: u64) -> ProbeState {
        derive_probed(state, reading, second * SECOND)
    }

    /// The IO counters become disk rates from the second reading on.
    #[test]
    fn probes_give_disk_rates() {
        let first = derive(&ProbeState::default(), &running(Some((1_000, 0))), 1);
        assert_eq!(first.values.disk, [None, None], "a rate needs two readings");
        let second = derive(&first, &running(Some((5_000, 2_000))), 3);
        assert_eq!(second.values.disk, [Some(2_000.0), Some(1_000.0)]);
    }

    /// A counter that went back gives no rate for that reading, and the next
    /// reading counts from it.
    #[test]
    fn a_counter_that_went_back_gives_no_rate() {
        let first = derive(&ProbeState::default(), &running(Some((5_000, 2_000))), 1);
        let reset = derive(&first, &running(Some((1_000, 3_000))), 2);
        assert_eq!(reset.values.disk, [None, Some(1_000.0)]);
        let after = derive(&reset, &running(Some((3_000, 3_000))), 3);
        assert_eq!(after.values.disk, [Some(2_000.0), Some(0.0)]);
    }

    /// Unreadable counters clear the rates and their base; a reading at the
    /// same instant as its base has no rate either: the previous rates spoke
    /// of the interval before it.
    #[test]
    fn unreadable_counters_and_a_zero_interval_clear_the_rates() {
        let first = derive(&ProbeState::default(), &running(Some((1_000, 0))), 1);
        let rated = derive(&first, &running(Some((3_000, 1_000))), 2);
        assert_eq!(rated.values.disk, [Some(2_000.0), Some(1_000.0)]);
        let same_instant = derive(&rated, &running(Some((9_000, 9_000))), 2);
        assert_eq!(same_instant.values.disk, [None, None]);
        let unreadable = derive(&same_instant, &running(None), 3);
        assert_eq!(unreadable.values.disk, [None, None]);
        assert_eq!(unreadable.bases.io, None);
        let again = derive(&unreadable, &running(Some((10_000, 10_000))), 4);
        assert_eq!(again.values.disk, [None, None], "it counts from scratch");
    }

    /// The threads, swap and open files become values as read (D-77); one
    /// that could not be read is unknown.
    #[test]
    fn probes_give_threads_swap_and_files() {
        let values = derive(&ProbeState::default(), &with_counts(), 1).values;
        assert_eq!(
            (values.threads, values.swap, values.open_files),
            (Some(24.0), Some(4096.0), Some(31.0))
        );
        let unread = derive(&ProbeState::default(), &running(None), 2).values;
        assert_eq!(unread.threads, None, "nothing else was read");
        assert_eq!(unread.open_files, None);
    }
}
