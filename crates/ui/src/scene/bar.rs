//! Bars of blocks three quarters of a row high.
//!
//! A bar stands on the floor of its row, so it never touches its neighbor.
//! Ends between two cells show as a share of color, which reads as a smooth
//! edge.

use ratatui::buffer::{Buffer, Cell};

use super::{Bar, Mark};
use crate::color::Rgb;
use crate::motion::glow;

/// One cell of a bar, filled or track.
pub(crate) const BAR_CELL: &str = "▆";

/// How much of its color a lit bar keeps far from its tip, and how many
/// cells before the tip it starts to brighten.
const EMBER: f32 = 0.66;
const TAIL: f32 = 9.0;
/// Steps of that brightening: neighbors share a shade, so a tip that moves
/// on repaints a few cells and not the whole bar.
const SHADES: f32 = 12.0;
/// How much white the very tip takes.
const SPARK: f32 = 0.22;

/// Cells that can be painted on.
pub(crate) trait Surface {
    /// The cell in column `x` of row `y`, if there is one.
    fn at(&mut self, x: u16, y: u16) -> Option<&mut Cell>;
}

impl Surface for Buffer {
    fn at(&mut self, x: u16, y: u16) -> Option<&mut Cell> {
        self.cell_mut((x, y))
    }
}

/// Paints `bar`, whose marks stand at `marks` now.
pub(crate) fn paint_bar(surface: &mut impl Surface, bar: &Bar, marks: &[Mark]) {
    let Bar {
        area, track, lit, ..
    } = *bar;
    let end_of = |mark: &Mark| {
        if bar.is_plain {
            mark.end.round()
        } else {
            mark.end
        }
    };
    let tip = marks.last().map_or(0.0, end_of);
    for (index, x) in (0_u16..).zip(area.left()..area.right()) {
        let left = f32::from(index);
        let mut cell_color = Blend::default();
        let mut start = 0.0_f32;
        for mark in marks {
            let end = end_of(mark);
            let share = end.min(left + 1.0) - start.max(left);
            start = start.max(end);
            if share > 0.0 {
                let own = if lit {
                    lit_color(mark.color, track, tip - left - 1.0)
                } else {
                    mark.color
                };
                cell_color.add(own, share);
            }
        }
        if let Some(cell) = surface.at(x, area.y) {
            cell.set_symbol(BAR_CELL)
                .set_fg(cell_color.over(track).into());
        }
    }
}

/// The colors that share one cell, each by how much of it it covers.
#[derive(Debug, Clone, Copy, Default)]
struct Blend {
    color: Rgb,
    covered: f32,
}

impl Blend {
    fn add(&mut self, color: Rgb, share: f32) {
        self.covered += share;
        self.color = self.color.mix(color, share / self.covered);
    }

    /// The blend with `ground` in what nothing covers.
    fn over(self, ground: Rgb) -> Rgb {
        ground.mix(self.color, self.covered)
    }
}

/// The color of a lit bar `before` cells before its tip.
fn lit_color(color: Rgb, track: Rgb, before: f32) -> Rgb {
    let before = before.max(0.0);
    let shade = EMBER + (1.0 - EMBER) * (glow(before, TAIL) * SHADES).round() / SHADES;
    let lit = track.mix(color, shade);
    if before < 1.0 {
        lit.mix(Rgb::WHITE, SPARK * (1.0 - before))
    } else {
        lit
    }
}
