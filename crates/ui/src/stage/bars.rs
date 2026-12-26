//! Bars on their way from the last reading to this one. A new reading that
//! comes while a bar still moves bends its way and never stops it, so from
//! beat to beat it is one movement.

use std::time::Duration;

use ratatui::buffer::Buffer;

use super::frame::Frame;
use super::{Change, RISE, predecessor};
use crate::color::Rgb;
use crate::motion::{Spring, ease_in_out, progress};
use crate::scene::{Mark, Scene, paint_bar};

/// A mark on its way, its color with it.
#[derive(Debug, Clone, Copy)]
struct Way {
    end: Spring,
    from: Rgb,
    to: Rgb,
    /// When it set out for the color `to`, and how long that takes.
    began: Duration,
    span: Duration,
}

impl Way {
    /// At rest on `mark`.
    fn at(mark: Mark, now: Duration) -> Self {
        Self {
            end: Spring::new(mark.end, RISE, now),
            from: mark.color,
            to: mark.color,
            began: now,
            span: RISE,
        }
    }

    /// Sends it to `aim`, which it reaches within `settle`.
    fn send(&mut self, aim: Mark, settle: Duration, now: Duration) {
        if aim.color != self.to {
            // What is not there yet has no color of its own to come from.
            let is_there = self.end.value() > 0.0;
            self.from = if is_there { self.color(now) } else { aim.color };
            self.to = aim.color;
            self.began = now;
            self.span = settle;
        }
        self.end.set_settle(settle);
        self.end.follow(aim.end, now);
    }

    fn color(&self, now: Duration) -> Rgb {
        let at = progress(self.began, self.span, now);
        self.from.mix(self.to, ease_in_out(at))
    }

    fn mark(&mut self, now: Duration) -> Mark {
        Mark {
            end: self.end.follow(self.end.target(), now),
            color: self.color(now),
        }
    }

    fn moves(&self, now: Duration) -> bool {
        let turns = self.from != self.to && progress(self.began, self.span, now) < 1.0;
        self.end.moving() || turns
    }
}

/// Every bar of the scene.
#[derive(Debug, Default)]
pub(super) struct Bars {
    /// Where each mark of the scene is.
    ways: Vec<Way>,
    /// Whether each bar moves; one that stands is among the still cells.
    moving: Vec<bool>,
    /// Kept for its room.
    marks: Vec<Mark>,
}

impl Bars {
    /// Sends every bar of `scene` from where it was in `before` to its new
    /// marks. One that was not there rises from nothing in a view that just
    /// opened, else it stands where it is.
    pub(super) fn aim(
        &mut self,
        before: &Scene,
        scene: &Scene,
        change: &Change,
        still: &mut Buffer,
    ) {
        let ways = std::mem::take(&mut self.ways);
        self.moving.clear();
        for (index, bar) in scene.bars.iter().enumerate() {
            let aims = &scene.marks[bar.marks()];
            let known = predecessor(&before.bars, index, |old| bar.succeeds(old));
            let known = known.filter(|_| change.moves && !change.opens);
            let first = self.ways.len();
            if let Some(old) = known {
                let ways = ways[before.bars[old].marks()].iter().zip(aims);
                self.ways.extend(ways.map(|(way, aim)| {
                    let mut way = *way;
                    way.send(*aim, change.settle, change.now);
                    way
                }));
            } else {
                let rises = change.moves && change.opens;
                self.ways.extend(aims.iter().map(|aim| {
                    let end = if rises { 0.0 } else { aim.end };
                    let mut way = Way::at(Mark { end, ..*aim }, change.now);
                    way.send(*aim, RISE, change.now);
                    way
                }));
            }
            let moves = self.ways[first..].iter().any(|way| way.moves(change.now));
            if !moves {
                paint_bar(still, bar, aims);
            }
            self.moving.push(moves);
        }
    }

    /// Leaves those that have arrived among the still cells.
    pub(super) fn settle(
        &mut self,
        scene: &Scene,
        now: Duration,
        still: &mut Buffer,
        frame: &mut Frame,
    ) {
        for (bar, moving) in scene.bars.iter().zip(&mut self.moving) {
            if *moving {
                let ways = &mut self.ways[bar.marks()];
                *moving = false;
                for way in ways {
                    way.mark(now);
                    *moving |= way.moves(now);
                }
                if !*moving {
                    paint_bar(still, bar, &scene.marks[bar.marks()]);
                    frame.outdate(bar.area);
                }
            }
        }
    }

    /// Paints those that move; whether any does.
    pub(super) fn paint(&mut self, scene: &Scene, now: Duration, frame: &mut Frame) -> bool {
        for (bar, moving) in scene.bars.iter().zip(&self.moving) {
            if *moving {
                let ways = &mut self.ways[bar.marks()];
                self.marks.clear();
                self.marks.extend(ways.iter_mut().map(|way| way.mark(now)));
                paint_bar(frame, bar, &self.marks);
            }
        }
        self.moving.contains(&true)
    }
}
