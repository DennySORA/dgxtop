//! The screen as a function of time.
//!
//! The view is drawn once for each change of what it shows. The stage keeps
//! that drawing and composes every frame from it: the cells that stand
//! still, the bars on their way from the last reading to this one, the
//! charts that flow with time, the lights gliding to the row or tab that is
//! selected now, the sweep that uncovers a new view, and the messages above
//! it. It says how soon the next frame is wanted; nothing moving means none.

mod bars;
mod figures;
mod flows;
mod frame;
mod glide;
mod layers;
mod meteors;
mod sky;
mod sweep;
#[cfg(test)]
mod testing;
mod touches;
mod wheels;

use std::time::Duration;

use crossterm::event::KeyCode;
use dgxtop_core::config::Motion;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::color::Rgb;
use crate::scene::{Canvas, Light, Meteors, Scene};
use bars::Bars;
use figures::Figures;
pub(crate) use figures::rows_for_percent;
use flows::Flows;
pub(crate) use frame::Frame;
use glide::Glides;
use layers::Layers;
use meteors::{Shower, paint_rare};
use sky::Drift;
use sweep::Sweep;
#[cfg(test)]
pub(crate) use testing::{Screen, at_rest};
use touches::Touches;
use wheels::Wheels;

/// How long bars and charts take to rise in a view that opens.
const RISE: Duration = Duration::from_millis(520);
/// How much of the time to the next reading a bar takes to the last one, and
/// how long at most.
const UNDER_WAY: f32 = 0.9;
const LONGEST_WAY: Duration = Duration::from_millis(900);

/// How soon the next frame is wanted, the most pressing last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Need {
    /// Nothing moves.
    Rest,
    /// Only the slow light drifts, and charts move on with time.
    Drift,
    /// New readings glide to their place.
    Glide,
    /// The answer to a key is on its way.
    Answer,
}

/// What the screen shows, to tell a change of place from a change of values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    /// The tab, counted from the left.
    pub tab: usize,
    /// The rows between the header and the footer.
    pub body: Rect,
    /// The color of a blank screen.
    pub ground: Rgb,
}

/// How a new drawing takes the place of the last one.
#[derive(Debug, Clone, Copy)]
struct Change {
    now: Duration,
    /// Its view was not on the screen before.
    opens: bool,
    /// What changed glides; else it is there at once.
    moves: bool,
    /// How long a bar takes to its new reading.
    settle: Duration,
}

/// Which of `before` a part is a moment later: mostly the one at the same
/// `index`.
fn predecessor<T>(before: &[T], index: usize, is_it: impl Fn(&T) -> bool) -> Option<usize> {
    let same = before.get(index).filter(|old| is_it(old)).map(|_| index);
    same.or_else(|| before.iter().position(is_it))
}

/// The drawing on the screen and everything that moves on it.
#[derive(Debug)]
pub(crate) struct Stage {
    /// The view and every part of it that stands still.
    still: Buffer,
    /// Whether it was drawn anew since the last frame.
    redrawn: bool,
    scene: Scene,
    bars: Bars,
    /// How long a bar takes to its new reading.
    settle: Duration,
    flows: Flows,
    glides: Glides,
    figures: Figures,
    layers: Layers,
    touches: Touches,
    drift: Drift,
    wheels: Wheels,
    shower: Shower,
    sweep: Option<Sweep>,
    place: Option<Place>,
    /// The frame composed last.
    frame: Frame,
    /// Kept for its room.
    spare: Scene,
    motion: Motion,
    /// The terminal has too few colors for shades of light: a light and each
    /// cell of a bar have one color, and the sky stays dark (D-185).
    is_plain: bool,
    /// Whether somebody watches.
    watched: bool,
}

impl Stage {
    /// An empty screen on which so much moves.
    pub(crate) fn new(motion: Motion, is_plain: bool) -> Self {
        Self {
            still: Buffer::empty(Rect::ZERO),
            redrawn: true,
            scene: Scene::default(),
            bars: Bars::default(),
            settle: LONGEST_WAY,
            flows: Flows::default(),
            glides: Glides::default(),
            figures: Figures::default(),
            layers: Layers::default(),
            touches: Touches::default(),
            drift: Drift::default(),
            wheels: Wheels::default(),
            shower: Shower::default(),
            sweep: None,
            place: None,
            frame: Frame::new(),
            spare: Scene::default(),
            motion,
            is_plain,
            watched: true,
        }
    }

    /// Lets so much move from now on, shown with the next drawing.
    pub(crate) fn set_motion(&mut self, motion: Motion) {
        if self.motion == motion {
            return;
        }
        self.motion = motion;
        if motion == Motion::Off {
            self.sweep = None;
            self.touches = Touches::default();
        }
    }

    /// Whether anything glides to its place; else it stands there at once.
    fn moves(&self) -> bool {
        self.motion != Motion::Off
    }

    /// Whether the slow light drifts.
    fn drifts(&self) -> bool {
        self.watched && self.motion == Motion::Full
    }

    /// What was drawn last.
    pub(crate) const fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Whether somebody watches, so the slow light is worth its frames.
    pub(crate) const fn set_watched(&mut self, watched: bool) {
        self.watched = watched;
    }

    pub(crate) const fn is_watched(&self) -> bool {
        self.watched
    }

    /// A key was pressed: where the screen names it, it lights up.
    pub(crate) fn press(&mut self, key: KeyCode, now: Duration) {
        if self.moves() {
            self.touches.press(key, now);
        }
    }

    /// New readings arrived, put together at `boot_ns` on the boot clock;
    /// the next ones come `interval` later.
    pub(crate) fn beat(&mut self, now: Duration, boot_ns: u64, interval: Duration) {
        self.flows.hear(boot_ns, now);
        self.settle = interval.mul_f32(UNDER_WAY).min(LONGEST_WAY);
        if self.motion == Motion::Full {
            self.touches.beat(now);
        }
    }

    /// Draws what the screen of `area` shows from `now` on: `paint` draws it
    /// and says where that is. What was there before glides to its new
    /// place, and a new view uncovers itself from the side it lies on.
    pub(crate) fn draw(
        &mut self,
        area: Rect,
        now: Duration,
        paint: impl FnOnce(&mut Canvas<'_>) -> Option<Place>,
    ) {
        let before = std::mem::replace(&mut self.scene, std::mem::take(&mut self.spare));
        self.scene.clear();
        self.still.resize(area);
        self.still.reset();
        let place = paint(&mut Canvas::new(&mut self.still, &mut self.scene));
        if self.is_plain {
            self.scene.sky = None;
            flatten(&mut self.scene.lights);
            for bar in &mut self.scene.bars {
                bar.is_plain = true;
            }
        }
        let tab = |place: Option<Place>| place.map(|place| place.tab);
        let entered = place.is_some() && tab(self.place) != tab(place);
        if let Some(place) = place.filter(|_| self.moves()) {
            let from = self.place.filter(|from| from.ground == place.ground);
            // Another theme comes over the whole screen, as the first view
            // does.
            if entered || from.is_none() {
                let old = self.frame.cells().clone();
                self.sweep = Some(Sweep::new(old, from.map(|from| from.tab), place, now));
            }
        }
        let moves = self.moves();
        let change = Change {
            now,
            opens: entered,
            moves,
            settle: self.settle,
        };
        self.bars
            .aim(&before, &self.scene, &change, &mut self.still);
        self.flows.aim(&before, &self.scene, &change);
        self.glides.aim(&self.scene.lights, now, moves);
        self.figures.aim(&self.scene.figures, now, moves);
        self.layers.aim(&mut self.scene.layers, now, moves);
        self.place = place;
        self.redrawn = true;
        self.spare = before;
    }

    /// The frame at `now` and how soon the next one is wanted.
    pub(crate) fn frame(&mut self, now: Duration) -> (&Frame, Need) {
        let (still, frame) = (&mut self.still, &mut self.frame);
        self.bars.settle(&self.scene, now, still, frame);
        let how = (self.motion != Motion::Off, self.redrawn);
        let mut need = self.flows.paint(&self.scene, now, how, still, frame);
        self.frame.begin(&self.still, self.redrawn);
        self.redrawn = false;
        if self.bars.paint(&self.scene, now, &mut self.frame) {
            need = Need::Glide;
        }
        need = need.max(self.paint_light(now));
        if self.glides.paint(&mut self.frame, now) {
            need = Need::Answer;
        }
        if self.figures.paint(&mut self.frame, now) {
            need = need.max(Need::Glide);
        }
        let keys = &self.scene.keys;
        if self.touches.paint_keys(&mut self.frame, keys, now) {
            need = Need::Answer;
        }
        if let Some(sweep) = &self.sweep {
            if sweep.paint(&mut self.frame, now) {
                need = Need::Answer;
            } else {
                self.sweep = None;
            }
        }
        if self.layers.paint(&mut self.frame, now) {
            need = Need::Answer;
        }
        (&self.frame, need)
    }

    /// Paints what shines on its own; where it does not drift, it stands
    /// still.
    fn paint_light(&mut self, now: Duration) -> Need {
        let mut need = Need::Rest;
        let drifts = self.drifts();
        self.drift.advance(now, drifts);
        if let Some(sky) = &self.scene.sky {
            let frame = &mut self.frame;
            self.drift.paint_sky(frame, sky, now);
            let falls = match sky.meteors {
                Meteors::Never => false,
                Meteors::Rare => drifts && paint_rare(frame, sky, self.drift.seconds()),
                // It says that something happened, so it waits for nobody
                // to watch.
                Meteors::Shower { number, hue } => {
                    self.motion == Motion::Full && self.shower.paint(frame, sky, (number, hue), now)
                }
            };
            if falls {
                need = Need::Glide;
            }
        }
        if let Some(brand) = &self.scene.brand {
            self.drift.paint_brand(&mut self.frame, brand);
        }
        let wheels = &self.scene.wheels;
        self.wheels
            .paint(&mut self.frame, wheels, self.drift.seconds());
        let turns = !wheels.is_empty();
        if drifts && (turns || self.scene.sky.is_some() || self.scene.brand.is_some()) {
            need = need.max(Need::Drift);
        }
        if let Some(area) = self.scene.pulse
            && self.touches.paint_pulse(&mut self.frame, area, now)
        {
            need = Need::Glide;
        }
        need
    }
}

/// Gives every light one color. One that lies on another is cut out of it:
/// the value that is chosen on the chosen row.
fn flatten(lights: &mut [Light]) {
    for index in 0..lights.len() {
        let (under, rest) = lights.split_at_mut(index);
        let Some(light) = rest.first_mut() else {
            return;
        };
        let holds = |it: &Light| it.area.intersection(light.area) == light.area;
        let color = if under.iter().any(holds) {
            Rgb(0, 0, 0)
        } else {
            light.fill.0
        };
        light.fill = (color, color);
    }
}

#[cfg(test)]
mod tests;
