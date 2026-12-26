//! Makes the spans of a series into its seconds.

use dgxtop_core::num::{ToF64Lossy, to_f32_lossy};

const SECOND_NS: i64 = 1_000_000_000;
/// A beat is read some milliseconds late, on either side of the readings it
/// goes with: times are taken in steps, so it stays in its own second.
const STEP_NS: i64 = 50_000_000;

/// The second a series is in, on the wall clock.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Pen {
    second: i64,
    held_ns: i64,
    sum: f64,
}

impl Pen {
    /// It was `level` from `from_ns` until `until_ns` (UTC). Each second
    /// that is over goes to `write`, with its mean.
    pub(crate) fn draw(
        &mut self,
        (from_ns, until_ns): (i64, i64),
        level: f64,
        mut write: impl FnMut(i64, f32),
    ) {
        let (mut at, until) = (step_of(from_ns), step_of(until_ns));
        while level.is_finite() && at < until {
            let second = at.div_euclid(SECOND_NS);
            if second != self.second {
                // Set back, the clock runs over the same time again.
                if second > self.second {
                    self.finish(&mut write);
                }
                *self = Self {
                    second,
                    ..Self::default()
                };
            }
            let end = (second + 1).saturating_mul(SECOND_NS);
            let next = end.min(until);
            self.held_ns += next - at;
            self.sum += level * (next - at).to_f64_lossy();
            at = next;
            if at == end {
                self.finish(&mut write);
            }
        }
    }

    fn finish(&mut self, write: &mut impl FnMut(i64, f32)) {
        if self.held_ns > 0 {
            write(
                self.second,
                to_f32_lossy(self.sum / self.held_ns.to_f64_lossy()),
            );
            self.held_ns = 0;
            self.sum = 0.0;
        }
    }
}

const fn step_of(utc_ns: i64) -> i64 {
    utc_ns - utc_ns.rem_euclid(STEP_NS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    fn drawn(spans: &[(i64, i64, f64)]) -> Vec<(i64, f32)> {
        let (mut pen, mut seconds) = (Pen::default(), Vec::new());
        for (from_ms, until_ms, level) in spans {
            let span = (from_ms * MS, until_ms * MS);
            pen.draw(span, *level, |second, mean| seconds.push((second, mean)));
        }
        seconds
    }

    #[test]
    fn a_second_is_the_mean_of_what_fell_into_it() {
        // Of 1000 ms a quarter at 8, the rest at 4.
        let spans = [(1_000, 1_250, 8.0), (1_250, 2_100, 4.0)];
        assert_eq!(drawn(&spans), [(1, 5.0)], "the next one is not over");
        assert_eq!(drawn(&[(0, 3_000, 2.0)]), [(0, 2.0), (1, 2.0), (2, 2.0)]);
    }

    /// A beat that is read 4 ms late belongs to its second all the same.
    #[test]
    fn a_late_beat_stays_in_its_second() {
        let spans = [(1_004, 2_031, 1.0), (2_031, 3_002, 9.0)];
        assert_eq!(drawn(&spans), [(1, 1.0), (2, 9.0)]);
    }

    #[test]
    fn a_second_with_a_gap_is_of_the_time_that_was_told() {
        let spans = [
            (1_000, 1_400, 3.0),
            (4_500, 5_000, 7.0),
            (5_000, 5_500, f64::NAN),
            (5_500, 6_000, 1.0),
        ];
        assert_eq!(drawn(&spans), [(1, 3.0), (4, 7.0), (5, 1.0)]);
    }

    #[test]
    fn a_clock_set_back_starts_a_new_second() {
        let spans = [(9_000, 9_500, 1.0), (2_000, 3_000, 4.0)];
        assert_eq!(drawn(&spans), [(2, 4.0)]);
    }
}
