//! Light that moves on its own, slowly, while somebody watches: the brand's
//! letters, and northern lights over the blank rows of a view that brighten
//! and quicken with the load of the GPUs.

use std::f32::consts::TAU;
use std::time::Duration;

use ratatui::layout::Position;
use ratatui::style::Color;

use super::frame::Frame;
use crate::color::Rgb;
use crate::motion::Spring;
use crate::scene::{Brand, HALF, STAR, Sky};

/// How long the lights take to answer a new load.
const TURN: Duration = Duration::from_millis(2400);
/// The fewest rows worth lighting.
const LOWEST: u16 = 3;
/// The share of the bright color at the foot of the lights, idle and under
/// full load.
const CALM: f32 = 0.20;
const BUSY: f32 = 0.52;
/// Steps of brightness: fewer steps change fewer cells from frame to frame.
const STEPS: f32 = 28.0;
/// Neighboring columns that share a shade.
const COLUMNS: u16 = 2;
/// One blank cell in this many holds a star.
const STAR_FIELD: u32 = 61;
/// Steps of a color's channels: a hue that wanders on repaints a cell only
/// when the step is seen.
const HUE_STEP: u8 = 4;
/// How often a meteor falls, and how long one is seen, in seconds.
const METEOR_EVERY: f32 = 19.0;
const METEOR_LASTS: f32 = 0.9;
/// Half cells of its trail, and how bright its head is.
const TRAIL: u16 = 26;
const METEOR_LIGHT: f32 = 0.85;

/// The clock of the slow light: it stands still while nobody watches.
#[derive(Debug)]
pub(super) struct Drift {
    seconds: f32,
    seen: Option<Duration>,
    load: Spring,
}

impl Default for Drift {
    fn default() -> Self {
        Self {
            seconds: 0.0,
            seen: None,
            load: Spring::fine(0.0, TURN, Duration::ZERO),
        }
    }
}

impl Drift {
    /// Lets the light move on to `now`, or stand still.
    pub(super) fn advance(&mut self, now: Duration, watched: bool) {
        let since = self
            .seen
            .map_or(Duration::ZERO, |seen| now.saturating_sub(seen));
        self.seen = watched.then_some(now);
        if watched {
            // A long sleep between two frames is no leap of the light.
            self.seconds += since.as_secs_f32().min(0.5);
        }
    }

    /// Lights the brand's letters: a bright spot wanders over its gradient.
    pub(super) fn paint_brand(&self, frame: &mut Frame, brand: &Brand) {
        let last = f32::from(brand.area.width.saturating_sub(1)).max(1.0);
        let spot = (self.seconds * 0.16).fract() * 3.4 - 0.7;
        for position in brand.area.intersection(frame.area()).positions() {
            let at = f32::from(position.x - brand.area.x) / last;
            let shine = 1.0 - ((at - spot).abs() / 0.34).min(1.0);
            let hue = blend(&brand.hues, at).mix(Rgb::WHITE, shine * shine * 0.75);
            if let Some(cell) = frame.cell_mut(position) {
                cell.fg = hue.into();
            }
        }
    }

    /// Paints the northern lights over the blank cells of `sky` and behind
    /// what stands before them; whether a meteor falls.
    pub(super) fn paint_sky(&mut self, frame: &mut Frame, sky: &Sky, now: Duration) -> bool {
        let load = self.load.follow(sky.load.clamp(0.0, 1.0), now);
        if sky.area.height < LOWEST {
            return false;
        }
        let strength = CALM + (BUSY - CALM) * load;
        let height = (f32::from(sky.area.height) * 0.92).min(f32::from(sky.reach));
        let time = self.seconds * (0.7 + 0.9 * load);
        for x in (sky.area.left()..sky.area.right()).step_by(usize::from(COLUMNS)) {
            let at = f32::from(x - sky.area.left()) / f32::from(sky.area.width);
            let wander = (at * 0.8 + time * 0.021).fract();
            let hue = blend(
                &sky.hues,
                0.55 * (1.0 - (2.0 * wander - 1.0).abs()) + 0.45 * load,
            );
            let curtain = Curtain::new(at, time, height, strength);
            for y in sky.area.top()..sky.area.bottom() {
                let below = f32::from(sky.area.bottom() - 1 - y);
                for x in x..(x + COLUMNS).min(sky.area.right()) {
                    let (first, second) = grain(x, y);
                    let upper = curtain.shade(below + 0.5, first);
                    let lower = curtain.shade(below, second);
                    self.paint_cell(frame, sky, (x, y), hue, (upper, lower));
                }
            }
        }
        sky.meteors && self.paint_meteor(frame, sky)
    }

    fn paint_cell(
        &self,
        frame: &mut Frame,
        sky: &Sky,
        (x, y): (u16, u16),
        hue: Rgb,
        (upper, lower): (f32, f32),
    ) {
        if upper <= 0.0 && lower <= 0.0 {
            self.paint_star(frame, sky, (x, y));
            return;
        }
        let Some(cell) = frame.cell_mut((x, y)) else {
            return;
        };
        let light = |shade: f32| sky.ground.mix(hue, shade).stepped(HUE_STEP);
        if cell.symbol() == " " {
            cell.set_symbol(HALF)
                .set_fg(light(upper).into())
                .set_bg(light(lower).into());
        } else if cell.bg == Color::from(sky.ground) {
            // Text and columns stand before the lights.
            cell.set_bg(light(f32::midpoint(upper, lower)).into());
        }
    }

    fn paint_star(&self, frame: &mut Frame, sky: &Sky, (x, y): (u16, u16)) {
        let Some(phase) = star(x, y) else { return };
        let Some(cell) = frame.cell_mut((x, y)).filter(|cell| cell.symbol() == " ") else {
            return;
        };
        let glow = (self.seconds * 0.45 + phase * TAU).sin() * 0.5 + 0.5;
        let glow = (glow * 6.0).round() / 6.0;
        cell.set_symbol(STAR)
            .set_fg(sky.ground.mix(Rgb::WHITE, 0.08 + 0.26 * glow).into());
    }

    /// Lets a meteor fall through the upper sky now and then; whether one
    /// is seen.
    fn paint_meteor(&self, frame: &mut Frame, sky: &Sky) -> bool {
        let turn = (self.seconds / METEOR_EVERY).floor();
        let since = self.seconds - turn * METEOR_EVERY;
        if turn < 1.0 || since > METEOR_LASTS {
            return false;
        }
        // Where and which way it falls follows from its number.
        let chance = |salt: f32| ((turn * 12.989 + salt) * 78.233).sin().abs().fract();
        let at = since / METEOR_LASTS;
        let way = if chance(1.0) < 0.5 { -1.0 } else { 1.0 };
        let width = f32::from(sky.area.width);
        let start = (
            f32::from(sky.area.x) + width * (0.5 - way * (0.15 + 0.3 * chance(2.0))),
            f32::from(sky.area.y) * 2.0 + 2.0 + 10.0 * chance(3.0),
        );
        let gone = 62.0 * at;
        let fades = 1.0 - (2.0 * at - 1.0).abs().powi(3);
        for step in 0..TRAIL {
            let back = f32::from(step);
            let along = gone - back;
            if along < 0.0 {
                break;
            }
            let share = 1.0 - back / f32::from(TRAIL);
            let light = METEOR_LIGHT * share * share * fades;
            let place = (start.0 + way * along * 0.92, start.1 + along * 0.39);
            brighten(frame, sky, place, light);
        }
        true
    }
}

/// Lightens the half cell at `place`, unless something stands there.
fn brighten(frame: &mut Frame, sky: &Sky, place: (f32, f32), light: f32) {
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
    let lit = |under: Rgb| under.mix(Rgb::WHITE, light);
    let (above, behind) = if half % 2 == 0 {
        (lit(above), behind)
    } else {
        (above, lit(behind))
    };
    cell.set_symbol(HALF)
        .set_fg(above.into())
        .set_bg(behind.into());
}

/// The cell or half cell a place lies in.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place on the screen, checked to be neither negative nor too large"
)]
fn whole(place: f32) -> Option<u16> {
    (0.0..f32::from(u16::MAX))
        .contains(&place)
        .then_some(place as u16)
}

/// The lights over one column.
#[derive(Debug, Clone, Copy)]
struct Curtain {
    /// Rows they reach up.
    reach: f32,
    /// How bright their foot is.
    foot: f32,
}

impl Curtain {
    /// Slow waves of different length pass through each other, so the shape
    /// never repeats while anybody watches.
    fn new(at: f32, time: f32, height: f32, strength: f32) -> Self {
        let wave = |turns: f32, speed: f32| (at * turns * TAU + time * speed).sin();
        let ridge = 0.5 + 0.3 * wave(1.1, 0.17) + 0.24 * wave(2.6, -0.29);
        let rays = 0.82 + 0.12 * wave(7.3, 0.41) + 0.06 * wave(17.0, -0.63);
        Self {
            reach: height * (0.2 + 0.8 * ridge.clamp(0.0, 1.0)),
            foot: rays * strength,
        }
    }

    /// The share of the light `above` rows over the foot. `grain` (0 to 1)
    /// blurs the edge between two steps.
    fn shade(self, above: f32, grain: f32) -> f32 {
        let left = (1.0 - (above + 0.25) / self.reach).max(0.0);
        (left * left * self.foot * STEPS / BUSY + grain).floor() / STEPS * BUSY
    }
}

/// The color `at` (0 to 1) along three hues.
fn blend(hues: &[Rgb; 3], at: f32) -> Rgb {
    let [first, middle, last] = *hues;
    let at = at.clamp(0.0, 1.0) * 2.0;
    if at < 1.0 {
        first.mix(middle, at)
    } else {
        middle.mix(last, at - 1.0)
    }
}

/// A number that looks like chance and stays the same for a cell.
fn chance(x: u16, y: u16) -> u32 {
    let mut mixed = (u32::from(x) << 16 | u32::from(y)).wrapping_mul(0x9e37_79b1);
    mixed ^= mixed >> 15;
    mixed = mixed.wrapping_mul(0x85eb_ca77);
    mixed ^ (mixed >> 13)
}

/// The grain of both halves of a cell, 0 to 1.
fn grain(x: u16, y: u16) -> (f32, f32) {
    let [first, second, ..] = chance(x, y).to_le_bytes();
    (f32::from(first) / 256.0, f32::from(second) / 256.0)
}

/// When the star of a cell shines, 0 to 1; most cells have none. The same
/// cells for ever, so the sky keeps its stars.
fn star(x: u16, y: u16) -> Option<f32> {
    let mixed = chance(x, y);
    let phase = u16::try_from(mixed >> 20).unwrap_or(0);
    mixed
        .is_multiple_of(STAR_FIELD)
        .then(|| f32::from(phase) / 4096.0)
}
