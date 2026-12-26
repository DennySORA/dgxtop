//! What stands above the view: a message that fades in where it stands and
//! out again, and a question that opens over the dimmed view.

use std::time::Duration;

use ratatui::buffer::{Buffer, Cell};
use ratatui::style::Color;

use super::frame::Frame;
use crate::color::Rgb;
use crate::motion::Spring;
use crate::scene::{Above, Layer};

const ARRIVING: Duration = Duration::from_millis(240);
const LEAVING: Duration = Duration::from_millis(180);
/// How much of the view a question hides.
const DIM: f32 = 0.6;

#[derive(Debug)]
struct Shown {
    layer: Layer,
    /// How much of it is there: 0 away, 1 in full.
    open: Spring,
    leaving: bool,
}

/// Everything above the view, the ones on their way out included.
#[derive(Debug, Default)]
pub(super) struct Layers(Vec<Shown>);

impl Layers {
    /// Takes over what stands above the view now.
    pub(super) fn aim(&mut self, layers: &mut Vec<Layer>, now: Duration, moves: bool) {
        for shown in &mut self.0 {
            if !shown.leaving && !layers.iter().any(|layer| layer.of == shown.layer.of) {
                shown.leaving = true;
                shown.open.set_settle(LEAVING);
                shown.open.follow(0.0, now);
            }
        }
        for layer in layers.drain(..) {
            if let Some(shown) = self.0.iter_mut().find(|shown| shown.layer.of == layer.of) {
                shown.layer = layer;
                shown.leaving = false;
                shown.open.set_settle(ARRIVING);
                shown.open.follow(1.0, now);
            } else {
                let mut open = Spring::fine(0.0, ARRIVING, now);
                open.follow(1.0, now);
                self.0.push(Shown {
                    layer,
                    open,
                    leaving: false,
                });
            }
        }
        if !moves {
            self.0.retain(|shown| !shown.leaving);
            for shown in &mut self.0 {
                shown.open.settle_on(1.0);
            }
        }
    }

    /// Paints them where they are at `now`, a question over the messages;
    /// whether any still moves.
    pub(super) fn paint(&mut self, frame: &mut Frame, now: Duration) -> bool {
        for shown in &mut self.0 {
            let open = shown.open.target();
            shown.open.follow(open, now);
        }
        self.0.retain(|shown| !shown.leaving || shown.open.moving());
        for shown in &self.0 {
            if shown.layer.above == Above::Message {
                fade(frame, &shown.layer, shown.open.value());
            }
        }
        for shown in &self.0 {
            if let Above::Question(ground) = shown.layer.above {
                dim(frame, ground, shown.open.value());
                unfold(frame, &shown.layer, shown.open.value());
            }
        }
        self.0.iter().any(|shown| shown.open.moving())
    }
}

/// Paints a message with `open` of its colors, the rest of them those of
/// what it stands on.
fn fade(frame: &mut Frame, layer: &Layer, open: f32) {
    for (position, cell) in layer.area().positions().zip(&layer.cells.content) {
        let Some(under) = frame.cell_mut(position) else {
            continue;
        };
        let ground = Rgb::from(under.bg);
        lay(under, cell);
        if open < 1.0 {
            under.fg = ground.mix(Rgb::from(under.fg), open).into();
            under.bg = ground.mix(Rgb::from(under.bg), open).into();
        }
    }
}

/// Paints a question opened `open` of the way from its middle row.
fn unfold(frame: &mut Frame, layer: &Layer, open: f32) {
    let area = layer.area();
    let hidden = cells((1.0 - open) * f32::from(area.height) / 2.0);
    let shown = usize::from(area.height.saturating_sub(2 * hidden));
    for (index, row) in rows(&layer.cells).enumerate() {
        let index = u16::try_from(index).unwrap_or(u16::MAX);
        if index < hidden || usize::from(index - hidden) >= shown {
            continue;
        }
        for (x, cell) in (area.x..).zip(row) {
            if let Some(under) = frame.cell_mut((x, area.y + index)) {
                lay(under, cell);
            }
        }
    }
}

/// Puts `cell` over the one below it, whose background shows where `cell`
/// has none.
fn lay(under: &mut Cell, cell: &Cell) {
    let ground = under.bg;
    under.clone_from(cell);
    if cell.bg == Color::Reset {
        under.bg = ground;
    }
}

fn dim(frame: &mut Frame, ground: Rgb, open: f32) {
    let share = DIM * open;
    for position in frame.area().positions() {
        if let Some(cell) = frame.cell_mut(position) {
            cell.fg = Rgb::of(cell.fg, ground).mix(ground, share).into();
            cell.bg = Rgb::of(cell.bg, ground).mix(ground, share).into();
        }
    }
}

fn rows(cells: &Buffer) -> std::slice::Chunks<'_, Cell> {
    cells.content.chunks(usize::from(cells.area.width).max(1))
}

/// The nearest whole cell.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place on the screen, rounded and never below 0"
)]
const fn cells(at: f32) -> u16 {
    at.round().max(0.0) as u16
}
