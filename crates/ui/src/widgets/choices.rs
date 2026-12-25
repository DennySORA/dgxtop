//! One of several, side by side: a chart's bar sizes, the GPUs of a host. A
//! light stands behind the one that is chosen and glides to the next.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::color::Rgb;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit, Light};
use crate::theme::ThemePalette;

/// One thing to choose, in a color of its own if it has one, and what a
/// click on it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub text: String,
    pub chosen: bool,
    pub color: Option<Color>,
    pub hit: Hit,
}

/// Draws `choices` from the left end of `row`, as far as they fit, the
/// light `of` behind the chosen one; what is left of the row.
pub(crate) fn draw_choices(
    canvas: &mut Canvas<'_>,
    row: Rect,
    of: &'static str,
    choices: impl IntoIterator<Item = Choice>,
    theme: &ThemePalette,
) -> Rect {
    let mut rest = row;
    for choice in choices {
        let text = format!(" {} ", choice.text);
        let width = saturate_u16(display_width(&text));
        if width > rest.width {
            break;
        }
        let place = Rect { width, ..rest };
        let style = match (choice.color, choice.chosen) {
            (Some(color), chosen) => bold_if(Style::new().fg(color), chosen),
            (None, true) => bold_if(theme.text_style(), true),
            (None, false) => theme.muted_style(),
        };
        canvas.write(place, &text, style);
        if choice.chosen {
            light_box(canvas, place, of, choice.color, theme);
        }
        canvas.hit(place, choice.hit);
        rest.x += width;
        rest.width -= width;
    }
    rest
}

const fn bold_if(style: Style, chosen: bool) -> Style {
    if chosen {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

/// The light `of` behind what is chosen, in its color if it has one.
pub(crate) fn light_box(
    canvas: &mut Canvas<'_>,
    area: Rect,
    of: &'static str,
    color: Option<Color>,
    theme: &ThemePalette,
) {
    let hue = Rgb::from(color.unwrap_or(theme.primary));
    canvas.light(Light {
        of,
        area,
        fill: (theme.surface.mix(hue, 0.36), theme.surface.mix(hue, 0.24)),
        ink: None,
    });
}

/// Lights the chosen row of a list, brightest at its left end.
pub(crate) fn light_row(
    canvas: &mut Canvas<'_>,
    row: Rect,
    of: &'static str,
    theme: &ThemePalette,
) {
    let hue = Rgb::from(theme.primary);
    canvas.light(Light {
        of,
        area: row,
        fill: (theme.surface.mix(hue, 0.34), theme.surface.mix(hue, 0.08)),
        ink: None,
    });
}
