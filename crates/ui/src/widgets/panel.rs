//! A panel: a surface a little lighter than the screen, a rounded border
//! that takes the color of its subject at the title and loses it toward the
//! far corner, and at the right of the title the keys that act on it.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::keys::{draw_keys, keys_width};
use crate::color::Rgb;
use crate::format::{display_width, truncate_to_width};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// How much of the subject's color the border has at the title.
const TINT: f32 = 0.7;
/// The colored edge at the left of what the program says.
pub(crate) const EDGE: &str = "▌";
/// Columns of border kept between the title and the keys.
const LEAST_RULE: u16 = 2;

/// Draws a panel over `area` with its `title` in `style`; what is inside
/// its border. Keys that would crowd the title are left out: it says what
/// the panel shows.
pub(crate) fn draw_panel(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (title, style): (&str, Style),
    keys: &str,
    theme: &ThemePalette,
) -> Rect {
    let area = area.intersection(canvas.area());
    if area.width < 2 || area.height < 2 {
        return Rect { height: 0, ..area };
    }
    let hue = style.fg.map_or_else(|| Rgb::from(theme.border), Rgb::from);
    draw_surface(canvas.buffer_mut(), area, hue, theme);
    let room = usize::from(area.width - 2);
    let label = truncate_to_width(&format!(" {title} "), room);
    canvas
        .buffer_mut()
        .set_string(area.x + 1, area.y, &label, style);
    if !keys.is_empty() && keys_fit(area.width, title, keys) {
        let x = area.right() - 1 - keys_width(keys);
        canvas.buffer_mut().set_string(
            x,
            area.y,
            " ".repeat(usize::from(keys_width(keys))),
            Style::new(),
        );
        draw_keys(canvas, (x, area.y), keys, theme);
    }
    Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2)
}

/// Writes `text` into the right end of the lower border of the panel over
/// `area`, so a word about its rows costs none of them.
pub(crate) fn note_on_border(
    canvas: &mut Canvas<'_>,
    area: Rect,
    text: &str,
    theme: &ThemePalette,
) {
    let area = area.intersection(canvas.area());
    if text.is_empty() || area.width < 6 || area.height < 2 {
        return;
    }
    let label = truncate_to_width(&format!(" {text} "), usize::from(area.width - 4));
    let x = area.right() - 2 - saturate_u16(display_width(&label));
    canvas
        .buffer_mut()
        .set_string(x, area.bottom() - 1, &label, theme.label_style());
}

/// Says on the border of a panel how many rows its table leaves out.
pub(crate) fn note_hidden_rows(
    canvas: &mut Canvas<'_>,
    area: Rect,
    hidden: usize,
    theme: &ThemePalette,
) {
    if hidden > 0 {
        note_on_border(canvas, area, &format!("+{hidden} more"), theme);
    }
}

/// The surface inside its rounded border, which is tinted with `hue` at the
/// first corner.
fn draw_surface(cells: &mut Buffer, area: Rect, hue: Rgb, theme: &ThemePalette) {
    let border = Rgb::from(theme.border);
    let (right, bottom) = (area.right() - 1, area.bottom() - 1);
    for position in area.positions() {
        let Some(cell) = cells.cell_mut(position) else {
            continue;
        };
        cell.reset();
        cell.set_bg(theme.surface.into());
        let (x, y) = (position.x, position.y);
        let symbol = match (x == area.x, x == right, y == area.y, y == bottom) {
            (true, _, true, _) => "╭",
            (_, true, true, _) => "╮",
            (true, _, _, true) => "╰",
            (_, true, _, true) => "╯",
            (true, ..) | (_, true, ..) => "│",
            (_, _, true, _) | (.., true) => "─",
            _ => continue,
        };
        let across = f32::from(x - area.x) / f32::from(area.width);
        let down = f32::from(y - area.y) / f32::from(area.height);
        let tint = TINT * (1.0 - across * 1.25 - down * 1.1).max(0.0);
        cell.set_symbol(symbol).set_fg(border.mix(hue, tint).into());
    }
}

/// Fills `cells` with a card that lies above the view: half a row of margin
/// above and below its text, and an edge in the color `hue` of what it says.
pub(crate) fn paint_card(cells: &mut Buffer, hue: Rgb, theme: &ThemePalette) {
    let area = cells.area;
    let card = theme.raised.into();
    for position in area.positions() {
        let Some(cell) = cells.cell_mut(position) else {
            continue;
        };
        if position.y == area.y {
            cell.set_symbol("▄").set_fg(card);
        } else if position.y == area.bottom() - 1 {
            cell.set_symbol("▀").set_fg(card);
        } else {
            cell.set_bg(card);
            if position.x == area.x {
                cell.set_symbol(EDGE).set_fg(hue.into());
            }
        }
    }
}

/// Whether `keys` fit at the right of the title of a panel `width` wide.
pub(crate) fn keys_fit(width: u16, title: &str, keys: &str) -> bool {
    let title = saturate_u16(display_width(title)).saturating_add(2);
    let taken = title.saturating_add(keys_width(keys)).saturating_add(2);
    width >= taken.saturating_add(LEAST_RULE)
}
