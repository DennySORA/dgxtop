//! The course of a series: what its values say of the time between them.
//!
//! A rate or a mean is of the time since the reading before it, piece by
//! piece where it was looked at in between. A level holds from its reading
//! until the next one, at most until it is stale. Time that nothing tells of
//! is a gap, never a zero.

use crate::snapshot::{Piece, Value};

/// A level over some time, on the boot clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub from_ns: u64,
    pub until_ns: u64,
    pub level: f64,
}

/// One reading of a series, or that it gave nothing.
#[derive(Debug, Clone, Copy)]
pub struct Told<'a> {
    pub level: Option<f64>,
    /// It is of the time from `since_ns` to `read_ns`, or of that moment.
    pub since_ns: u64,
    pub read_ns: u64,
    /// Until when a level holds at most.
    pub stale_ns: u64,
    pub pieces: &'a [Piece],
}

impl<'a> From<&'a Value> for Told<'a> {
    fn from(value: &'a Value) -> Self {
        Self {
            level: value.answer.ok().map(crate::metric::Scalar::to_f64_lossy),
            since_ns: value.since_ns,
            read_ns: value.read_ns,
            stale_ns: value.stale_ns,
            pieces: &value.pieces,
        }
    }
}

/// Follows one series and tells every span of it once.
#[derive(Debug, Clone, Copy, Default)]
pub struct Course {
    /// Everything before was told.
    until_ns: u64,
    /// The reading taken last.
    read_ns: Option<u64>,
    /// The level that holds on, and until when at most.
    holds: Option<(f64, u64)>,
}

impl Course {
    /// Takes the latest reading; the same one again changes nothing. What
    /// the series held until `now_ns` and was not told before goes to
    /// `tell`, in the order of time.
    pub fn follow(&mut self, told: &Told<'_>, now_ns: u64, mut tell: impl FnMut(Span)) {
        if self.read_ns != Some(told.read_ns) {
            self.read_ns = Some(told.read_ns);
            self.hold(told.since_ns, &mut tell);
            self.holds = None;
            // Nothing is no end: what is read next may tell of this time too.
            if let Some(level) = told.level {
                self.until_ns = self.until_ns.max(told.since_ns);
                if told.since_ns < told.read_ns {
                    for piece in told.pieces {
                        self.reach(piece.until_ns.min(told.read_ns), piece.level, &mut tell);
                    }
                    self.reach(told.read_ns, level, &mut tell);
                } else {
                    self.holds = Some((level, told.stale_ns));
                }
            }
        }
        self.hold(now_ns, tell);
    }

    /// Tells what the last level held until `until_ns`.
    pub fn hold(&mut self, until_ns: u64, tell: impl FnMut(Span)) {
        if let Some((level, stale_ns)) = self.holds {
            self.reach(until_ns.min(stale_ns), level, tell);
        }
    }

    /// Until when it has told everything.
    #[must_use]
    pub const fn until_ns(&self) -> u64 {
        self.until_ns
    }

    fn reach(&mut self, until_ns: u64, level: f64, mut tell: impl FnMut(Span)) {
        if until_ns > self.until_ns {
            tell(Span {
                from_ns: self.until_ns,
                until_ns,
                level,
            });
            self.until_ns = until_ns;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::Missing;
    use crate::testing::{measured, missing};

    fn told(course: &mut Course, value: &Value, now_ns: u64) -> Vec<(u64, u64, f64)> {
        let mut spans = Vec::new();
        course.follow(&value.into(), now_ns, |span| {
            spans.push((span.from_ns, span.until_ns, span.level));
        });
        spans
    }

    /// It holds until the next one, and past its deadline nothing does.
    #[test]
    fn a_level_holds_from_its_reading_on() {
        let mut course = Course::default();
        let level = |level, read_ns, stale_ns| Value {
            stale_ns,
            ..measured(level, read_ns)
        };
        assert_eq!(told(&mut course, &level(1.0, 10, 40), 15), [(10, 15, 1.0)]);
        assert_eq!(told(&mut course, &level(1.0, 10, 40), 15), []);
        assert_eq!(
            told(&mut course, &level(2.0, 20, 50), 22),
            [(15, 20, 1.0), (20, 22, 2.0)]
        );
        assert_eq!(
            told(&mut course, &level(3.0, 70, 90), 70),
            [(22, 50, 2.0)],
            "then a gap"
        );
        assert_eq!(
            told(&mut course, &missing(Missing::Failed, 80), 85),
            [(70, 80, 3.0)]
        );
    }

    #[test]
    fn a_mean_is_of_the_time_before_its_reading() {
        let mut course = Course::default();
        let mean = |level, since_ns, read_ns| Value {
            since_ns,
            ..measured(level, read_ns)
        };
        assert_eq!(
            told(&mut course, &mean(5.0, 10, 20), 24),
            [(10, 20, 5.0)],
            "it says nothing of what follows"
        );
        let pieces = [(23, 1.0), (26, 9.0)].map(|(until_ns, level)| Piece { until_ns, level });
        let fine = Value {
            pieces: pieces.to_vec(),
            ..mean(4.0, 20, 30)
        };
        assert_eq!(
            told(&mut course, &fine, 30),
            [(20, 23, 1.0), (23, 26, 9.0), (26, 30, 4.0)]
        );
        // One that begins before the last one ended tells only what is new.
        assert_eq!(told(&mut course, &mean(7.0, 25, 40), 40), [(30, 40, 7.0)]);
        // A reading failed: the next one counts from the one before it.
        assert_eq!(told(&mut course, &missing(Missing::Failed, 50), 50), []);
        assert_eq!(told(&mut course, &mean(3.0, 40, 60), 60), [(40, 60, 3.0)]);
    }
}
