//! A panel: a surface a little lighter than the screen, a rounded border
//! that takes the color of its subject at the title and loses it toward the
//! far corner, and at the right of the title the keys that act on it.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

use super::keys::{draw_keys, keys_width};
use super::parts::write_cut;
use super::rows::RowCursor;
use crate::color::Rgb;
use crate::format::{display_width, truncate_to_width, wrap_words};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// How much of the subject's color the border has at the title.
const TINT: f32 = 0.7;
/// The colored edge at the left of what the program says.
const EDGE: &str = "▌";
/// Columns of border kept between the title and the keys.
const LEAST_RULE: u16 = 2;

/// Draws a panel over `area`, its `title` in the color of its resource
/// (D-74); what is inside its border. At the right of the title stands the
/// first of `keys`, which act on the panel, that leaves it whole: the
/// fullest form comes first (D-70).
pub(crate) fn draw_panel(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    keys: &[&str],
    theme: &ThemePalette,
) -> Rect {
    let title = Span::styled(title, theme.section_title_style(title));
    draw_titled_panel(canvas, area, &[title], keys, theme)
}

/// [`draw_panel`] with a title of parts in styles of their own; the first
/// one's color is the panel's.
pub(crate) fn draw_titled_panel(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &[Span<'_>],
    keys: &[&str],
    theme: &ThemePalette,
) -> Rect {
    let area = area.intersection(canvas.area());
    if area.width < 2 || area.height < 2 {
        return Rect { height: 0, ..area };
    }
    let hue = title.first().and_then(|span| span.style.fg);
    let hue = hue.map_or_else(|| Rgb::from(theme.border), Rgb::from);
    draw_surface(canvas.buffer_mut(), area, hue, theme);
    let inside = area.width - 2;
    let top = Rect::new(area.x + 1, area.y, inside, 1);
    let mut label = vec![Span::raw(" ")];
    label.extend(title.iter().cloned());
    label.push(Span::raw(" "));
    let free = inside.saturating_sub(write_cut(canvas, top, &label));
    let fits = |keys: &&&str| keys_width(keys) + LEAST_RULE <= free;
    if let Some(keys) = keys.iter().find(fits)
        && !canvas.is_printed()
    {
        let width = keys_width(keys);
        let place = Rect::new(top.right() - width, area.y, width, 1);
        canvas.write(place, &" ".repeat(usize::from(width)), Style::new());
        draw_keys(canvas, (place.x, place.y), keys, theme);
    }
    Rect::new(area.x + 1, area.y + 1, inside, area.height - 2)
}

/// The rows a panel takes that only says why there is nothing in it.
pub(crate) const EMPTY_PANEL_ROWS: u16 = 3;

/// A panel that says why there is nothing in it.
pub(crate) fn draw_empty_panel(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    why: &str,
    theme: &ThemePalette,
) {
    let inner = draw_panel(canvas, area, title, &[], theme);
    say(canvas, inner, why, theme);
}

/// Writes a sentence into `area`, its words wrapped.
pub(crate) fn say(canvas: &mut Canvas<'_>, area: Rect, text: &str, theme: &ThemePalette) {
    let mut rows = RowCursor::new(area);
    for line in wrap_words(text, usize::from(area.width)) {
        if let Some(row) = rows.next_row() {
            canvas.write(row, &line, theme.muted_style());
        }
    }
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
