//! From numbers to cells: bars of blocks three quarters of a row high, and
//! charts of block columns.
//!
//! A bar stands on the floor of its row and a chart leaves the top quarter
//! of its rows empty, so neither ever touches its neighbor. Ends between two
//! cells show as a share of color, which reads as a smooth edge.

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;

use super::{Mark, Paint, Part};
use crate::color::Rgb;
use crate::motion::glow;

/// One cell of a bar, filled or track.
pub(crate) const BAR: &str = "▆";
/// The glyphs of a column by how many eighths of the cell they fill.
const LEVELS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
/// Eighths of one row.
const ROW: u16 = 8;

/// How much of its color a lit bar keeps far from its tip, and how many
/// cells before the tip it starts to brighten.
const EMBER: f32 = 0.66;
const TAIL: f32 = 9.0;
/// Steps of that brightening: neighbors share a shade, so a tip that moves
/// on repaints a few cells and not the whole bar.
const SHADES: f32 = 12.0;
/// How much white the very tip takes.
const SPARK: f32 = 0.22;

/// How much of its color a column loses from its top to its foot, and the
/// fewest rows it loses it over.
const FADE: f32 = 0.62;
const FADE_ROWS: f32 = 3.0;

/// Cells a part can be painted on.
pub(crate) trait Surface {
    /// The cell in column `x` of row `y`, if there is one.
    fn at(&mut self, x: u16, y: u16) -> Option<&mut Cell>;
}

impl Surface for Buffer {
    fn at(&mut self, x: u16, y: u16) -> Option<&mut Cell> {
        self.cell_mut((x, y))
    }
}

/// Paints `part`, whose marks stand at `marks` now.
pub(crate) fn paint_part(surface: &mut impl Surface, part: &Part, marks: &[Mark]) {
    match part.paint {
        Paint::Bar { track, lit } => paint_bar(surface, part.area, marks, track, lit),
        Paint::Chart { layers, ground } => {
            for (x, column) in (part.area.left()..part.area.right()).zip(marks.chunks(layers)) {
                paint_column(surface, part.area, x, column, ground);
            }
        }
    }
}

fn paint_bar(surface: &mut impl Surface, area: Rect, marks: &[Mark], track: Rgb, lit: bool) {
    let tip = marks.last().map_or(0.0, |mark| mark.end);
    for (index, x) in (0_u16..).zip(area.left()..area.right()) {
        let left = f32::from(index);
        let mut cell_color = Blend::default();
        let mut start = 0.0_f32;
        for mark in marks {
            let share = mark.end.min(left + 1.0) - start.max(left);
            start = start.max(mark.end);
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
            cell.set_symbol(BAR).set_fg(cell_color.over(track).into());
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

/// One column: `layers`, each ending where the next begins, the last at the
/// column's top. A cell holds two colors: where a layer ends inside a cell
/// that the column fills, the layer taking most of the rest shows behind the
/// glyph. Where the column ends inside a cell it keeps its height in one
/// color: the top layer's, but the widest part's where the whole column is
/// in that cell, so a part never vanishes from a short column.
fn paint_column(
    surface: &mut impl Surface,
    area: Rect,
    x: u16,
    layers: &[Mark],
    ground: Option<Rgb>,
) {
    let top = layers.last().map_or(0, |layer| eighths(layer.end));
    let top_row = top.saturating_sub(1) / ROW;
    for row in 0..area.height.min(top.div_ceil(ROW)) {
        let floor = row * ROW;
        let (reach, color, behind) = cell_of(layers, floor, top.min(floor + ROW));
        let level = usize::from(reach.saturating_sub(floor).clamp(1, ROW) - 1);
        let Some(cell) = surface.at(x, area.bottom() - 1 - row) else {
            continue;
        };
        let color = ground.map_or(color, |ground| {
            let rows = f32::from(area.height.saturating_sub(1)).max(FADE_ROWS);
            color.mix(ground, f32::from(top_row - row) / rows * FADE)
        });
        cell.set_symbol(LEVELS.get(level).copied().unwrap_or("█"))
            .set_fg(color.into());
        if let Some(behind) = behind {
            cell.set_bg(behind.into());
        }
    }
}

/// The nearest whole eighth.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is rounded and never negative; a chart has far fewer than 65,535 eighths"
)]
const fn eighths(end: f32) -> u16 {
    end.round().max(0.0) as u16
}

/// How far up the glyph of the cell from `floor` reaches, its color, and
/// the color behind it, for a column whose top in the cell is `top`.
fn cell_of(layers: &[Mark], floor: u16, top: u16) -> (u16, Rgb, Option<Rgb>) {
    let mut start = 0;
    let mut first: Option<(u16, Rgb)> = None;
    let mut last = Rgb::default();
    let mut widest_part: Option<(u16, Rgb)> = None;
    let mut widest_above: Option<(u16, Rgb)> = None;
    let wider = |best: Option<(u16, Rgb)>, size: u16, color: Rgb| match best {
        Some((known, _)) if known >= size => best,
        _ => Some((size, color)),
    };
    for (index, layer) in layers.iter().enumerate() {
        let end = eighths(layer.end);
        let (low, high) = (start.max(floor), end.min(top));
        start = start.max(end);
        if high <= low {
            continue;
        }
        last = layer.color;
        if index + 1 < layers.len() {
            widest_part = wider(widest_part, high - low, layer.color);
        }
        if first.is_none() {
            first = Some((high, layer.color));
        } else {
            widest_above = wider(widest_above, high - low, layer.color);
        }
    }
    let (Some((reach, color)), above) = (first, widest_above) else {
        return (top, last, None);
    };
    match above {
        None => (top, color, None),
        Some(_) if top < floor + ROW => {
            let whole_column = floor == 0;
            let part = widest_part.filter(|_| whole_column);
            (top, part.map_or(last, |(_, color)| color), None)
        }
        Some((_, behind)) => (reach, color, Some(behind)),
    }
}
