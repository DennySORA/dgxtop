//! The four themes. Each is one hue: its ground is nearly black, a panel a
//! little lighter, and grays carry a trace of it.

use dgxtop_core::config::Theme;
use ratatui::style::Color;

use super::ThemePalette;
use super::levels::Levels;
use crate::color::Rgb;

/// The colors of a theme before anything is mixed from them.
struct Base {
    ground: Rgb,
    surface: Rgb,
    raised: Rgb,
    track: Rgb,
    border: Rgb,
    text: Rgb,
    text_dim: Rgb,
    text_muted: Rgb,
    primary: Rgb,
    secondary: Rgb,
    accent: Rgb,
    low: Rgb,
    middle: Rgb,
    high: Rgb,
    brand: [Rgb; 3],
}

const DARK: Base = Base {
    ground: Rgb(7, 9, 17),
    surface: Rgb(13, 17, 29),
    raised: Rgb(30, 37, 60),
    track: Rgb(37, 43, 64),
    border: Rgb(48, 57, 84),
    text: Rgb(225, 230, 246),
    text_dim: Rgb(158, 167, 194),
    text_muted: Rgb(98, 110, 142),
    primary: Rgb(120, 170, 255),
    secondary: Rgb(150, 150, 220),
    accent: Rgb(204, 142, 240),
    low: Rgb(90, 200, 120),
    middle: Rgb(230, 180, 60),
    high: Rgb(225, 70, 70),
    brand: [Rgb(118, 226, 96), Rgb(0, 206, 236), Rgb(176, 124, 255)],
};

const CYAN: Base = Base {
    ground: Rgb(4, 11, 15),
    surface: Rgb(9, 19, 25),
    raised: Rgb(22, 42, 52),
    track: Rgb(31, 48, 57),
    border: Rgb(38, 62, 74),
    text: Rgb(228, 233, 239),
    text_dim: Rgb(154, 172, 187),
    text_muted: Rgb(92, 116, 128),
    primary: Rgb(0, 210, 210),
    secondary: Rgb(90, 134, 214),
    accent: Rgb(192, 122, 236),
    low: Rgb(80, 200, 120),
    middle: Rgb(230, 180, 40),
    high: Rgb(220, 60, 60),
    brand: [Rgb(0, 224, 200), Rgb(90, 156, 255), Rgb(204, 116, 246)],
};

const GREEN: Base = Base {
    ground: Rgb(5, 11, 7),
    surface: Rgb(11, 20, 14),
    raised: Rgb(26, 44, 31),
    track: Rgb(35, 50, 39),
    border: Rgb(44, 66, 50),
    text: Rgb(230, 235, 224),
    text_dim: Rgb(165, 173, 155),
    text_muted: Rgb(94, 116, 100),
    primary: Rgb(80, 220, 100),
    secondary: Rgb(0, 184, 184),
    accent: Rgb(230, 184, 52),
    low: Rgb(80, 220, 100),
    middle: Rgb(230, 180, 40),
    high: Rgb(220, 60, 60),
    brand: [Rgb(172, 232, 62), Rgb(60, 222, 132), Rgb(0, 204, 204)],
};

const AMBER: Base = Base {
    ground: Rgb(13, 9, 5),
    surface: Rgb(21, 16, 10),
    raised: Rgb(48, 37, 21),
    track: Rgb(56, 45, 29),
    border: Rgb(74, 60, 38),
    text: Rgb(240, 231, 217),
    text_dim: Rgb(170, 163, 150),
    text_muted: Rgb(128, 113, 88),
    primary: Rgb(240, 180, 40),
    secondary: Rgb(222, 126, 36),
    accent: Rgb(40, 190, 206),
    low: Rgb(80, 200, 120),
    middle: Rgb(240, 180, 40),
    high: Rgb(220, 60, 60),
    brand: [Rgb(255, 212, 74), Rgb(250, 152, 44), Rgb(236, 94, 74)],
};

pub(super) fn build(theme: Theme) -> ThemePalette {
    let base = match theme {
        Theme::Dark => DARK,
        Theme::Cyan => CYAN,
        Theme::Green => GREEN,
        Theme::Amber => AMBER,
    };
    ThemePalette {
        ground: base.ground,
        surface: base.surface,
        raised: base.raised,
        track: base.track,
        brand: base.brand,
        levels: Levels::between(base.low, base.middle, base.high),
        primary: base.primary.into(),
        secondary: base.secondary.into(),
        accent: base.accent.into(),
        text: base.text.into(),
        text_dim: base.text_dim.into(),
        text_muted: base.text_muted.into(),
        border: base.border.into(),
        success: base.low.into(),
        warning: base.middle.into(),
        danger: Color::from(base.high),
    }
}
