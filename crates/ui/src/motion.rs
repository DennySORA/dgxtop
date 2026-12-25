//! Motion as a function of time. Every place follows from the loop's clock,
//! never from a count of frames: a late frame lands where an earlier one
//! would have passed through.

use std::time::Duration;

/// A new target starts this many seconds ahead, so the frame that answers a
/// key already shows the motion it started.
const HEAD_START: f32 = 0.012;
/// Distance to the target below which a spring has arrived: a twentieth of a
/// cell, which no color step shows, and a fraction of a share.
const REST: f32 = 0.05;
const FINE_REST: f32 = 0.004;
/// `(1 + x)·e^-x` is 5 % at this `x`: the settling time of a critically
/// damped spring in its own time constant.
const SETTLED: f32 = 4.744;

/// A critically damped spring: it eases to its target without passing it and
/// keeps its speed when the target changes on the way, so a held key reads as
/// one movement.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    rest: f32,
    at: Duration,
}

impl Spring {
    /// At rest on `value`, a place in cells; it covers 95 % of the way to a
    /// new target within `settle`.
    pub(crate) fn new(value: f32, settle: Duration, now: Duration) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            stiffness: SETTLED / settle.as_secs_f32(),
            rest: REST,
            at: now,
        }
    }

    /// Like [`Spring::new`] for a share between 0 and 1.
    pub(crate) fn fine(value: f32, settle: Duration, now: Duration) -> Self {
        Self {
            rest: FINE_REST,
            ..Self::new(value, settle, now)
        }
    }

    /// Where the spring is at `now` on its way to `target`.
    pub(crate) fn follow(&mut self, target: f32, now: Duration) -> f32 {
        let since = now.saturating_sub(self.at);
        self.at = now;
        self.advance(since.as_secs_f32());
        if (target - self.target).abs() > f32::EPSILON {
            self.target = target;
            self.advance(HEAD_START);
        }
        self.value
    }

    /// Changes how fast it settles, keeping place and speed.
    pub(crate) fn set_settle(&mut self, settle: Duration) {
        self.stiffness = SETTLED / settle.as_secs_f32();
    }

    pub(crate) const fn target(&self) -> f32 {
        self.target
    }

    /// Where it was when it was last followed.
    pub(crate) const fn value(&self) -> f32 {
        self.value
    }

    /// Stands still on `value`.
    pub(crate) const fn settle_on(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub(crate) const fn moving(&self) -> bool {
        self.value.to_bits() != self.target.to_bits()
    }

    fn advance(&mut self, seconds: f32) {
        if !self.moving() || seconds <= 0.0 {
            return;
        }
        let offset = self.value - self.target;
        let drive = self.velocity + self.stiffness * offset;
        let left = offset + drive * seconds;
        let decay = (-self.stiffness * seconds).exp();
        self.value = self.target + left * decay;
        self.velocity = (drive - self.stiffness * left) * decay;
        let rests = (self.value - self.target).abs() < self.rest;
        if rests && self.velocity.abs() < self.rest * self.stiffness {
            self.settle_on(self.target);
        }
    }
}

/// How far a motion that began at `began` and takes `span` is at `now`, from
/// 0 to 1.
pub(crate) fn progress(began: Duration, span: Duration, now: Duration) -> f32 {
    if span.is_zero() {
        return 1.0;
    }
    (now.saturating_sub(began).as_secs_f32() / span.as_secs_f32()).clamp(0.0, 1.0)
}

/// Fast start, soft landing.
pub(crate) fn ease_out(at: f32) -> f32 {
    let left = 1.0 - at.clamp(0.0, 1.0);
    1.0 - left * left * left
}

/// Soft start and landing.
pub(crate) fn ease_in_out(at: f32) -> f32 {
    let at = at.clamp(0.0, 1.0);
    at * at * (3.0 - 2.0 * at)
}

/// A soft bump of height 1 around 0, `width` wide on each side.
pub(crate) fn glow(distance: f32, width: f32) -> f32 {
    let at = distance / width;
    (-at * at).exp()
}

/// When the next frame is due: `gap` after `due`, the time the frame drawn at
/// `now` was due. The cadence hangs on due times, so a frame drawn a little
/// late does not push the next one back; missed frames are skipped, and a
/// frame drawn early (a key was pressed) starts a new cadence.
pub(crate) fn next_due(due: Duration, now: Duration, gap: Duration) -> Duration {
    let steady = due.min(now) + gap;
    if steady > now { steady } else { now + gap }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn a_spring_settles_on_time_and_never_passes_its_target() {
        let mut spring = Spring::new(0.0, ms(120), ms(0));
        // (time, target, lowest and highest place allowed)
        for (at, target, low, high) in [
            (0, 4.0, 0.01, 1.0),
            (60, 4.0, 2.0, 3.9),
            (120, 4.0, 3.75, 4.0),
            // A new target in flight: no jump, and never past the old one.
            (121, 1.0, 3.5, 4.0),
            (180, 1.0, 1.2, 3.0),
            (600, 1.0, 1.0, 1.0),
        ] {
            let value = spring.follow(target, ms(at));
            assert!((low..=high).contains(&value), "{at} ms: {value}");
        }
        assert!(!spring.moving());
    }

    #[test]
    fn frames_keep_their_cadence() {
        // (due, drawn, gap, next due)
        for (due, now, gap, next) in [
            (100, 100, 16, 116),
            (100, 104, 16, 116),
            (100, 140, 16, 156),
            (200, 110, 16, 126),
        ] {
            assert_eq!(next_due(ms(due), ms(now), ms(gap)), ms(next));
        }
    }
}
