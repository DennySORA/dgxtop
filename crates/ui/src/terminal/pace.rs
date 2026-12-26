//! How many frames a second a movement gets.

use std::time::Duration;

use dgxtop_core::config::Motion;

use crate::stage::Need;

/// Whether the terminal the program was started in is reached over a
/// network.
pub(super) fn is_remote() -> bool {
    ["SSH_TTY", "SSH_CONNECTION"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// The time between two frames, by what they show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pace {
    /// While the answer to a key is on its way.
    answer: Duration,
    /// While new readings glide to their place.
    glide: Duration,
    /// While charts flow and the slow light drifts.
    drift: Duration,
}

impl Pace {
    /// At the machine itself.
    const QUICK: Self = Self {
        answer: Duration::from_micros(16_667),
        glide: Duration::from_micros(33_333),
        drift: Duration::from_micros(66_667),
    };
    /// Over a network, where every byte travels, and for calm motion.
    const EASY: Self = Self {
        answer: Duration::from_micros(33_333),
        glide: Duration::from_micros(66_667),
        drift: Duration::from_millis(500),
    };

    /// The pace of `motion` on a terminal reached over a network or not.
    pub(super) fn of(motion: Motion, remote: bool) -> Self {
        if remote || motion == Motion::Calm {
            Self::EASY
        } else {
            Self::QUICK
        }
    }

    /// The gap to the next frame; `None` when none is wanted.
    pub(super) const fn gap(self, need: Need) -> Option<Duration> {
        match need {
            Need::Rest => None,
            Need::Drift => Some(self.drift),
            Need::Glide => Some(self.glide),
            Need::Answer => Some(self.answer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calm motion and a terminal over a network get fewer frames.
    #[test]
    fn a_calm_or_a_remote_screen_takes_fewer_frames() {
        assert_eq!(Pace::of(Motion::Full, false), Pace::QUICK);
        assert_eq!(Pace::of(Motion::Calm, false), Pace::EASY);
        assert_eq!(Pace::of(Motion::Full, true), Pace::EASY);
        for need in [Need::Drift, Need::Glide, Need::Answer] {
            assert!(Pace::EASY.gap(need) > Pace::QUICK.gap(need), "{need:?}");
        }
        assert_eq!(Pace::QUICK.gap(Need::Rest), None);
    }
}
