//! How a new view appears: a leaning band of light crosses the screen from
//! the side the view lies on and leaves it uncovered. The old view stays
//! until the band has passed, so the screen is never empty, and every cell
//! is sent about three times instead of once a frame.

use std::time::Duration;

use ratatui::buffer::Buffer;

use super::Place;
use super::frame::Frame;
use crate::color::Rgb;
use crate::motion::{ease_in_out, ease_out, glow, progress};

/// Between two views, and when the program opens.
const CROSSING: Duration = Duration::from_millis(230);
const OPENING: Duration = Duration::from_millis(560);
/// Half the width of the band, in cells.
const BAND: f32 = 4.0;
const OPENING_BAND: f32 = 12.0;
/// Cells the band leans by from one row to the next.
const LEAN: f32 = 0.7;
/// Its light at the left and at the right end of the screen.
const HUES: (Rgb, Rgb) = (Rgb(0x49, 0xcf, 0xff), Rgb(0xab, 0x7b, 0xff));

#[derive(Debug)]
pub(super) struct Sweep {
    /// What was on the screen before.
    old: Buffer,
    place: Place,
    /// Whether it comes from the right.
    forward: bool,
    /// The whole screen is new: only the sky was shown before, or another
    /// theme.
    opening: bool,
    began: Duration,
}

impl Sweep {
    pub(super) fn new(old: Buffer, from: Option<usize>, place: Place, began: Duration) -> Self {
        Self {
            old,
            forward: from.is_some_and(|from| place.tab > from),
            opening: from.is_none(),
            place,
            began,
        }
    }

    /// Paints the crossing at `now` over the new view in `frame`; false
    /// once it is over.
    pub(super) fn paint(&self, frame: &mut Frame, now: Duration) -> bool {
        let span = if self.opening { OPENING } else { CROSSING };
        let at = progress(self.began, span, now);
        if at >= 1.0 {
            return false;
        }
        let band = if self.opening { OPENING_BAND } else { BAND };
        // The opening crosses the whole screen, a change of view its body.
        let area = if self.opening {
            frame.area()
        } else {
            self.place.body.intersection(frame.area())
        };
        let way = f32::from(area.width) + f32::from(area.height) * LEAN + 4.0 * band;
        let eased = if self.opening {
            ease_in_out(at)
        } else {
            ease_out(at)
        };
        let front = eased * way - 2.0 * band;
        for y in area.top()..area.bottom() {
            let lean = f32::from(y - area.top()) * LEAN;
            for x in area.left()..area.right() {
                let from_edge = if self.forward {
                    area.right() - 1 - x
                } else {
                    x - area.left()
                };
                let behind = front - f32::from(from_edge) - lean;
                let Some(cell) = frame.cell_mut((x, y)) else {
                    continue;
                };
                if behind < 0.0 {
                    match self.old.cell((x, y)) {
                        Some(old) => cell.clone_from(old),
                        None => {
                            cell.set_symbol(" ").set_bg(self.place.ground.into());
                        }
                    }
                }
                let light = glow(behind, band);
                if light > 0.06 {
                    let at = f32::from(x - area.left()) / f32::from(area.width);
                    let hue = HUES.0.mix(HUES.1, at);
                    let ground = Rgb::of(cell.bg, self.place.ground);
                    let ink = Rgb::of(cell.fg, Rgb::WHITE);
                    // Letters turn white in the light; a block is a surface.
                    let lit = if is_block(cell.symbol()) {
                        ink.mix(hue, light * 0.5)
                    } else {
                        ink.mix(Rgb::WHITE, light * 0.6)
                    };
                    cell.bg = ground.mix(hue, light * 0.5).into();
                    cell.fg = lit.into();
                }
            }
        }
        true
    }
}

/// Whether a glyph paints an area rather than a letter or a line.
fn is_block(symbol: &str) -> bool {
    matches!(symbol.chars().next(), Some('\u{2580}'..='\u{259f}'))
}
