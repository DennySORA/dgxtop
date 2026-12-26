//! Charts of columns that move on with time.
//!
//! A cell shows two values side by side, so a chart is twice as fine as its
//! columns, and each of them is the mean of a time of its own: nothing
//! between two readings is made up. Where nothing is known the chart stays
//! blank, and a real zero shows the lowest block, so the two never look
//! alike. The body of a column is calm, in the color of the mean around it,
//! under an edge that is exact to half a cell; the parts stacked at its foot
//! keep their own colors (D-64).

mod stack;

use dgxtop_core::view::Trend;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::Surface;
use crate::color::{Ramp, Rgb};
use crate::num::{mark, saturate_u16, scaled_floor};
use stack::{Stack, paint_cell};

/// Eighths of one row, and how many of them stay empty above a column of
/// full scale.
const ROW: u16 = 8;
const HEADROOM: u16 = 2;
/// The glyphs of a column by how many eighths of the cell they fill.
const LEVELS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
/// What fills a corner or a side of a cell, by the halves of its left and
/// its right half that are filled.
const CORNERS: [[&str; 3]; 3] = [["", "▗", "▐"], ["▖", "▄", "▟"], ["▌", "▙", "█"]];

/// How much of its color a column loses from its top to its foot, the
/// fewest rows it loses it over, and the steps it loses it in.
const FADE: f32 = 0.62;
const FADE_ROWS: f32 = 3.0;
const FADE_STEPS: f32 = 24.0;
/// The body of a column takes its color and its depth from so many columns
/// on each side, and one of so many colors.
const AROUND: f64 = 2.5;
const BODY_COLORS: f64 = 40.0;
/// Two halves whose tops are at most so many eighths apart share one top.
const LEVEL: f32 = 3.0;
const LEVEL_WITHIN: f32 = 4.0;
/// Neighbors share a shade when they differ by less.
const SHADE: u8 = 4;

/// What a series held in even steps, added up from the first on: the mean
/// over any time is two looks away.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Curve {
    /// At each edge between two steps: what was held before it, and how many
    /// of the steps before it are known.
    sums: Vec<(f64, f64)>,
}

impl Curve {
    pub(crate) fn of(steps: impl IntoIterator<Item = Option<f64>>) -> Self {
        let mut sums = vec![(0.0, 0.0)];
        let (mut held, mut known) = (0.0, 0.0);
        for step in steps {
            if let Some(level) = step.filter(|level| level.is_finite()) {
                held += level;
                known += 1.0;
            }
            sums.push((held, known));
        }
        Self { sums }
    }

    /// The mean of what is known from `from` to `to` steps before the end;
    /// nothing unless more than half of it is.
    fn mean(&self, from: f64, to: f64) -> Option<f64> {
        let (held, known) = self.between(from, to);
        (known * 2.0 > from - to).then(|| held / known)
    }

    /// The largest value that the latest `columns` of its chart show, with
    /// the one that a flowing chart is still leaving behind.
    pub(crate) fn peak(&self, pace: Pace, columns: u16) -> Option<f64> {
        let (column, window) = pace.steps();
        let leaving = match pace {
            Pace::Bars { .. } => 0.0,
            Pace::Flowing { .. } => 1.0,
        };
        let steps = scaled_floor((f64::from(columns) + leaving) * column, u16::MAX);
        let ends = (0..steps).map(f64::from);
        let shown = ends.filter_map(|to| self.mean(to + window, to));
        shown.reduce(f64::max)
    }

    /// What was held from `from` to `to` steps before the end, and how much
    /// of that is known.
    fn between(&self, from: f64, to: f64) -> (f64, f64) {
        let (start, end) = (self.until(from), self.until(to));
        (end.0 - start.0, end.1 - start.1)
    }

    fn until(&self, before: f64) -> (f64, f64) {
        let steps = saturate_u16(self.sums.len().saturating_sub(1));
        let at = (f64::from(steps) - before).clamp(0.0, f64::from(steps));
        let whole = scaled_floor(at, steps);
        let sum = |step: u16| self.sums.get(usize::from(step)).copied();
        let from = sum(whole).unwrap_or_default();
        let to = sum(whole + 1).unwrap_or(from);
        let share = at - f64::from(whole);
        let toward = |from: f64, to: f64| (to - from).mul_add(share, from);
        (toward(from.0, to.0), toward(from.1, to.1))
    }
}

impl From<&Trend> for Curve {
    fn from(trend: &Trend) -> Self {
        Self::of(trend.steps.iter().map(|step| step.map(f64::from)))
    }
}

/// How the steps of a series lie in the columns of its chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Each half of a column is a step of its own. The last one came at
    /// `came_ns`: the others make room for it within a second.
    Bars { came_ns: Option<u64> },
    /// A column is the time from one beat to the next, and the chart moves
    /// on with the time after its last step, which ended at `end_ns`. Each
    /// half shows the mean over as much time as a whole column.
    Flowing { end_ns: u64, step_ns: u64 },
}

impl Pace {
    /// Steps of a column, and those a half of it shows the mean of.
    fn steps(self) -> (f64, f64) {
        match self {
            Self::Bars { .. } => (2.0, 1.0),
            Self::Flowing { .. } => {
                let beat = f64::from(saturate_u16(Trend::STEPS));
                (beat, beat)
            }
        }
    }
}

/// Where a chart stands at some moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Moment {
    /// How many steps of its series lie beyond its right edge.
    pub before: f64,
    /// The value of a full column.
    pub scale: f64,
    /// The share of its height a column has; less than 1 while it rises.
    pub risen: f32,
}

/// A chart of columns.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plot {
    pub area: Rect,
    pub pace: Pace,
    pub whole: Curve,
    /// The color of a column by its value.
    pub color: Ramp,
    /// What stands at the foot of the columns, from there up; the rest of a
    /// column shows above it.
    pub parts: Vec<(Curve, Rgb)>,
    /// Whether a low column holding parts is drawn a row high (D-134).
    pub is_raised: bool,
    /// The value of a full column.
    pub scale: f64,
    /// What a column of a single series fades toward below its top.
    pub ground: Option<Rgb>,
    /// What marks a column nothing is known of.
    pub gap: Option<(&'static str, Color)>,
    /// The text and the ground of a cell it leaves blank.
    pub blank: (Color, Color),
}

/// One half of a column: its value, and its height in eighths.
#[derive(Debug, Clone, Copy, Default)]
struct Half {
    value: f64,
    height: f32,
}

/// What a cell shows: a glyph in one color, and the color behind it where
/// that is not the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    glyph: &'static str,
    front: Rgb,
    behind: Option<Rgb>,
}

impl Plot {
    /// Whether `other` is this chart a moment later.
    pub(crate) fn succeeds(&self, other: &Self) -> bool {
        self.area == other.area && self.parts.is_empty() == other.parts.is_empty()
    }

    /// Paints it as it stands at `moment`.
    pub(crate) fn paint(&self, surface: &mut impl Surface, moment: &Moment) {
        let (column, window) = self.pace.steps();
        let mut stacks = [Stack::default(), Stack::default()];
        let mut before = f64::from(self.area.width).mul_add(column, moment.before);
        for x in self.area.left()..self.area.right() {
            before -= column;
            let ends = [before + column / 2.0, before];
            let means = ends.map(|end| self.whole.mean(end + window, end));
            if self.parts.is_empty() {
                let (held, known) = self.whole.between(
                    (1.0 + AROUND).mul_add(column, before),
                    AROUND.mul_add(-column, before).max(moment.before),
                );
                let around = (known > 0.0).then(|| held / known);
                self.paint_single(surface, x, means, around, moment);
            } else {
                for ((stack, end), mean) in stacks.iter_mut().zip(ends).zip(means) {
                    self.stack(stack, mean, (end + window, end), moment);
                }
                for row in 0..self.area.height {
                    let is_top = row + 1 == self.area.height;
                    let look = paint_cell(&stacks, row * ROW, is_top);
                    self.put(surface, x, row, look);
                }
            }
            if let (Some((glyph, color)), [None, None]) = (self.gap, means)
                && let Some(cell) = surface.at(x, self.area.bottom() - 1)
            {
                cell.set_symbol(glyph).set_fg(color);
            }
        }
    }

    /// Eighths of a column of `value` once it has risen, at least one.
    fn height(&self, value: f64, scale: f64) -> f32 {
        let full = (self.area.height * ROW).saturating_sub(HEADROOM).max(1);
        mark((value / scale).clamp(0.0, 1.0) * f64::from(full)).max(1.0)
    }

    /// Puts what `look` says, or a blank, into the cell of column `x` that
    /// is `row` rows above the foot.
    fn put(&self, surface: &mut impl Surface, x: u16, row: u16, look: Option<Look>) {
        let Some(cell) = surface.at(x, self.area.bottom() - 1 - row) else {
            return;
        };
        let (text, ground) = self.blank;
        match look {
            Some(look) => cell
                .set_symbol(look.glyph)
                .set_fg(look.front.into())
                .set_bg(look.behind.map_or(ground, Color::from)),
            None => cell.set_symbol(" ").set_fg(text).set_bg(ground),
        };
    }

    fn paint_single(
        &self,
        surface: &mut impl Surface,
        x: u16,
        means: [Option<f64>; 2],
        around: Option<f64>,
        moment: &Moment,
    ) {
        let halves = means.map(|mean| {
            mean.map_or_else(Half::default, |value| Half {
                value,
                height: self.height(value, moment.scale) * moment.risen,
            })
        });
        let both = f64::midpoint(halves[0].value, halves[1].value);
        let around = around.unwrap_or(both);
        let body = (around / moment.scale * BODY_COLORS).round() / BODY_COLORS * moment.scale;
        let column = Column {
            halves,
            body: self.color.at(body),
            level: self.color.at(both),
            tips: halves.map(|half| self.color.at(half.value)),
            top: self.height(around, moment.scale) * moment.risen / f32::from(ROW),
            rows: f32::from(self.area.height.saturating_sub(1)).max(FADE_ROWS),
            ground: self.ground,
        };
        for row in 0..self.area.height {
            self.put(surface, x, row, column.look(row));
        }
    }

    /// Fills `stack` with one half of a column: a part above zero is at
    /// least an eighth high while there is room, and together they are never
    /// more than the whole (D-64).
    fn stack(&self, stack: &mut Stack, mean: Option<f64>, (from, to): (f64, f64), at: &Moment) {
        stack.clear();
        let Some(value) = mean else { return };
        let (_, known) = self.whole.between(from, to);
        let height = |value: f64| self.height(value, at.scale).round();
        let whole = height(value);
        let (mut together, mut end) = (0.0, 0.0_f32);
        for (part, color) in &self.parts {
            // What nothing is known of holds nothing.
            let share = (part.between(from, to).0 / known).max(0.0);
            if share > 0.0 {
                together = f64::min(together + share, value);
                let least = (end + 1.0).min(whole);
                end = height(together).clamp(least, whole);
            }
            stack.push(end, *color, share);
        }
        stack.push(whole, self.color.at(value), (value - together).max(0.0));
        if self.is_raised && self.area.height > 1 && whole < f32::from(ROW) && value > 0.0 {
            stack.raise();
        }
        stack.rise(at.risen);
    }
}

/// One column of a single series, ready to be looked at row by row.
#[derive(Debug, Clone, Copy)]
struct Column {
    halves: [Half; 2],
    /// The color of what stands below its top cell, that of both halves
    /// together there and that of each.
    body: Rgb,
    level: Rgb,
    tips: [Rgb; 2],
    /// Where the fade begins and how far it goes, in rows.
    top: f32,
    rows: f32,
    ground: Option<Rgb>,
}

impl Column {
    /// The cell `row` rows above the foot; nothing above the top.
    fn look(&self, row: u16) -> Option<Look> {
        let row = f32::from(row);
        let room = f32::from(ROW);
        let [left, right] = self.halves.map(|half| row.mul_add(-room, half.height));
        if left <= 0.0 && right <= 0.0 {
            return None;
        }
        // Where the column goes on above this cell, it is its body.
        let is_top = left.max(right) <= room + 0.5;
        if left >= room - 0.5 && right >= room - 0.5 {
            let color = if is_top { self.level } else { self.body };
            let (low, high) = (self.shade(color, row + 0.25), self.shade(color, row + 0.75));
            return Some(Look {
                glyph: if low == high { "█" } else { "▄" },
                front: low,
                behind: (low != high).then_some(high),
            });
        }
        let apart = (left - right).abs();
        let is_within = left.min(right) > 0.0 && left.max(right) < room;
        if apart <= LEVEL || is_within && apart <= LEVEL_WITHIN {
            let least = if row > 0.0 { 0.0 } else { 1.0 };
            let level = f32::midpoint(left, right).clamp(least, room).round();
            let glyph = LEVELS.get(eighths(level).checked_sub(1)?)?;
            let front = self.shade(self.level, level.mul_add(0.5 / room, row));
            return Some(Look {
                glyph,
                front,
                behind: None,
            });
        }
        // A tie goes down, so nothing fills the rows a chart leaves empty.
        let filled = |height: f32| eighths((height.clamp(0.0, room) / 4.0 - 0.5).ceil());
        let glyph = CORNERS.get(filled(left))?.get(filled(right))?;
        let tip = self.tips[usize::from(right > left)];
        let color = if is_top { tip } else { self.body };
        (!glyph.is_empty()).then(|| Look {
            glyph,
            front: self.shade(color, row + 0.5),
            behind: None,
        })
    }

    /// `color` as deep below the top as `height` rows above the foot is;
    /// the cell at the top keeps it.
    fn shade(&self, color: Rgb, height: f32) -> Rgb {
        let depth = ((self.top - height - 0.5) / self.rows).clamp(0.0, 1.0);
        let depth = (depth * FADE_STEPS).round() / FADE_STEPS;
        match self.ground {
            Some(ground) if depth > 0.0 => color.mix(ground, depth * FADE).stepped(SHADE),
            _ => color,
        }
    }
}

/// The whole number `value` is, as a place in a table.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the callers round and clamp it to a few eighths of a cell"
)]
const fn eighths(value: f32) -> usize {
    value.max(0.0) as usize
}

#[cfg(test)]
mod tests;
