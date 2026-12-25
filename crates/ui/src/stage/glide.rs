//! Lights that glide: the pill behind the tab shown and the band behind a
//! selected row. Each edge is a spring, the leading one faster than the one
//! that follows, so a light stretches as it sets out and gathers as it
//! arrives.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::style::Modifier;

use crate::color::Rgb;
use crate::motion::Spring;
use crate::scene::Light;

const LEADING: Duration = Duration::from_millis(110);
const TRAILING: Duration = Duration::from_millis(170);

/// Two edges across one direction, the lower one first.
#[derive(Debug)]
struct Span {
    low: Spring,
    high: Spring,
}

impl Span {
    fn new(low: u16, high: u16, now: Duration) -> Self {
        Self {
            low: Spring::new(f32::from(low), LEADING, now),
            high: Spring::new(f32::from(high), LEADING, now),
        }
    }

    fn aim(&mut self, low: u16, high: u16, now: Duration, moves: bool) {
        let (low, high) = (f32::from(low), f32::from(high));
        if !moves {
            self.low.settle_on(low);
            self.high.settle_on(high);
            return;
        }
        if low < self.low.target() {
            self.low.set_settle(LEADING);
            self.high.set_settle(TRAILING);
        } else if low > self.low.target() {
            self.low.set_settle(TRAILING);
            self.high.set_settle(LEADING);
        }
        self.low.follow(low, now);
        self.high.follow(high, now);
    }

    fn at(&mut self, now: Duration) -> (f32, f32) {
        let (low, high) = (self.low.target(), self.high.target());
        (self.low.follow(low, now), self.high.follow(high, now))
    }

    const fn moving(&self) -> bool {
        self.low.moving() || self.high.moving()
    }
}

#[derive(Debug)]
struct Glide {
    light: Light,
    columns: Span,
    rows: Span,
}

/// Every light on the screen.
#[derive(Debug, Default)]
pub(super) struct Glides(Vec<Glide>);

impl Glides {
    /// Sends the lights to where `lights` are now. A light that was not
    /// there appears in place, and one that is no longer wanted goes.
    pub(super) fn aim(&mut self, lights: &[Light], now: Duration, moves: bool) {
        self.0
            .retain(|glide| lights.iter().any(|light| light.of == glide.light.of));
        for light in lights {
            let area = light.area;
            if let Some(glide) = self.0.iter_mut().find(|glide| glide.light.of == light.of) {
                glide.light = *light;
                glide.columns.aim(area.left(), area.right(), now, moves);
                glide.rows.aim(area.top(), area.bottom(), now, moves);
            } else {
                self.0.push(Glide {
                    light: *light,
                    columns: Span::new(area.left(), area.right(), now),
                    rows: Span::new(area.top(), area.bottom(), now),
                });
            }
        }
    }

    /// Paints them where they are at `now`; whether any still moves.
    pub(super) fn paint(&mut self, buffer: &mut Buffer, now: Duration) -> bool {
        let mut moving = false;
        for glide in &mut self.0 {
            let columns = glide.columns.at(now);
            let rows = glide.rows.at(now);
            paint_light(buffer, &glide.light, columns, rows);
            moving |= glide.columns.moving() || glide.rows.moving();
        }
        moving
    }
}

/// Lights the cells between `columns` and `rows`; a cell only partly inside
/// takes that share of the light.
fn paint_light(buffer: &mut Buffer, light: &Light, columns: (f32, f32), rows: (f32, f32)) {
    let width = (columns.1 - columns.0).max(1.0);
    for y in cells(rows, buffer.area.top(), buffer.area.bottom()) {
        for x in cells(columns, buffer.area.left(), buffer.area.right()) {
            let share = overlap(columns, x) * overlap(rows, y);
            let Some(cell) = buffer.cell_mut((x, y)).filter(|_| share > 0.0) else {
                continue;
            };
            let at = (f32::from(x) - columns.0) / width;
            let fill = light.fill.0.mix(light.fill.1, at);
            cell.bg = Rgb::of(cell.bg, Rgb::default()).mix(fill, share).into();
            if let Some(ink) = light.ink {
                cell.fg = Rgb::of(cell.fg, ink).mix(ink, share).into();
                if share > 0.5 {
                    cell.modifier.insert(Modifier::BOLD);
                }
            }
        }
    }
}

/// How much of cell `at` lies between `edges`.
fn overlap(edges: (f32, f32), at: u16) -> f32 {
    let at = f32::from(at);
    (edges.1.min(at + 1.0) - edges.0.max(at)).clamp(0.0, 1.0)
}

/// The cells between `edges`, within `first..end`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place on the screen, clamped to it by the range's ends"
)]
fn cells(edges: (f32, f32), first: u16, end: u16) -> std::ops::Range<u16> {
    let low = (edges.0.floor().max(0.0) as u16).max(first);
    let high = (edges.1.ceil().max(0.0) as u16).min(end);
    low..high.max(low)
}
