//! A 24-bit color in those a terminal has.

use crate::color::{Rgb, oklab};
use crate::theme::color_of_sixteen;

/// From this lightness on something is lit, or it is where it has this much
/// color of its own; what is behind text, and the empty part of a bar, is
/// neither.
const LIT: (f64, f64) = (0.42, 0.05);
/// The same for a cell of a bar, whose last one is only partly filled: from
/// about half of it on it counts as full.
const LIT_BAR: (f64, f64) = (0.5, 0.098);
/// Less than this and it is a gray: of a text, whose grays are bluish, and
/// of what fills a cell, whose colors fade.
const GRAY_TEXT: f64 = 0.07;
const GRAY_FILLING: f64 = 0.045;
/// The lightness from which a gray is white, and light.
const WHITE: f64 = 0.86;
const LIGHT: f64 = 0.62;
/// From this lightness on a color is a bright one.
const BRIGHT: f64 = 0.55;
/// The first of the bright colors.
pub(super) const FIRST_BRIGHT: u8 = 8;
pub(super) const BLACK: u8 = 0;
const BLUE: u8 = 4;
const LIGHT_GRAY: u8 = 7;
const DARK_GRAY: u8 = 8;
pub(super) const WHITE_OF_SIXTEEN: u8 = 15;

/// The angles of the six hues of a console in `OKLab`, with their numbers.
const HUES: [(f64, u8); 6] = [
    (29.0, 1),
    (100.0, 3),
    (143.0, 2),
    (195.0, 6),
    (260.0, 4),
    (328.0, 5),
];

/// How much more than its light the hue of a color says.
const HUE: f64 = 10.0;

/// The values a channel has in the cube of the xterm palette.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
/// Where the cube and the grays begin in the palette. The sixteen before
/// them look different on every terminal.
const FIRST_OF_CUBE: u8 = 16;
const FIRST_GRAY: u8 = 232;

/// How much color there is in the `a` and `b` of an `OKLab` color.
fn chroma(a: f64, b: f64) -> f64 {
    (a * a + b * b).sqrt()
}

/// Whether `color` stands out from the ground, or in a bar from its track.
pub(super) fn is_lit(color: Rgb, is_bar: bool) -> bool {
    let [lightness, a, b] = oklab(color);
    let (light, colored) = if is_bar { LIT_BAR } else { LIT };
    lightness >= light || chroma(a, b) >= colored
}

/// Whether it has a number of its own among sixteen, however dark it is.
pub(super) fn is_named(color: Rgb) -> bool {
    color_of_sixteen(color).is_some()
}

/// Whether text of this color is set back.
pub(super) fn is_dim(color: Rgb) -> bool {
    oklab(color)[0] < LIGHT
}

/// The one of a console's sixteen colors that says the same as this color of
/// a text. The hue counts more than the shade: green, yellow and red mean
/// something.
pub(super) fn of_sixteen(color: Rgb) -> u8 {
    color_of_sixteen(color).unwrap_or_else(|| nearest_hue(color, GRAY_TEXT))
}

/// The same for what fills a cell. In a bar and in a chart the shade only
/// says where light falls, and two of them would look like two parts.
pub(super) fn of_filling(color: Rgb) -> u8 {
    color_of_sixteen(color).unwrap_or_else(|| match nearest_hue(color, GRAY_FILLING) {
        hue @ 1..=6 => hue + FIRST_BRIGHT,
        other => other,
    })
}

fn nearest_hue(color: Rgb, gray: f64) -> u8 {
    let [lightness, a, b] = oklab(color);
    if chroma(a, b) < gray {
        return if lightness >= WHITE {
            WHITE_OF_SIXTEEN
        } else if lightness >= LIGHT {
            LIGHT_GRAY
        } else {
            DARK_GRAY
        };
    }
    let angle = b.atan2(a).to_degrees().rem_euclid(360.0);
    let away = |hue: f64| {
        let between = (angle - hue).abs();
        between.min(360.0 - between)
    };
    let nearest = HUES
        .iter()
        .min_by(|(left, _), (right, _)| away(*left).total_cmp(&away(*right)));
    let hue = nearest.map_or(LIGHT_GRAY, |(_, number)| *number);
    if lightness >= BRIGHT {
        hue + FIRST_BRIGHT
    } else {
        hue
    }
}

/// The one of a console's eight backgrounds that says the same as `color`,
/// which is lit. There is no dark gray among them.
pub(super) fn behind(color: Rgb) -> u8 {
    match of_sixteen(color) % FIRST_BRIGHT {
        BLACK => BLUE,
        hue => hue,
    }
}

/// The one of the 256 colors of the xterm palette nearest to the eye. A
/// step aside in its hue counts [`HUE`] times one in light: else a yellow
/// bar whose light fades has a part in olive and one in pink.
pub(super) fn of_palette(color: Rgb) -> u8 {
    let [light, a, b] = oklab(color);
    let away = |number: &u8| {
        let [its_light, its_a, its_b] = oklab(palette(*number));
        let aside = (a - its_a).powi(2) + (b - its_b).powi(2);
        let faded = (chroma(a, b) - chroma(its_a, its_b)).powi(2);
        (light - its_light).powi(2) + faded + HUE * (aside - faded)
    };
    let numbers = FIRST_OF_CUBE..=u8::MAX;
    let nearest = numbers.min_by(|left, right| away(left).total_cmp(&away(right)));
    nearest.unwrap_or(FIRST_OF_CUBE)
}

/// The color `number` of the xterm palette has, from the cube on.
fn palette(number: u8) -> Rgb {
    if number >= FIRST_GRAY {
        let gray = 8 + 10 * (number - FIRST_GRAY);
        return Rgb(gray, gray, gray);
    }
    let place = number.saturating_sub(FIRST_OF_CUBE);
    let channel = |step: u8| CUBE.get(usize::from(step % 6)).copied().unwrap_or(0);
    Rgb(channel(place / 36), channel(place / 6), channel(place))
}

#[cfg(test)]
mod tests {
    use dgxtop_core::config::Theme;

    use super::*;
    use crate::theme::ThemePalette;

    const THEMES: [Theme; 4] = [Theme::Dark, Theme::Cyan, Theme::Green, Theme::Amber];

    /// Eight GPUs, and eight programs on one bar, stay apart.
    #[test]
    fn what_a_color_names_keeps_one_of_its_own() {
        let theme = ThemePalette::dark();
        let gpus: Vec<Rgb> = (0..8).map(|it| theme.gpu_color(it).into()).collect();
        let programs: Vec<Rgb> = (0..8).map(|it| theme.process_color(it).into()).collect();
        for named in [gpus, programs] {
            for fit in [of_sixteen, of_palette] {
                let mut numbers: Vec<u8> = named.iter().map(|color| fit(*color)).collect();
                numbers.sort_unstable();
                numbers.dedup();
                assert_eq!(numbers.len(), named.len(), "{numbers:?}");
                assert!(!numbers.contains(&BLACK));
            }
        }
    }

    /// Green, yellow and red say how much, on every theme and as far as a
    /// chart lets them fade.
    #[test]
    fn a_level_keeps_its_hue_and_what_is_empty_stays_dark() {
        for theme in THEMES.map(ThemePalette::for_theme) {
            let hue = |ratio: f64| of_sixteen(theme.level(ratio));
            assert_eq!([hue(0.0), hue(0.5), hue(1.0)], [10, 11, 9]);
            for step in 0..=20 {
                let color = theme.level(f64::from(step) / 20.0);
                let faded = color.mix(theme.surface, 0.62);
                assert!(is_lit(faded, false), "{color:?}");
                if step % 10 == 0 {
                    assert_eq!(of_filling(faded), of_sixteen(color), "{color:?}");
                }
                let ends = [0.2, 0.7].map(|share| theme.track.mix(color, share));
                assert_eq!(ends.map(|it| is_lit(it, true)), [false, true]);
            }
            for dark in [theme.ground, theme.surface, theme.raised, theme.track] {
                assert!(!is_lit(dark, false) && !is_lit(dark, true), "{dark:?}");
            }
        }
    }

    #[test]
    fn the_palette_has_its_cube_and_its_grays() {
        for (color, number) in [
            (Rgb(0, 0, 0), 16),
            (Rgb(255, 255, 255), 231),
            (Rgb(95, 135, 215), 68),
            (Rgb(128, 128, 128), 244),
        ] {
            assert_eq!(of_palette(color), number, "{color:?}");
            assert_eq!(palette(number), color);
        }
    }
}
