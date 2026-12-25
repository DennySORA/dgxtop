//! The screen as a function of time.
//!
//! The view is drawn once for each change of what it shows. The stage keeps
//! that drawing and composes every frame from it: the cells that stand
//! still, the moving parts on their way from the last reading to this one,
//! the lights gliding to the row or tab that is selected now, the sweep that
//! uncovers a new view, and the messages above it. It says how soon the next
//! frame is wanted; nothing moving means none.

mod figures;
mod frame;
mod glide;
mod layers;
mod sky;
mod sweep;
mod touches;

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::color::Rgb;
use crate::motion::{ease_out, progress};
use crate::scene::{Canvas, Mark, Scene, paint_part};
use figures::Figures;
pub(crate) use figures::rows_for_percent;
pub(crate) use frame::Frame;
use glide::Glides;
use layers::Layers;
use sky::Drift;
use sweep::Sweep;
use touches::Touches;

/// How long a part takes to its new reading.
const SETTLE: Duration = Duration::from_millis(520);

/// How soon the next frame is wanted, the most pressing last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Need {
    /// Nothing moves.
    Rest,
    /// Only the slow light drifts.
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

/// The drawing on the screen and everything that moves on it.
#[derive(Debug)]
pub(crate) struct Stage {
    /// The view and every part of it that stands still.
    still: Buffer,
    /// Whether it was drawn anew since the last frame.
    redrawn: bool,
    scene: Scene,
    /// Where each mark of the scene set out from.
    from: Vec<Mark>,
    /// When each part of the scene set out; one that stands is among the
    /// still cells.
    began: Vec<Option<Duration>>,
    glides: Glides,
    figures: Figures,
    layers: Layers,
    touches: Touches,
    drift: Drift,
    sweep: Option<Sweep>,
    place: Option<Place>,
    /// The frame composed last.
    frame: Frame,
    /// Kept for their room.
    spare: Scene,
    marks: Vec<Mark>,
    moves: bool,
    /// Whether the slow light may drift: somebody watches.
    watched: bool,
}

impl Stage {
    /// An empty screen; without `moves` everything stands at its place at
    /// once.
    pub(crate) fn new(moves: bool) -> Self {
        Self {
            still: Buffer::empty(Rect::ZERO),
            redrawn: true,
            scene: Scene::default(),
            from: Vec::new(),
            began: Vec::new(),
            glides: Glides::default(),
            figures: Figures::default(),
            layers: Layers::default(),
            touches: Touches::default(),
            drift: Drift::default(),
            sweep: None,
            place: None,
            frame: Frame::new(),
            spare: Scene::default(),
            marks: Vec::new(),
            moves,
            watched: moves,
        }
    }

    /// Whether somebody watches, so the slow light is worth its frames.
    pub(crate) const fn set_watched(&mut self, watched: bool) {
        self.watched = watched;
    }

    /// A key was pressed: where the screen names it, it lights up.
    pub(crate) fn press(&mut self, key: String, now: Duration) {
        if self.moves {
            self.touches.press(key, now);
        }
    }

    /// New readings arrived.
    pub(crate) const fn beat(&mut self, now: Duration) {
        if self.moves {
            self.touches.beat(now);
        }
    }

    /// Draws what the screen of `area` shows from `now` on: `paint` draws it
    /// and says where that is. What was there before glides to its new
    /// place, and a new view uncovers itself from the side it lies on.
    pub(crate) fn draw<R>(
        &mut self,
        area: Rect,
        now: Duration,
        paint: impl FnOnce(&mut Canvas<'_>) -> (Option<Place>, R),
    ) -> R {
        self.marks_at(now);
        let shown = std::mem::take(&mut self.marks);
        let before = std::mem::replace(&mut self.scene, std::mem::take(&mut self.spare));
        self.scene.clear();
        self.still.resize(area);
        self.still.reset();
        let (place, outcome) = paint(&mut Canvas::new(&mut self.still, &mut self.scene));
        let tab = |place: Option<Place>| place.map(|place| place.tab);
        let entered = place.is_some() && tab(self.place) != tab(place);
        if let Some(place) = place.filter(|_| entered && self.moves) {
            self.sweep = Some(Sweep::new(
                self.frame.cells().clone(),
                self.place.map(|from| from.tab),
                place,
                now,
            ));
        }
        self.set_out(&before, &shown, entered, now);
        self.glides.aim(&self.scene.lights, now, self.moves);
        self.figures.aim(&self.scene.figures, now, self.moves);
        self.layers.aim(&mut self.scene.layers, now, self.moves);
        self.place = place;
        self.redrawn = true;
        self.spare = before;
        self.marks = shown;
        outcome
    }

    /// Sends every part of the scene on its way from where `before` stood
    /// (`shown`) to its new marks. A part that was not there rises from
    /// nothing when its view was `entered`, else it stands where it is.
    fn set_out(&mut self, before: &Scene, shown: &[Mark], entered: bool, now: Duration) {
        let old_from = std::mem::take(&mut self.from);
        let old_began = std::mem::take(&mut self.began);
        self.from.reserve(self.scene.marks.len());
        for (index, part) in self.scene.parts.iter().enumerate() {
            let known = before
                .parts
                .get(index)
                .filter(|old| part.succeeds(old))
                .map(|_| index)
                .or_else(|| before.parts.iter().position(|old| part.succeeds(old)))
                .filter(|_| !entered);
            let aims = &self.scene.marks[part.marks()];
            let began = if !self.moves {
                self.from.extend_from_slice(aims);
                None
            } else if let Some(old) = known {
                let marks = before.parts[old].marks();
                if before.marks[marks.clone()] == *aims {
                    // Nothing new to go to: it stays on its way.
                    self.from.extend_from_slice(&old_from[marks]);
                    old_began[old]
                } else {
                    self.from.extend_from_slice(&shown[marks]);
                    Some(now)
                }
            } else {
                self.from.extend(aims.iter().map(|aim| Mark {
                    end: if entered { 0.0 } else { aim.end },
                    color: aim.color,
                }));
                entered.then_some(now)
            };
            if began.is_none() {
                paint_part(&mut self.still, part, aims);
            }
            self.began.push(began);
        }
    }

    /// Where every mark of the scene stands at `now`, into `self.marks`.
    fn marks_at(&mut self, now: Duration) {
        self.marks.clear();
        for (part, began) in self.scene.parts.iter().zip(&self.began) {
            let at = began.map_or(1.0, |began| ease_out(progress(began, SETTLE, now)));
            let from = &self.from[part.marks()];
            let aims = &self.scene.marks[part.marks()];
            self.marks.extend(
                from.iter()
                    .zip(aims)
                    .map(|(from, aim)| from.toward(*aim, at)),
            );
        }
    }

    /// Leaves every part that has arrived among the still cells.
    fn settle(&mut self, now: Duration) {
        for (part, began) in self.scene.parts.iter().zip(&mut self.began) {
            if began.is_some_and(|began| progress(began, SETTLE, now) >= 1.0) {
                *began = None;
                paint_part(&mut self.still, part, &self.scene.marks[part.marks()]);
                self.frame.outdate(part.area);
            }
        }
    }

    /// The frame at `now` and how soon the next one is wanted.
    pub(crate) fn frame(&mut self, now: Duration) -> (&Frame, Need) {
        let mut need = Need::Rest;
        self.settle(now);
        self.frame.begin(&self.still, self.redrawn);
        self.redrawn = false;
        if self.began.iter().any(Option::is_some) {
            need = Need::Glide;
            self.marks_at(now);
            for (part, began) in self.scene.parts.iter().zip(&self.began) {
                if began.is_some() {
                    paint_part(&mut self.frame, part, &self.marks[part.marks()]);
                }
            }
        }
        if self.moves {
            need = need.max(self.paint_light(now));
        }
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

    /// Paints what shines on its own.
    fn paint_light(&mut self, now: Duration) -> Need {
        let mut need = Need::Rest;
        self.drift.advance(now, self.watched);
        if let Some(sky) = &self.scene.sky
            && self.drift.paint_sky(&mut self.frame, sky, now)
            && self.watched
        {
            need = Need::Glide;
        }
        if let Some(brand) = &self.scene.brand {
            self.drift.paint_brand(&mut self.frame, brand);
        }
        if self.watched && (self.scene.sky.is_some() || self.scene.brand.is_some()) {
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

/// What `paint` leaves on a screen of `area` once everything stands still.
#[cfg(test)]
pub(crate) fn at_rest<R>(area: Rect, paint: impl FnOnce(&mut Canvas<'_>) -> R) -> (Buffer, R) {
    let mut stage = Stage::new(false);
    let outcome = stage.draw(area, Duration::ZERO, |canvas| (None, paint(canvas)));
    let (frame, need) = stage.frame(Duration::ZERO);
    assert_eq!(need, Need::Rest);
    (frame.cells().clone(), outcome)
}

#[cfg(test)]
mod tests;
