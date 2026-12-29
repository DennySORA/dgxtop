//! A line across a panel that names what stands under it.

use ratatui::layout::Rect;
use ratatui::text::Span;

use super::keys::{draw_keys, keys_width};
use crate::color::Rgb;
use crate::format::{counted, display_width};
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

/// The keys turning a view's pages (D-110, D-116), the fullest first.
pub(crate) type TurnKeys = [&'static str; 2];
pub(crate) const ARROWS_TURN: TurnKeys = ["j/k/↑/↓ page", "j/k page"];
/// Those of pages under a list, along which `↑`/`↓` go; `^U`/`^D` stand in
/// for PgUp/PgDn (D-111).
pub(crate) const PAGE_KEYS_TURN: TurnKeys = ["PgUp/PgDn/^U/^D page", "^U/^D page"];

/// What the divider over the pages of a view says (D-116): `page 1 of 3 ·
/// next: PCIe, Thermal`, then the next page's count of `noun`s, then the
/// place alone, each with the `keys` turning pages, then shorter keys and
/// `1/3`; nothing on one page. `next` names what the next page holds, what
/// stands there in two parts once.
pub(crate) fn page_tails(
    (page, count): (usize, usize),
    mut next: Vec<String>,
    noun: &str,
    keys: TurnKeys,
) -> Vec<Tail> {
    if count < 2 {
        return Vec::new();
    }
    next.dedup();
    let [full, short] = keys;
    let place = format!("page {} of {count}", page + 1);
    let mut tails = Vec::new();
    if !next.is_empty() {
        let names = [next.join(", "), counted(next.len(), noun)];
        tails.extend(names.map(|names| (format!("{place} · next: {names}"), full)));
    }
    let brief = format!("{}/{count}", page + 1);
    tails.extend([
        (place.clone(), full),
        (place, short),
        (brief.clone(), short),
        (brief, ""),
    ]);
    tails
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
    // On a border the times of a chart may stand there.
    for at in end..row.right() {
        if let Some(cell) = canvas.buffer_mut().cell_mut((at, row.y)) {
            cell.set_symbol(" ");
        }
    }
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

/// Puts what a divider would say on the lower border under `inside`, all
/// there is in a panel: a short screen has no row for one.
pub(crate) fn draw_on_border(
    canvas: &mut Canvas<'_>,
    inside: Rect,
    tails: &[Tail],
    theme: &ThemePalette,
) {
    if !tails.is_empty() {
        let border = Rect::new(inside.x, inside.bottom(), inside.width, 1);
        draw_rule(
            canvas,
            border,
            (&[], theme.border.into()),
            &borrowed(tails),
            theme,
        );
    }
}

fn borrowed(tails: &[Tail]) -> Vec<(&str, &str)> {
    let tails = tails.iter();
    tails.map(|(note, keys)| (note.as_str(), *keys)).collect()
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
    let tails = borrowed(tails);
    let border = Rgb::from(theme.border);
    draw_rule(canvas, row, (&[], border), &tails, theme);
    for (x, joint) in [(row.x.checked_sub(1), "├"), (Some(row.right()), "┤")] {
        if let Some(cell) = x.and_then(|x| canvas.buffer_mut().cell_mut((x, row.y))) {
            cell.set_symbol(joint).set_fg(theme.border);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;

    /// What stood on a border before does not show between a note and its
    /// keys.
    #[test]
    fn a_tail_leaves_nothing_of_what_stood_there() {
        let theme = ThemePalette::dark();
        let inside = Rect::new(1, 0, 40, 1);
        let screen = at_rest(Rect::new(0, 0, 42, 2), |canvas| {
            let border = Rect::new(0, 1, 42, 1);
            canvas.write(border, &"20:37".repeat(8), theme.text_style());
            let tails = page_tails((0, 2), Vec::new(), "part", ARROWS_TURN);
            draw_on_border(canvas, inside, &tails, theme);
        });
        let row = screen.row(1);
        assert!(row.contains("─ page 1 of 2  j/k/↑/↓ page"), "{row}");
    }

    /// A page's divider (D-116) names the page and what comes next, the
    /// next page's titles giving way first, then the keys' arrows, then the
    /// words.
    #[test]
    fn a_page_divider_gives_way_from_the_next_titles_on() {
        let next = ["Tasks", "Tasks", "Disk"].map(str::to_owned).to_vec();
        let tails = page_tails((0, 2), next.clone(), "panel", ARROWS_TURN);
        let tails: Vec<(&str, &str)> = tails
            .iter()
            .map(|(note, keys)| (note.as_str(), *keys))
            .collect();
        assert_eq!(
            tails,
            [
                ("page 1 of 2 · next: Tasks, Disk", "j/k/↑/↓ page"),
                ("page 1 of 2 · next: 2 panels", "j/k/↑/↓ page"),
                ("page 1 of 2", "j/k/↑/↓ page"),
                ("page 1 of 2", "j/k page"),
                ("1/2", "j/k page"),
                ("1/2", ""),
            ]
        );
        let last = page_tails((1, 2), Vec::new(), "panel", ARROWS_TURN);
        assert_eq!(last[0], ("page 2 of 2".to_owned(), "j/k/↑/↓ page"));
        assert_eq!(page_tails((0, 1), next, "panel", ARROWS_TURN), []);
    }
}
