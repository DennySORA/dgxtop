//! Colors as numbers: what light, fades and gradients are mixed from.
//!
//! [`Rgb::mix`] mixes the channels as they are and is cheap enough for every
//! cell of a moving frame; [`mix_oklab`] keeps the steps of a gradient even
//! to the eye and is used once for each step, never while drawing.

use std::sync::Arc;

use ratatui::style::Color;

use crate::num::{saturate_u16, scaled_round};

/// A 24-bit color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub(crate) const WHITE: Self = Self(255, 255, 255);

    /// `share` (0 to 1) of `other` in this color.
    pub(crate) fn mix(self, other: Self, share: f32) -> Self {
        let share = share.clamp(0.0, 1.0);
        let channel = |from: u8, to: u8| {
            let (from, to) = (f32::from(from), f32::from(to));
            byte(from + (to - from) * share)
        };
        Self(
            channel(self.0, other.0),
            channel(self.1, other.1),
            channel(self.2, other.2),
        )
    }

    /// The largest difference of a channel to `other`.
    pub(crate) fn distance(self, other: Self) -> u8 {
        self.0
            .abs_diff(other.0)
            .max(self.1.abs_diff(other.1))
            .max(self.2.abs_diff(other.2))
    }

    /// The nearest color whose channels are whole `steps`.
    pub(crate) fn stepped(self, steps: u8) -> Self {
        let channel = |value: u8| {
            let half = steps / 2;
            (value.saturating_add(half) / steps).saturating_mul(steps)
        };
        Self(channel(self.0), channel(self.1), channel(self.2))
    }

    /// The color `color` stands for; `plain` for one that names none.
    pub(crate) const fn of(color: Color, plain: Self) -> Self {
        match color {
            Color::Rgb(red, green, blue) => Self(red, green, blue),
            _ => plain,
        }
    }
}

impl From<Rgb> for Color {
    fn from(color: Rgb) -> Self {
        Self::Rgb(color.0, color.1, color.2)
    }
}

/// Every color of a theme is a 24-bit one; a color that is not counts as
/// black.
impl From<Color> for Rgb {
    fn from(color: Color) -> Self {
        Self::of(color, Self::default())
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value lies between two channel values, so it fits a byte"
)]
const fn byte(value: f32) -> u8 {
    value.round() as u8
}

/// The colors values take, in even steps from one value to another: the
/// first up to the one, the last from the other on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ramp {
    colors: Arc<[Rgb]>,
    from: f64,
    to: f64,
}

impl Ramp {
    pub(crate) const fn new(colors: Arc<[Rgb]>, from: f64, to: f64) -> Self {
        Self { colors, from, to }
    }

    /// The same colors for the values between `from` and `to`.
    pub(crate) fn between(&self, from: f64, to: f64) -> Self {
        Self::new(Arc::clone(&self.colors), from, to)
    }

    /// The color of `value`; what is no number counts as the lowest.
    pub(crate) fn at(&self, value: f64) -> Rgb {
        let last = saturate_u16(self.colors.len().saturating_sub(1));
        let share = (value - self.from) / (self.to - self.from);
        let step = if share >= 1.0 {
            last
        } else {
            scaled_round(share * f64::from(last), last)
        };
        let color = self.colors.get(usize::from(step));
        color.copied().unwrap_or_default()
    }
}

/// One color for every value.
impl From<Rgb> for Ramp {
    fn from(color: Rgb) -> Self {
        Self::new(Arc::from([color]), 0.0, 1.0)
    }
}

/// The color `position` (0 to 1) of the way from `from` to `to`, mixed in
/// `OKLab`; the ends are `from` and `to` exactly.
pub(crate) fn mix_oklab(from: Rgb, to: Rgb, position: f64) -> Rgb {
    if position.is_nan() || position <= 0.0 {
        return from;
    }
    if position >= 1.0 {
        return to;
    }
    let (start, end) = (oklab(from), oklab(to));
    srgb_of_oklab(std::array::from_fn(|index| {
        start[index] + (end[index] - start[index]) * position
    }))
}

/// `OKLab` of an sRGB color (Bjorn Ottosson's matrices).
pub(crate) fn oklab(color: Rgb) -> [f64; 3] {
    let [red, green, blue] = [color.0, color.1, color.2].map(|channel| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let long = (0.412_221_470_8 * red + 0.536_332_536_3 * green + 0.051_445_992_9 * blue).cbrt();
    let medium = (0.211_903_498_2 * red + 0.680_699_545_1 * green + 0.107_396_956_6 * blue).cbrt();
    let short = (0.088_302_461_9 * red + 0.281_718_837_6 * green + 0.629_978_700_5 * blue).cbrt();
    [
        0.210_454_255_3 * long + 0.793_617_785_0 * medium - 0.004_072_046_8 * short,
        1.977_998_495_1 * long - 2.428_592_205_0 * medium + 0.450_593_709_9 * short,
        0.025_904_037_1 * long + 0.782_771_766_2 * medium - 0.808_675_766_0 * short,
    ]
}

/// The sRGB color of an `OKLab` color, clamped into the gamut.
fn srgb_of_oklab([lightness, a, b]: [f64; 3]) -> Rgb {
    let long = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let medium = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let short = (lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    let [red, green, blue] = [
        4.076_741_662_1 * long - 3.307_711_591_3 * medium + 0.230_969_929_2 * short,
        -1.268_438_004_6 * long + 2.609_757_401_1 * medium - 0.341_319_396_5 * short,
        -0.004_196_086_3 * long - 0.703_418_614_7 * medium + 1.707_614_701_0 * short,
    ]
    .map(|value| {
        let value = value.clamp(0.0, 1.0);
        let encoded = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..=255 first, so the cast is exact"
        )]
        let channel = (encoded * 255.0).round().clamp(0.0, 255.0) as u8;
        channel
    });
    Rgb(red, green, blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trips_srgb() {
        for color in [
            Rgb::default(),
            Rgb::WHITE,
            Rgb(230, 180, 60),
            Rgb(225, 70, 70),
            Rgb(30, 107, 152),
        ] {
            assert_eq!(srgb_of_oklab(oklab(color)), color);
        }
    }

    #[test]
    fn a_mix_starts_and_ends_at_its_colors() {
        let (from, to) = (Rgb(10, 200, 30), Rgb(250, 0, 90));
        assert_eq!(from.mix(to, 0.0), from);
        assert_eq!(from.mix(to, 1.0), to);
        assert_eq!(from.mix(to, 0.5), Rgb(130, 100, 60));
        assert_eq!(mix_oklab(from, to, 0.0), from);
        assert_eq!(mix_oklab(from, to, 1.0), to);
    }
}
