//! One row of parts, each in a style of its own.

use ratatui::layout::Rect;
use ratatui::text::Span;

use crate::format::{display_width, truncate_to_width};
use crate::num::saturate_u16;
use crate::scene::Canvas;

/// Blank columns kept between the two ends of a row.
const GAP: u16 = 1;

/// The columns that `parts` take.
pub(crate) fn parts_width(parts: &[Span<'_>]) -> u16 {
    let widths = parts.iter().map(|part| display_width(&part.content));
    saturate_u16(widths.sum())
}

/// Writes `parts` from the left of `row`, with a `…` where they are cut at
/// its end; the columns they took.
pub(crate) fn write_cut(canvas: &mut Canvas<'_>, row: Rect, parts: &[Span<'_>]) -> u16 {
    if row.is_empty() {
        return 0;
    }
    // A part that ends right before the edge cannot tell that more follow:
    // the last column is kept for the `…`.
    let is_cut = parts_width(parts) > row.width;
    let mut left = row;
    left.width -= u16::from(is_cut);
    for part in parts {
        let is_last = display_width(&part.content) > usize::from(left.width);
        let room = left.width + u16::from(is_last);
        let text = if is_last {
            // Longer than its room in any case, so it ends in the `…`.
            truncate_to_width(&format!("{}  ", part.content), usize::from(room))
        } else {
            part.content.to_string()
        };
        canvas.write(
            Rect {
                width: room,
                ..left
            },
            &text,
            part.style,
        );
        let taken = saturate_u16(display_width(&text));
        left.x += taken;
        left.width = left.width.saturating_sub(taken);
        if is_last {
            break;
        }
    }
    left.x - row.x
}

/// Writes `parts` at the right end of `row`, unless they are longer; what is
/// left of the row before them.
pub(crate) fn write_at_end(canvas: &mut Canvas<'_>, row: Rect, parts: &[Span<'_>]) -> Rect {
    let wide = parts_width(parts);
    if wide == 0 || wide > row.width {
        return row;
    }
    let end = Rect {
        x: row.right() - wide,
        width: wide,
        ..row
    };
    write_cut(canvas, end, parts);
    Rect {
        width: row.width - wide,
        ..row
    }
}

/// Writes `start` at the left end of `row` and `end` at the right one, which
/// gives way last.
pub(crate) fn write_between(
    canvas: &mut Canvas<'_>,
    row: Rect,
    start: &[Span<'_>],
    end: &[Span<'_>],
) {
    let mut left = write_at_end(canvas, row, end);
    if left.width < row.width {
        left.width = left.width.saturating_sub(GAP);
    }
    write_cut(canvas, left, start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;

    #[test]
    fn the_end_of_a_row_stays_whole_and_its_start_is_cut() {
        let start = [Span::raw("sudden stop"), Span::raw("  machine")];
        let end = [Span::raw("since "), Span::raw("12-14")];
        let row = |width: u16| {
            let area = Rect::new(0, 0, width, 1);
            let screen = at_rest(area, |canvas| write_between(canvas, area, &start, &end));
            screen.row(0)
        };
        assert_eq!(row(33), "sudden stop  machine  since 12-14");
        assert_eq!(row(27), "sudden stop  m… since 12-14");
        assert_eq!(row(18), "sudde… since 12-14");
        assert_eq!(row(10), "sudden st…", "no room for the end");
        assert_eq!(row(24), "sudden stop… since 12-14", "cut between two parts");
    }
}
