//! Fans that turn, each as fast as the real one compared with the others,
//! slowed down until the eye can follow it.

use super::frame::Frame;
use crate::scene::{WHEEL_WIDTH, Wheel};

/// Steps a second for each turn a minute.
const STEPS: f32 = 1.0 / 250.0;
/// The most steps from one frame to the next: with more of them the blades
/// would seem to turn back.
const MOST: f32 = 1.0;
/// The dots of two braille cells, a square of four by four: the hub, and
/// three blades that move on by one dot of the rim a step.
const FRAMES: [&str; 4] = ["⢱⠖", "⡸⠦", "⠴⢇", "⠲⡎"];

/// How far each fan of the screen has turned.
#[derive(Debug, Default)]
pub(super) struct Wheels {
    turned: Vec<f32>,
    /// The clock of the slow light at the last frame.
    seen: f32,
}

impl Wheels {
    /// Paints `wheels` once the slow light has drifted for `seconds`.
    pub(super) fn paint(&mut self, frame: &mut Frame, wheels: &[Wheel], seconds: f32) {
        let since = (seconds - self.seen).max(0.0);
        self.seen = seconds;
        self.turned.resize(wheels.len(), 0.0);
        for (wheel, turned) in wheels.iter().zip(&mut self.turned) {
            let period = f32::from(crate::num::saturate_u16(FRAMES.len()));
            *turned = (*turned + (since * wheel.rpm * STEPS).min(MOST)) % period;
            let blades = FRAMES.iter().zip(0_u16..);
            let shown = blades
                .take_while(|(_, step)| f32::from(*step) <= *turned)
                .last();
            let blades = shown.map_or("", |(blades, _)| blades);
            for (x, dots) in (wheel.x..wheel.x + WHEEL_WIDTH).zip(blades.chars()) {
                if let Some(cell) = frame.cell_mut((x, wheel.y)) {
                    cell.set_char(dots).set_fg(wheel.color.into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use super::*;
    use crate::color::Rgb;

    fn wheel(x: u16, rpm: f32) -> Wheel {
        Wheel {
            x,
            y: 0,
            rpm,
            color: Rgb(1, 2, 3),
        }
    }

    /// A faster fan turns faster, one that stands still does not turn, and
    /// a long pause moves none of them by more than one step.
    #[test]
    fn each_fan_turns_at_its_own_pace() {
        let mut frame = Frame::of(&Buffer::empty(Rect::new(0, 0, 9, 1)));
        let mut wheels = Wheels::default();
        let fans = [wheel(0, 0.0), wheel(3, 500.0), wheel(6, 2_000.0)];
        let mut shown = |seconds: f32| {
            wheels.paint(&mut frame, &fans, seconds);
            [0, 3, 6].map(|x| {
                let dots = [x, x + 1].map(|x| frame.cells()[(x, 0)].symbol());
                dots.concat()
            })
        };
        assert_eq!(shown(0.0), [FRAMES[0]; 3]);
        assert_eq!(shown(0.1), [FRAMES[0]; 3]);
        assert_eq!(shown(0.2), [FRAMES[0], FRAMES[0], FRAMES[1]]);
        assert_eq!(shown(0.3), [FRAMES[0], FRAMES[0], FRAMES[2]]);
        assert_eq!(shown(0.5), [FRAMES[0], FRAMES[1], FRAMES[3]]);
        assert_eq!(shown(60.0), [FRAMES[0], FRAMES[2], FRAMES[0]]);
    }
}
