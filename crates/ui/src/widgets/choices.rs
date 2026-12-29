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
    /// What waits there, in the color of how much it matters: ` 3`.
    pub badge: Option<(String, Color)>,
    pub hit: Hit,
}

impl Choice {
    /// Its columns with a blank one at each side.
    fn width(&self) -> u16 {
        let badge = self.badge.as_ref();
        let badge = badge.map_or(0, |(text, _)| display_width(text) + 1);
        saturate_u16(display_width(&self.text) + badge) + 2
    }
}

/// The columns that all of `choices` take.
pub(crate) fn choices_width(choices: &[Choice]) -> u16 {
    choices
        .iter()
        .map(Choice::width)
        .fold(0, u16::saturating_add)
}

/// Stands where choices are left out.
const MORE: &str = "…";

/// Draws `choices` from the left end of `row`, the light `of` behind the
/// chosen one; what is left of the row. Where they do not all fit, the
/// chosen one and the one after it are among those that show.
pub(crate) fn draw_choices(
    canvas: &mut Canvas<'_>,
    row: Rect,
    of: &'static str,
    choices: impl IntoIterator<Item = Choice>,
    theme: &ThemePalette,
) -> Rect {
    let mut rest = row;
    let choices: Vec<Choice> = choices.into_iter().collect();
    let widths: Vec<u16> = choices.iter().map(Choice::width).collect();
    let first = first_shown(&choices, &widths, row.width);
    if first > 0 {
        canvas.write(row, MORE, theme.muted_style());
    }
    let shown = choices.into_iter().zip(widths).skip(first);
    for (choice, width) in shown {
        let text = format!(" {} ", choice.text);
        if width > rest.width {
            canvas.write(rest, MORE, theme.muted_style());
            break;
        }
        let place = Rect { width, ..rest };
        let style = match (choice.color, choice.chosen) {
            (Some(color), chosen) => bold_if(Style::new().fg(color), chosen),
            (None, true) => bold_if(theme.text_style(), true),
            (None, false) => theme.muted_style(),
        };
        canvas.write(place, &text, style);
        if let Some((badge, color)) = &choice.badge {
            let wide = saturate_u16(display_width(badge)) + 1;
            let at = Rect {
                x: place.right() - wide,
                width: wide,
                ..place
            };
            canvas.write(at, badge, bold_if(Style::new().fg(*color), true));
        }
        if choice.chosen {
            light_box(canvas, place, of, choice.color, theme);
        }
        canvas.hit(place, choice.hit);
        rest.x += width;
        rest.width -= width;
    }
    rest
}

/// The first of `choices` that shows in `room` columns.
fn first_shown(choices: &[Choice], widths: &[u16], room: u16) -> usize {
    let Some(chosen) = choices.iter().position(|choice| choice.chosen) else {
        return 0;
    };
    let last = (chosen + 1).min(widths.len() - 1);
    let fits = |first: &usize| widths[*first..=last].iter().sum::<u16>() <= room;
    (0..chosen).find(fits).unwrap_or(chosen)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;

    /// Where the choices do not all fit, the chosen one shows with the next
    /// beside it, and a mark stands where others are left out.
    #[test]
    fn the_chosen_one_stays_in_sight() {
        let row = |chosen: usize, width: u16| {
            let sizes = ["1m", "5m", "10m", "30m", "1h", "24h"].into_iter();
            let choices = sizes.enumerate().map(|(index, size)| Choice {
                badge: None,
                text: size.to_owned(),
                chosen: index == chosen,
                color: None,
                hit: Hit::Setting(index),
            });
            let choices: Vec<Choice> = choices.collect();
            let screen = at_rest(Rect::new(0, 0, width, 1), |canvas| {
                draw_choices(canvas, canvas.area(), "bar", choices, ThemePalette::dark());
            });
            screen.row(0).trim_end().to_owned()
        };
        assert_eq!(row(0, 40), " 1m  5m  10m  30m  1h  24h");
        assert_eq!(row(0, 14), " 1m  5m  10m …");
        for (chosen, size) in ["1m", "5m", "10m", "30m", "1h", "24h"].iter().enumerate() {
            let shown = row(chosen, 14);
            assert!(shown.contains(size), "{size} in {shown}");
        }
    }
}
