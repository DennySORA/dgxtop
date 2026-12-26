//! Level colors: how full, hot or busy something is, from green through
//! amber to red.

use dgxtop_core::view::TEMPERATURE_SCALE_C;

use crate::color::{Ramp, Rgb, mix_oklab};

/// Steps from an empty to a full gauge (D-104): each whole percent of a
/// fill has a color of its own.
const STEPS: u16 = 100;
/// A percentage's full scale.
const PERCENT_SCALE: f64 = 100.0;

/// The hundred steps of a theme's gradient, mixed once: its green at 0 %,
/// its amber at 50 % and its red at 100 %.
pub(super) fn levels(low: Rgb, middle: Rgb, high: Rgb) -> Ramp {
    let half = f64::from(STEPS / 2);
    let steps = (0..=STEPS).map(f64::from).map(|step| {
        if step <= half {
            mix_oklab(low, middle, step / half)
        } else {
            mix_oklab(middle, high, (step - half) / half)
        }
    });
    Ramp::new(steps.collect(), 0.0, 1.0)
}

/// How a reading takes the level colors (D-104, D-126): green up to
/// `green_until`, then a step of the gradient for each whole percent of the
/// way to `top` (amber halfway), red from `top` on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LevelScale {
    green_until: f64,
    top: f64,
}

impl LevelScale {
    /// A share of 100 %: green only when nothing is used.
    pub(crate) const PERCENT: Self = Self::share_of(PERCENT_SCALE);
    /// Temperatures (D-126): green up to 50 °C, where idle and lightly
    /// loaded parts sit, amber at 75 °C, red at 100 °C.
    pub(crate) const TEMPERATURE: Self = Self {
        green_until: 50.0,
        top: TEMPERATURE_SCALE_C,
    };
    /// Fan speeds (D-126): green up to 50 %, amber at 75 %, red at 100 %.
    pub(crate) const FAN: Self = Self {
        green_until: 50.0,
        top: PERCENT_SCALE,
    };
    /// Stall pressure (D-135): green while tasks stall up to 1 % of the
    /// time, amber at about 10 %, red from 20 %. A fifth of the time lost
    /// waiting is a host that crawls, long before the share nears 100 %;
    /// the colors only say how much time is lost, they raise no alarm.
    pub(crate) const PRESSURE: Self = Self {
        green_until: 1.0,
        top: 20.0,
    };

    /// The share of `top`, like a gauge that full: green only when empty.
    pub(crate) const fn share_of(top: f64) -> Self {
        Self {
            green_until: 0.0,
            top,
        }
    }

    /// Where `value` sits on the gradient: 0 up to `green_until`, 1 at
    /// `top`; the theme colors it from there.
    pub(crate) fn level(self, value: f64) -> f64 {
        (value - self.green_until) / (self.top - self.green_until)
    }

    /// `levels` as the values of this scale take them.
    pub(super) fn colors(self, levels: &Ramp) -> Ramp {
        levels.between(self.green_until, self.top)
    }
}
