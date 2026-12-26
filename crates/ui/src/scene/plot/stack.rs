//! One half of a column that is divided among parts, and the cells two such
//! halves make together. A cell holds two colors, so where more of them or
//! an odd edge meet in one, it shows what is least wrong.

use super::{LEVELS, Look, ROW};
use crate::color::Rgb;

/// Everything a cell can show: a glyph, and which of the sixteen parts of
/// the cell it fills: eight in its left half from the foot up, then eight
/// in its right one.
const SHAPES: [(&str, u16); 21] = [
    ("▁", 0x0101),
    ("▂", 0x0303),
    ("▃", 0x0707),
    ("▄", 0x0f0f),
    ("▅", 0x1f1f),
    ("▆", 0x3f3f),
    ("▇", 0x7f7f),
    ("█", 0xffff),
    ("▖", 0x000f),
    ("▗", 0x0f00),
    ("▘", 0x00f0),
    ("▝", 0xf000),
    ("▌", 0x00ff),
    ("▐", 0xff00),
    ("▀", 0xf0f0),
    ("▙", 0x0fff),
    ("▟", 0xff0f),
    ("▛", 0xf0ff),
    ("▜", 0xfff0),
    ("▚", 0x0ff0),
    ("▞", 0xf00f),
];

/// The parts of a cell that stay empty in the top row of a chart.
const HEADROOM: u16 = 0xc0c0;

/// A part of a half: it ends so many eighths above the foot, and holds so
/// much.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layer {
    end: f32,
    color: Rgb,
    share: f64,
}

/// The parts of one half of a column from the foot up, the last one what
/// they leave of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Stack {
    layers: Vec<Layer>,
}

impl Stack {
    pub(super) fn clear(&mut self) {
        self.layers.clear();
    }

    pub(super) fn push(&mut self, end: f32, color: Rgb, share: f64) {
        self.layers.push(Layer { end, color, share });
    }

    /// Lets a low column fill the row it stands in (D-134): the parts
    /// together below, in the color of the one holding most, and the rest
    /// behind them; where the parts fill it, the first below and the others
    /// behind it. Both in proportion, each at least an eighth. A column of
    /// one color stays as it is.
    pub(super) fn raise(&mut self) {
        let Some((rest, parts)) = self.layers.split_last() else {
            return;
        };
        let widest = |from: usize| {
            let held = parts.iter().enumerate().skip(from);
            let held = held.filter(|(_, part)| part.share > 0.0).rev();
            let widest = held.max_by(|(_, left), (_, right)| left.share.total_cmp(&right.share));
            widest.map(|(index, _)| index)
        };
        let Some(first) = parts.iter().position(|part| part.share > 0.0) else {
            return;
        };
        let together: f64 = parts.iter().map(|part| part.share).sum();
        let (below, behind) = if rest.share > 0.0 {
            (widest(0), Some((together, parts.len())))
        } else {
            let others = widest(first + 1);
            (Some(first), others.map(|index| (parts[first].share, index)))
        };
        let (Some(below), Some((share, behind))) = (below, behind) else {
            return;
        };
        let row = f32::from(ROW);
        let split = share / (together + rest.share) * f64::from(ROW);
        let split = crate::num::mark(split.round()).clamp(1.0, row - 1.0);
        for (index, layer) in self.layers.iter_mut().enumerate() {
            layer.end = if index < below {
                0.0
            } else if index < behind {
                split
            } else {
                row
            };
        }
    }

    /// Leaves it `risen` of its height.
    pub(super) fn rise(&mut self, risen: f32) {
        if risen < 1.0 {
            for layer in &mut self.layers {
                layer.end = (layer.end * risen).round();
            }
        }
    }

    /// What it shows from `floor` on, for a row: where each color begins and
    /// ends in it, from the foot up.
    fn within(&self, floor: u16) -> impl Iterator<Item = (u16, u16, Rgb, bool)> + '_ {
        let last = self.layers.len();
        let mut start = 0;
        let layers = self.layers.iter().enumerate();
        layers.filter_map(move |(index, layer)| {
            let end = whole(layer.end);
            let (low, high) = (start.max(floor), end.min(floor + ROW));
            start = start.max(end);
            let is_part = index + 1 < last;
            (low < high).then(|| (low - floor, high - floor, layer.color, is_part))
        })
    }
}

/// The cell from `floor` eighths on, shared by both halves of a column;
/// nothing above their tops. The one in the top row of the chart leaves the
/// same eighths empty as every column does.
pub(super) fn paint_cell([left, right]: &[Stack; 2], floor: u16, is_top: bool) -> Option<Look> {
    if left.within(floor).eq(right.within(floor)) {
        level_cell(left, floor)
    } else {
        split_cell([left, right], floor, is_top)
    }
}

/// A cell whose halves are alike: where a part ends inside a cell that the
/// column fills, the one taking most of the rest shows behind the glyph.
/// Where the column ends inside a cell it keeps its height in one color: the
/// top layer's, but the widest part's where the whole column is in that
/// cell, so a part never vanishes from a short column (D-69).
fn level_cell(stack: &Stack, floor: u16) -> Option<Look> {
    let (_, first_end, first, _) = stack.within(floor).next()?;
    let (_, top, last, _) = stack.within(floor).last()?;
    let widest = |of: &mut dyn Iterator<Item = (u16, u16, Rgb, bool)>| {
        let mut widest: Option<(u16, Rgb)> = None;
        for (low, high, color, _) in of {
            if widest.is_none_or(|(size, _)| high - low > size) {
                widest = Some((high - low, color));
            }
        }
        widest.map(|(_, color)| color)
    };
    let look = |end: u16, front: Rgb, behind: Option<Rgb>| {
        let glyph = LEVELS.get(usize::from(end.clamp(1, ROW) - 1))?;
        Some(Look {
            glyph,
            front,
            behind,
        })
    };
    if top < ROW {
        let part = widest(&mut stack.within(floor).filter(|(.., is_part)| *is_part));
        let color = part.filter(|_| floor == 0).unwrap_or(last);
        look(top, color, None)
    } else {
        let behind = widest(&mut stack.within(floor).skip(1));
        look(first_end, first, behind)
    }
}

/// A cell whose halves differ: the glyph and the two colors that leave the
/// fewest of its sixteen parts wrong.
fn split_cell(halves: [&Stack; 2], floor: u16, is_top: bool) -> Option<Look> {
    let mut colors: Vec<(Option<Rgb>, u16)> = vec![(None, u16::MAX)];
    for (half, shift) in halves.into_iter().zip([0, 8]) {
        for (low, high, color, _) in half.within(floor) {
            let filled = ((1_u16 << (high - low)) - 1) << low << shift;
            colors[0].1 &= !filled;
            match colors.iter_mut().find(|(known, _)| *known == Some(color)) {
                Some((_, parts)) => *parts |= filled,
                None => colors.push((Some(color), filled)),
            }
        }
    }
    let most = |within: u16| {
        let counted = colors.iter().map(|(color, parts)| {
            let count = (parts & within).count_ones();
            (count, *color)
        });
        counted.fold(
            (0, None),
            |best, next| if next.0 > best.0 { next } else { best },
        )
    };
    let mut best: Option<(u32, Look)> = None;
    for (glyph, filled) in SHAPES {
        let ((inside, front), (outside, behind)) = (most(filled), most(!filled));
        let Some(front) = front else { continue };
        if is_top && (filled & HEADROOM != 0 || behind.is_some()) {
            continue;
        }
        let right = inside + outside;
        if best.is_none_or(|(known, _)| right > known) {
            let look = Look {
                glyph,
                front,
                behind,
            };
            best = Some((right, look));
        }
    }
    best.map(|(_, look)| look)
}

/// The nearest whole eighth.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is rounded and never negative; a chart has far fewer than 65,535 eighths"
)]
const fn whole(end: f32) -> u16 {
    end.round().max(0.0) as u16
}
