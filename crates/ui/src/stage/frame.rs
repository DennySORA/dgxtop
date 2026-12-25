//! The cells of one frame, and the rows in which it can differ from the
//! frame before: a row nobody painted on is neither copied nor compared
//! again.

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect};

use crate::scene::Surface;

/// One frame, composed over the still cells of a view.
#[derive(Debug)]
pub(crate) struct Frame {
    cells: Buffer,
    /// Rows that no longer show the still cells.
    painted: Vec<bool>,
    /// Rows that may differ from the frame before.
    changed: Vec<bool>,
}

impl Frame {
    pub(super) fn new() -> Self {
        Self {
            cells: Buffer::empty(Rect::ZERO),
            painted: Vec::new(),
            changed: Vec::new(),
        }
    }

    /// A first frame that shows `cells`.
    #[cfg(test)]
    pub(crate) fn of(cells: &Buffer) -> Self {
        let mut frame = Self::new();
        frame.begin(cells, true);
        frame
    }

    /// Begins the next frame with the cells of `still`: all of them after
    /// it was drawn anew (`redrawn`), else the rows painted over.
    pub(super) fn begin(&mut self, still: &Buffer, redrawn: bool) {
        let width = usize::from(still.area.width).max(1);
        let height = usize::from(still.area.height);
        self.cells.resize(still.area);
        self.painted.resize(height, false);
        self.changed.resize(height, false);
        let flags = self.painted.iter_mut().zip(&mut self.changed);
        let rows = self.cells.content.chunks_mut(width);
        for ((row, still), (painted, changed)) in rows.zip(still.content.chunks(width)).zip(flags) {
            *changed = redrawn || *painted;
            *painted = false;
            if *changed {
                row.clone_from_slice(still);
            }
        }
    }

    /// The still cells in the rows of `area` are no longer the ones this
    /// frame began with.
    pub(super) fn outdate(&mut self, area: Rect) {
        for row in area.top()..area.bottom() {
            if let Some(painted) = self.painted.get_mut(usize::from(row)) {
                *painted = true;
            }
        }
    }

    pub(crate) const fn area(&self) -> Rect {
        self.cells.area
    }

    pub(crate) const fn cells(&self) -> &Buffer {
        &self.cells
    }

    pub(super) fn cell_mut(&mut self, at: impl Into<Position>) -> Option<&mut Cell> {
        let at = at.into();
        let row = usize::from(at.y);
        *self.painted.get_mut(row)? = true;
        *self.changed.get_mut(row)? = true;
        self.cells.cell_mut(at)
    }

    /// Its rows from the top, each with whether it may differ from the
    /// frame before.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (&[Cell], bool)> {
        let width = usize::from(self.cells.area.width).max(1);
        self.cells
            .content
            .chunks(width)
            .zip(self.changed.iter().copied())
    }
}

impl Surface for Frame {
    fn at(&mut self, x: u16, y: u16) -> Option<&mut Cell> {
        self.cell_mut((x, y))
    }
}
