//! A line across a panel that names what stands under it.

use ratatui::layout::Rect;
use ratatui::text::Span;

use super::keys::{draw_keys, keys_width};
use crate::color::Rgb;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// How much of the subject's color the line starts with.
const TINT: f32 = 0.6;
/// Columns of line kept between what stands at its ends.
const LEAST_LINE: u16 = 3;

/// What stands at the right end of a rule: a note, and the keys that act on
/// the part under it.
pub(crate) type Tail = (String, &'static str);

fn tail_width((note, keys): &(&str, &str)) -> u16 {
    let note = if note.is_empty() {
        0
    } else {
        saturate_u16(display_width(note)) + 2
    };
    note + keys_width(keys)
}

/// Draws `lead`, then a line that loses the color `hue` on its way to the
/// right, then the first of `tails` that fits.
pub(crate) fn draw_rule(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (lead, hue): (&[Span<'_>], Rgb),
    tails: &[(&str, &str)],
    theme: &ThemePalette,
) {
    if row.is_empty() {
        return;
    }
    let mut x = row.x;
    for span in lead {
        let left = row.right().saturating_sub(x);
        (x, _) = canvas.buffer_mut().set_span(x, row.y, span, left);
    }
    if x > row.x {
        x += 1;
    }
    let room = row.right().saturating_sub(x);
    let tail = tails
        .iter()
        .copied()
        .find(|tail| tail_width(tail) + LEAST_LINE <= room);
    let end = row.right() - tail.as_ref().map_or(0, tail_width).min(room);
    let border = Rgb::from(theme.border);
    let length = f32::from(end.saturating_sub(x)).max(1.0);
    for at in x..end {
        let share = TINT * (1.0 - f32::from(at - x) / length);
        if let Some(cell) = canvas.buffer_mut().cell_mut((at, row.y)) {
            cell.set_symbol("─").set_fg(border.mix(hue, share).into());
        }
    }
    let Some((note, keys)) = tail else { return };
    let mut x = end;
    if !note.is_empty() {
        let text = format!(" {note} ");
        canvas
            .buffer_mut()
            .set_string(x, row.y, &text, theme.label_style());
        x += saturate_u16(display_width(&text));
    }
    if !keys.is_empty() {
        draw_keys(canvas, (x, row.y), keys, theme);
    }
}

/// [`draw_rule`] across `row` inside a panel, joined to the panel's borders
/// at both sides (D-116), so it parts the panel's fixed top from what turns
/// under it.
pub(crate) fn draw_divider(
    canvas: &mut Canvas<'_>,
    row: Rect,
    tails: &[Tail],
    theme: &ThemePalette,
) {
    if row.is_empty() {
        return;
    }
    let tails: Vec<(&str, &str)> = tails
        .iter()
        .map(|(note, keys)| (note.as_str(), *keys))
        .collect();
    let border = Rgb::from(theme.border);
    draw_rule(canvas, row, (&[], border), &tails, theme);
    for (x, joint) in [(row.x.checked_sub(1), "├"), (Some(row.right()), "┤")] {
        if let Some(cell) = x.and_then(|x| canvas.buffer_mut().cell_mut((x, row.y))) {
            cell.set_symbol(joint).set_fg(theme.border);
        }
    }
}
