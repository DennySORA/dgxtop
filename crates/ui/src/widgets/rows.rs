//! The rows of an area, handed out from the top, and two halves of a row.

use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::scene::Canvas;

/// Hands out the rows of an area, one or several at a time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RowCursor {
    left: Rect,
}

impl RowCursor {
    pub(crate) const fn new(area: Rect) -> Self {
        Self { left: area }
    }

    pub(crate) const fn width(self) -> u16 {
        self.left.width
    }

    pub(crate) const fn remaining(self) -> u16 {
        self.left.height
    }

    pub(crate) fn next_row(&mut self) -> Option<Rect> {
        self.take(1)
    }

    /// The next `rows` rows, or as many as are left; none without any.
    pub(crate) fn take(&mut self, rows: u16) -> Option<Rect> {
        let height = rows.min(self.left.height);
        let taken = Rect {
            height,
            ..self.left
        };
        self.left.y += height;
        self.left.height -= height;
        (!taken.is_empty()).then_some(taken)
    }

    pub(crate) fn rest(&mut self) -> Option<Rect> {
        self.take(self.left.height)
    }

    /// Writes `lines` into the next rows, as many as there are rows for.
    pub(crate) fn write(&mut self, canvas: &mut Canvas<'_>, lines: &[Line<'_>]) {
        for line in lines {
            let Some(row) = self.next_row() else { return };
            canvas.line(row, line);
        }
    }
}

/// `area` in two, `left_width` columns and what a gutter of one leaves.
pub(crate) fn split_columns(area: Rect, left_width: u16) -> (Rect, Rect) {
    let width = left_width.min(area.width);
    let taken = left_width.saturating_add(1).min(area.width);
    let left = Rect { width, ..area };
    let right = Rect {
        x: area.x + taken,
        width: area.width - taken,
        ..area
    };
    (left, right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_handed_out_until_none_is_left() {
        let mut rows = RowCursor::new(Rect::new(2, 1, 9, 5));
        assert_eq!(rows.next_row(), Some(Rect::new(2, 1, 9, 1)));
        assert_eq!(rows.take(3), Some(Rect::new(2, 2, 9, 3)));
        assert_eq!(rows.take(0), None);
        assert_eq!(rows.take(4), Some(Rect::new(2, 5, 9, 1)));
        assert_eq!((rows.rest(), rows.remaining()), (None, 0));
    }

    #[test]
    fn a_split_keeps_a_gutter_and_never_leaves_the_area() {
        let (left, right) = split_columns(Rect::new(0, 0, 10, 2), 4);
        assert_eq!((left.width, right.x, right.width), (4, 5, 5));
        let (left, right) = split_columns(Rect::new(0, 0, 3, 1), 5);
        assert_eq!((left.width, right.width), (3, 0));
    }
}
