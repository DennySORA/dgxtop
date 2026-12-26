//! How much moves, and how many frames a second it gets.

use std::time::Duration;

use dgxtop_core::config::Motion;

use super::ability::{Ability, Colors};
use crate::stage::Need;
use crate::state::Limits;

/// How the terminal is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Link {
    /// At the machine itself.
    Here,
    Network,
    /// A serial line: a full screen takes it half a second.
    Serial,
}

impl Link {
    pub(super) fn of(is_serial: bool, variable: impl Fn(&str) -> Option<String>) -> Self {
        let names = ["SSH_TTY", "SSH_CONNECTION"];
        let is_set = |name: &str| variable(name).is_some_and(|value| !value.is_empty());
        if is_serial {
            Self::Serial
        } else if names.into_iter().any(is_set) {
            Self::Network
        } else {
            Self::Here
        }
    }

    /// As much of the motion that is `set` as the terminal has a use for:
    /// slow light is lost on one with few colors.
    pub(super) fn motion(self, set: Motion, ability: Ability) -> Motion {
        match set {
            _ if self == Self::Serial => Motion::Off,
            Motion::Full if ability.is_plain() => Motion::Calm,
            _ => set,
        }
    }

    /// What of the settings is lost on a terminal of this `ability`.
    pub(super) const fn limits(self, ability: Ability) -> Limits {
        Limits {
            colors: match ability.colors {
                Colors::None => Some("no color: NO_COLOR is set, or the terminal has none"),
                Colors::Sixteen => Some("the nearest of the 16 colors this terminal has"),
                Colors::Palette => Some("the nearest of the 256 colors this terminal has"),
                Colors::Any => None,
            },
            motion: match self {
                Self::Serial => Some("nothing moves over a serial line, which is too slow"),
                _ if ability.is_plain() => {
                    Some("values glide; this terminal has too few colors for drifting light")
                }
                _ => None,
            },
        }
    }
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
    /// Over a network or a line, where every byte travels, and for calm
    /// motion.
    const EASY: Self = Self {
        answer: Duration::from_micros(33_333),
        glide: Duration::from_micros(66_667),
        drift: Duration::from_millis(500),
    };

    /// The pace of `motion` on a terminal reached over `link`; an easy one
    /// while nobody watches.
    pub(super) fn of(motion: Motion, link: Link, is_watched: bool) -> Self {
        if link != Link::Here || !is_watched || motion == Motion::Calm {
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
        assert_eq!(Pace::of(Motion::Full, Link::Here, true), Pace::QUICK);
        assert_eq!(Pace::of(Motion::Calm, Link::Here, true), Pace::EASY);
        assert_eq!(Pace::of(Motion::Full, Link::Network, true), Pace::EASY);
        assert_eq!(Pace::of(Motion::Full, Link::Here, false), Pace::EASY);
        for need in [Need::Drift, Need::Glide, Need::Answer] {
            assert!(Pace::EASY.gap(need) > Pace::QUICK.gap(need), "{need:?}");
        }
        assert_eq!(Pace::QUICK.gap(Need::Rest), None);
    }

    /// A line has no room for motion, and few colors none for light.
    #[test]
    fn a_terminal_gets_the_motion_it_can_show() {
        let few = Ability {
            colors: Colors::Sixteen,
            ..Ability::FULL
        };
        for (link, ability, set, expected) in [
            (Link::Here, Ability::FULL, Motion::Full, Motion::Full),
            (Link::Here, few, Motion::Full, Motion::Calm),
            (Link::Network, few, Motion::Off, Motion::Off),
            (Link::Serial, Ability::FULL, Motion::Full, Motion::Off),
        ] {
            assert_eq!(link.motion(set, ability), expected);
        }
        let ssh = |name: &str| (name == "SSH_TTY").then(|| "/dev/pts/1".to_owned());
        assert_eq!(Link::of(false, ssh), Link::Network);
        assert_eq!(Link::of(true, ssh), Link::Serial);
        assert_eq!(Link::of(false, |_| None), Link::Here);
    }
}
