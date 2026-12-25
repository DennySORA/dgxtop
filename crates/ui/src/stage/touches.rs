//! Small answers: a key named on the screen lights up when it is pressed,
//! and the pulse flashes when new readings arrive.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::color::Rgb;
use crate::motion::{ease_out, progress};
use crate::scene::KeyCap;

const KEY_LIGHT: Duration = Duration::from_millis(340);
const PULSE: Duration = Duration::from_millis(620);

/// The key pressed last, until its light has gone out.
#[derive(Debug, Default)]
pub(super) struct Touches {
    pressed: Option<(String, Duration)>,
    beat: Option<Duration>,
}

impl Touches {
    pub(super) fn press(&mut self, key: String, now: Duration) {
        self.pressed = Some((key, now));
    }

    pub(super) const fn beat(&mut self, now: Duration) {
        self.beat = Some(now);
    }

    /// Lights the caps of the key pressed; whether one still glows.
    pub(super) fn paint_keys(
        &mut self,
        frame: &mut Buffer,
        caps: &[KeyCap],
        now: Duration,
    ) -> bool {
        let Some((key, at)) = &self.pressed else {
            return false;
        };
        let gone = ease_out(progress(*at, KEY_LIGHT, now));
        if gone >= 1.0 {
            self.pressed = None;
            return false;
        }
        for cap in caps.iter().filter(|cap| cap.name == *key) {
            for position in cap.area.intersection(frame.area).positions() {
                if let Some(cell) = frame.cell_mut(position) {
                    let ground = Rgb::of(cell.bg, Rgb::default());
                    let ink = Rgb::of(cell.fg, Rgb::WHITE);
                    cell.fg = ground.mix(ink, gone).into();
                    cell.bg = cap.light.mix(ground, gone).into();
                }
            }
        }
        true
    }

    /// Flashes `area` while the last beat is fresh; whether it still does.
    pub(super) fn paint_pulse(&mut self, frame: &mut Buffer, area: Rect, now: Duration) -> bool {
        let Some(at) = self.beat else { return false };
        let gone = ease_out(progress(at, PULSE, now));
        if gone >= 1.0 {
            self.beat = None;
            return false;
        }
        for position in area.intersection(frame.area).positions() {
            if let Some(cell) = frame.cell_mut(position) {
                let calm = Rgb::of(cell.fg, Rgb::WHITE);
                cell.fg = calm.mix(Rgb::WHITE, 0.85 * (1.0 - gone)).into();
            }
        }
        true
    }
}
