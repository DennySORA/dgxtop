//! Meteors that fall over a sky: one now and then on the clock of the slow
//! light, and a shower for what is worth one.

use std::time::Duration;

use ratatui::layout::Position;

use super::frame::Frame;
use super::sky::grain;
use crate::color::Rgb;
use crate::scene::{HALF, STAR, Sky};

/// How often one falls, and how long it is seen, in seconds.
const EVERY: f32 = 19.0;
const LASTS: f32 = 0.9;
/// The half cells it covers, and those of its trail.
const PATH: f32 = 62.0;
const TRAIL: u16 = 26;
/// How bright its head is.
const LIGHT: f32 = 0.85;
/// The meteors of a shower, and the seconds from one to the next.
const SHOWER: u16 = 28;
const GAP: f32 = 0.12;

/// Lets one fall now and then through the upper sky, which has drifted for
/// `seconds`; whether one is seen.
pub(super) fn paint_rare(frame: &mut Frame, sky: &Sky, seconds: f32) -> bool {
    let turn = (seconds / EVERY).floor();
    let at = (seconds - turn * EVERY) / LASTS;
    let Some(turn) = whole(turn % 1000.0).filter(|turn| *turn > 0 && at <= 1.0) else {
        return false;
    };
    let way = if grain(turn, 1) < 0.5 { -1.0 } else { 1.0 };
    let across = 0.5 - way * (0.15 + 0.3 * grain(turn, 2));
    let meteor = Meteor::over(sky, (across, 10.0 * grain(turn, 3)), way, Rgb::WHITE);
    meteor.paint(frame, sky, at);
    true
}

/// The shower seen last: its number and when it began.
#[derive(Debug, Default)]
pub(super) struct Shower(Option<(u64, Duration)>);

impl Shower {
    /// Paints the shower `number`, whose trails glow in `hue`, from when it
    /// is first asked for; whether it goes on.
    pub(super) fn paint(
        &mut self,
        frame: &mut Frame,
        sky: &Sky,
        (number, hue): (u64, Rgb),
        now: Duration,
    ) -> bool {
        let known = self.0.filter(|(seen, _)| *seen == number);
        let (_, began) = *self.0.insert(known.unwrap_or((number, now)));
        let since = now.saturating_sub(began).as_secs_f32();
        // All of them come from one side.
        let way = if number.is_multiple_of(2) { 1.0 } else { -1.0 };
        for index in 0..SHOWER {
            let at = (since - f32::from(index) * GAP) / LASTS;
            if (0.0..=1.0).contains(&at) {
                let across = 0.5 + way * (grain(index, 1) - 0.65);
                let high = f32::from(sky.area.height) * grain(index, 2);
                Meteor::over(sky, (across, high), way, hue).paint(frame, sky, at);
            }
        }
        since < f32::from(SHOWER - 1) * GAP + LASTS
    }
}

struct Meteor {
    /// Where it lights up, in columns and half rows.
    from: (f32, f32),
    /// To the right or to the left.
    way: f32,
    hue: Rgb,
}

impl Meteor {
    /// One that lights up `across` (0 to 1) the sky, `down` half rows under
    /// its top.
    fn over(sky: &Sky, (across, down): (f32, f32), way: f32, hue: Rgb) -> Self {
        Self {
            from: (
                f32::from(sky.area.x) + f32::from(sky.area.width) * across,
                f32::from(sky.area.y) * 2.0 + 2.0 + down,
            ),
            way,
            hue,
        }
    }

    /// Paints it `at` (0 to 1) of its time.
    fn paint(&self, frame: &mut Frame, sky: &Sky, at: f32) {
        let gone = PATH * at;
        let fades = 1.0 - (2.0 * at - 1.0).abs().powi(3);
        for step in 0..TRAIL {
            let along = gone - f32::from(step);
            if along < 0.0 {
                break;
            }
            let share = 1.0 - f32::from(step) / f32::from(TRAIL);
            let near = share * share;
            let place = (
                self.from.0 + self.way * along * 0.92,
                self.from.1 + along * 0.39,
            );
            let hue = self.hue.mix(Rgb::WHITE, near);
            brighten(frame, sky, place, (hue, LIGHT * near * fades));
        }
    }
}

/// Lights the half cell at `place`, unless something stands there.
fn brighten(frame: &mut Frame, sky: &Sky, place: (f32, f32), (hue, light): (Rgb, f32)) {
    let (Some(x), Some(half)) = (whole(place.0), whole(place.1)) else {
        return;
    };
    let position = Position::new(x, half / 2);
    if !sky.area.contains(position) {
        return;
    }
    let Some(cell) = frame.cell_mut(position) else {
        return;
    };
    let behind = Rgb::of(cell.bg, sky.ground);
    let above = match cell.symbol() {
        HALF => Rgb::of(cell.fg, behind),
        " " | STAR => behind,
        _ => return,
    };
    let lit = |under: Rgb| under.mix(hue, light);
    let (above, behind) = if half % 2 == 0 {
        (lit(above), behind)
    } else {
        (above, lit(behind))
    };
    cell.set_symbol(HALF)
        .set_fg(above.into())
        .set_bg(behind.into());
}

/// What stands before the point: the cell or half cell a place lies in.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "checked to be neither negative nor too large"
)]
fn whole(value: f32) -> Option<u16> {
    (0.0..f32::from(u16::MAX))
        .contains(&value)
        .then_some(value as u16)
}
