//! How many frames a second a movement gets.

use std::time::Duration;

use crate::stage::Need;

/// The time between two frames, by what they show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pace {
    /// While the answer to a key is on its way.
    answer: Duration,
    /// While new readings glide to their place.
    glide: Duration,
    /// While only the slow light drifts.
    drift: Duration,
}

impl Pace {
    /// At the machine itself.
    pub(super) const LOCAL: Self = Self {
        answer: Duration::from_micros(16_667),
        glide: Duration::from_micros(33_333),
        drift: Duration::from_millis(100),
    };
    /// Over a network, where every byte travels.
    const REMOTE: Self = Self {
        answer: Duration::from_micros(33_333),
        glide: Duration::from_micros(66_667),
        drift: Duration::from_millis(500),
    };

    /// The pace of the terminal the program was started in.
    pub(super) fn of_terminal() -> Self {
        let remote = ["SSH_TTY", "SSH_CONNECTION"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
        if remote { Self::REMOTE } else { Self::LOCAL }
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
