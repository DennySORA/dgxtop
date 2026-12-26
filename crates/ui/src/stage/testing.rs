//! A drawing for the tests to look at.

use std::ops::Index;
use std::time::Duration;

use dgxtop_core::config::Motion;
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;

use super::{Need, Stage};
use crate::scene::{Canvas, Hit, Scene};

/// What stands on a screen, and what a click does there.
#[derive(Debug)]
pub(crate) struct Screen {
    pub cells: Buffer,
    pub scene: Scene,
}

/// What `paint` leaves on a screen of `area` once everything stands still.
pub(crate) fn at_rest(area: Rect, paint: impl FnOnce(&mut Canvas<'_>)) -> Screen {
    let mut stage = Stage::new(Motion::Off, false);
    stage.draw(area, Duration::ZERO, |canvas| {
        paint(canvas);
        None
    });
    let (frame, need) = stage.frame(Duration::ZERO);
    assert_eq!(need, Need::Rest);
    Screen {
        cells: frame.cells().clone(),
        scene: std::mem::take(&mut stage.scene),
    }
}

impl Screen {
    /// The text of row `y`.
    pub(crate) fn row(&self, y: u16) -> String {
        (self.cells.area.left()..self.cells.area.right())
            .map(|x| self.cells[(x, y)].symbol())
            .collect()
    }

    /// The text of every row.
    pub(crate) fn rows(&self) -> Vec<String> {
        (self.cells.area.top()..self.cells.area.bottom())
            .map(|y| self.row(y))
            .collect()
    }

    pub(crate) fn text(&self) -> String {
        self.rows().join("\n")
    }

    pub(crate) fn contains(&self, needle: &str) -> bool {
        self.rows().iter().any(|row| row.contains(needle))
    }

    /// The first row that holds `needle`.
    pub(crate) fn row_of(&self, needle: &str) -> Option<u16> {
        let found = self.rows().iter().position(|row| row.contains(needle))?;
        u16::try_from(found).ok()
    }

    /// Where a click does `hit`.
    pub(crate) fn area_of(&self, hit: &Hit) -> Option<Rect> {
        let found = self.scene.hits.iter().find(|(_, other)| other == hit);
        found.map(|(area, _)| *area)
    }

    /// The first cell of `words`.
    pub(crate) fn place_of(&self, words: &str) -> Option<(u16, u16)> {
        let y = self.row_of(words)?;
        let row = self.row(y);
        let before = row.get(..row.find(words)?)?.chars().count();
        Some((u16::try_from(before).ok()?, y))
    }
}

impl Index<(u16, u16)> for Screen {
    type Output = Cell;

    fn index(&self, at: (u16, u16)) -> &Cell {
        &self.cells[at]
    }
}
