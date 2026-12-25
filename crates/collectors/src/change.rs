//! What a source's reading says once the one before it is known: a counter
//! tells nothing by itself, only by how much it grew.

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::{Answer, Missing, Sample};

const MICROJOULES_PER_JOULE: f64 = 1e6;
const PERCENT: f64 = 100.0;

/// A sample as it was read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timed {
    pub sample: Sample,
    /// Boot clock.
    pub at_ns: u64,
    /// How far from it the next one may be: further apart they say nothing
    /// about the present, the host may have slept between them.
    pub window_ns: u64,
}

/// The value of `metric` as `now` tells it after `before`.
///
/// # Errors
///
/// Returns why a counter tells nothing yet, or no longer.
pub fn value(metric: Metric, before: Option<Timed>, now: Timed) -> Answer {
    if let Sample::Level(level) = now.sample {
        return Ok(level);
    }
    let before = before.ok_or(Missing::Warmup)?;
    let elapsed_ns = now
        .at_ns
        .checked_sub(before.at_ns)
        .filter(|elapsed| *elapsed > 0)
        .ok_or(Missing::IntervalNotPositive)?;
    // The interval may have changed between the two.
    if elapsed_ns > before.window_ns.max(now.window_ns) {
        return Err(Missing::IntervalTooLong);
    }
    let value = match (before.sample, now.sample) {
        (Sample::Count(before), Sample::Count(now)) => per_second(grown(before, now)?, elapsed_ns),
        (
            Sample::Energy { counted, .. },
            Sample::Energy {
                counted: now,
                modulus,
            },
        ) => {
            let microjoules = grown(counted, now).or_else(|reset| {
                let to_the_end = modulus.checked_sub(counted).ok_or(reset)?;
                to_the_end.checked_add(now).ok_or(reset)
            })?;
            per_second(microjoules, elapsed_ns) / MICROJOULES_PER_JOULE
        }
        (
            Sample::Share { part, whole },
            Sample::Share {
                part: part_now,
                whole: whole_now,
            },
        ) => share(metric, grown(part, part_now)?, grown(whole, whole_now)?)?,
        // The source tells something else than before.
        _ => return Err(Missing::Warmup),
    };
    Scalar::real(value).ok_or(Missing::Invalid)
}

/// `amount` over `elapsed_ns`, for one second.
#[must_use]
pub fn per_second(amount: u64, elapsed_ns: u64) -> f64 {
    amount.to_f64_lossy() * NANOS_PER_SECOND.to_f64_lossy() / elapsed_ns.to_f64_lossy()
}

fn grown(before: u64, now: u64) -> Result<u64, Missing> {
    now.checked_sub(before).ok_or(Missing::CounterReset)
}

/// The mean of what the part took for each of the whole; of a percentage,
/// how much of the whole it is.
fn share(metric: Metric, part: u64, whole: u64) -> Result<f64, Missing> {
    if whole == 0 {
        return Err(if metric == Metric::DiskAwait {
            Missing::NoCompletedIo
        } else {
            Missing::NoElapsedTicks
        });
    }
    let mean = part.to_f64_lossy() / whole.to_f64_lossy();
    Ok(if metric.unit() == Unit::Percent {
        // The kernel's iowait can go back a little, and the whole with it.
        (mean * PERCENT).min(PERCENT)
    } else {
        mean
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = NANOS_PER_SECOND;

    const fn read(sample: Sample, at_ns: u64) -> Timed {
        Timed {
            sample,
            at_ns,
            window_ns: 3 * SECOND,
        }
    }

    fn after(before: Sample, now: Sample, elapsed_ns: u64, metric: Metric) -> Answer {
        let before = read(before, 5 * SECOND);
        value(metric, Some(before), read(now, 5 * SECOND + elapsed_ns))
    }

    #[test]
    fn a_counter_is_its_growth_in_a_second() {
        let rate = |before, now, elapsed_ns| {
            after(
                Sample::Count(before),
                Sample::Count(now),
                elapsed_ns,
                Metric::NetRxBps,
            )
        };
        assert_eq!(rate(1_000, 3_000, 2 * SECOND), Ok(Scalar::Real(1_000.0)));
        assert_eq!(rate(7, 7, SECOND), Ok(Scalar::Real(0.0)), "idle is a zero");
        // Exact where an f64 of the counters themselves would not be.
        assert_eq!(rate(u64::MAX - 3, u64::MAX, SECOND), Ok(Scalar::Real(3.0)));
        assert_eq!(rate(9, 8, SECOND), Err(Missing::CounterReset));
        assert_eq!(rate(8, 9, 0), Err(Missing::IntervalNotPositive));
        assert_eq!(rate(8, 9, 4 * SECOND), Err(Missing::IntervalTooLong));
        assert_eq!(
            value(Metric::NetRxBps, None, read(Sample::Count(9), 1)),
            Err(Missing::Warmup),
            "the first reading of a counter is no rate, and no zero"
        );
    }

    /// Read every 5 s until now and every 250 ms from now on: the two
    /// readings are no further apart than they were meant to be.
    #[test]
    fn a_changed_interval_leaves_no_gap() {
        let before = Timed {
            window_ns: 15 * SECOND,
            ..read(Sample::Count(0), 0)
        };
        let now = Timed {
            window_ns: SECOND / 2,
            ..read(Sample::Count(10), 5 * SECOND)
        };
        let two = Ok(Scalar::Real(2.0));
        assert_eq!(value(Metric::NetRxBps, Some(before), now), two);
    }

    #[test]
    fn an_energy_counter_gives_watts_across_its_end() {
        let watts = |counted, now, modulus| {
            after(
                Sample::Energy { counted, modulus },
                Sample::Energy {
                    counted: now,
                    modulus,
                },
                SECOND,
                Metric::CpuPowerPackage,
            )
        };
        assert_eq!(watts(1_000_000, 46_000_000, 99), Ok(Scalar::Real(45.0)));
        assert_eq!(
            watts(90_000_000, 5_000_000, 100_000_000),
            Ok(Scalar::Real(15.0))
        );
        assert_eq!(watts(90, 5, 0), Err(Missing::CounterReset));
    }

    #[test]
    fn a_share_is_a_percentage_or_a_mean() {
        let of = |metric, part: u64, whole: u64| {
            let start = Sample::Share {
                part: 10,
                whole: 100,
            };
            let now = Sample::Share {
                part: 10 + part,
                whole: 100 + whole,
            };
            after(start, now, SECOND, metric)
        };
        let busy = Metric::CpuUtilizationTotal;
        assert_eq!(of(busy, 25, 100), Ok(Scalar::Real(25.0)));
        assert_eq!(of(busy, 105, 100), Ok(Scalar::Real(100.0)));
        assert_eq!(of(busy, 0, 0), Err(Missing::NoElapsedTicks));
        // Requests that were there for 2.5 s in one second, all together.
        assert_eq!(of(Metric::DiskQueue, 2_500, 1_000), Ok(Scalar::Real(2.5)));
        assert_eq!(of(Metric::DiskBusy, 1_001, 1_000), Ok(Scalar::Real(100.0)));
        // 12 ms of I/O time in 8 requests.
        assert_eq!(of(Metric::DiskAwait, 12, 8), Ok(Scalar::Real(1.5)));
        assert_eq!(of(Metric::DiskAwait, 0, 0), Err(Missing::NoCompletedIo));
    }

    #[test]
    fn a_level_needs_no_reading_before_it() {
        let level = Sample::Level(Scalar::Whole(7));
        assert_eq!(
            value(Metric::MemoryTotal, None, read(level, 1)),
            Ok(Scalar::Whole(7))
        );
        // A source that told a level before and counts now starts over.
        assert_eq!(
            after(level, Sample::Count(4), SECOND, Metric::NetRxBps),
            Err(Missing::Warmup)
        );
    }
}
