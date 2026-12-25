//! Large numbers: smooth digits many rows high that turn into the next ones.
//!
//! They are drawn in half cells with soft edges and a glow, over whatever
//! light is behind them.

mod strokes;

use std::time::Duration;

use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::frame::Frame;
use crate::color::Rgb;
use crate::motion::{Spring, ease_in_out, progress};
use crate::num::scaled_floor;
use crate::scene::{Figure, HALF, STAR};
use strokes::{ASPECT, Point, Stroke};

/// How long a digit takes to turn into another, and the number to make room
/// for one more.
const TURN: Duration = Duration::from_millis(380);
const SHIFT: Duration = Duration::from_millis(320);
/// Shares of a digit's height: the room between two digits and the width of
/// the pen.
const GAP: f32 = 0.17;
const PEN: f32 = 0.145;
/// Follows the last digit at its head, after a blank.
const SIGN: &str = "%";
const SIGN_COLUMNS: f32 = 2.0;
/// The thinnest pen, in half cells.
const THIN: f32 = 1.5;
/// How far the glow reaches, and how much of its color it takes at the edge
/// of the stroke.
const GLOW: f32 = 2.4;
const GLOW_SHARE: f32 = 0.26;
const MARGIN: u16 = 5;
/// The white in the ink at the foot and at the head of a digit.
const FOOT: f32 = 0.1;
const HEAD: f32 = 0.48;
/// Less of a color than this is not seen.
const FAINT: f32 = 0.02;
/// Steps of the ink and of the glow: a smaller change repaints no cell.
const INK_STEPS: f32 = 6.0;
const GLOW_STEPS: f32 = 16.0;
/// A new color comes in one step, and in one more for each such difference
/// of a channel: each step repaints the whole number.
const COLOR_STEP: u8 = 40;

/// Every large number on the screen.
#[derive(Debug, Default)]
pub(super) struct Figures(Vec<Turning>);

/// One number and its digits on their way.
#[derive(Debug)]
struct Turning {
    figure: Figure,
    /// Its digits from the right, the ones that go included.
    digits: Vec<Digit>,
    /// Where the last digit ends, in cells from the left of the area.
    edge: Spring,
    /// The color it comes from.
    color: Rgb,
    colored_at: Duration,
    /// The cells it covers, while nothing moves.
    shades: Option<Shades>,
}

/// One digit on its way from what it was.
#[derive(Debug)]
struct Digit {
    shown: char,
    from: Stroke,
    to: Stroke,
    began: Duration,
}

/// How much of the ink and of its glow each half cell of `area` takes.
#[derive(Debug, Default)]
struct Shades {
    area: Rect,
    cells: Vec<[Shade; 2]>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Shade {
    ink: f32,
    glow: f32,
}

/// The sizes of a number `rows` high, in half cells.
#[derive(Debug, Clone, Copy)]
struct Sizes {
    height: f32,
    width: f32,
    gap: f32,
    pen: f32,
}

impl Sizes {
    fn of(rows: u16) -> Self {
        let height = f32::from(rows) * 2.0;
        Self {
            height,
            width: height * ASPECT,
            gap: height * GAP,
            pen: (height * PEN).max(THIN),
        }
    }

    /// The columns of `count` digits.
    fn columns(self, count: usize) -> f32 {
        let count = f32::from(u16::try_from(count).unwrap_or(u16::MAX));
        count * self.width + (count - 1.0).max(0.0) * self.gap
    }
}

/// The most rows a percentage may be high to fit `columns` whatever it is.
pub(crate) fn rows_for_percent(columns: u16) -> u16 {
    (1..=columns)
        .take_while(|rows| Sizes::of(*rows).columns(3) + SIGN_COLUMNS <= f32::from(columns))
        .last()
        .unwrap_or(0)
}

impl Figures {
    /// Sends the numbers to what `figures` say now. One that was not there
    /// grows from nothing.
    pub(super) fn aim(&mut self, figures: &[Figure], now: Duration, moves: bool) {
        self.0
            .retain(|turning| figures.iter().any(|figure| figure.of == turning.figure.of));
        for figure in figures {
            match self
                .0
                .iter_mut()
                .find(|turning| turning.figure.of == figure.of)
            {
                Some(turning) => turning.aim(figure, now),
                None => self.0.push(Turning::new(figure, now)),
            }
        }
        if !moves {
            for turning in &mut self.0 {
                turning.arrive();
            }
        }
    }

    /// Paints them as they are at `now`; whether any still turns.
    pub(super) fn paint(&mut self, frame: &mut Frame, now: Duration) -> bool {
        let mut moving = false;
        for turning in &mut self.0 {
            moving |= turning.paint(frame, now);
        }
        moving
    }
}

impl Turning {
    fn new(figure: &Figure, now: Duration) -> Self {
        let mut turning = Self {
            figure: Figure {
                digits: String::new(),
                ..figure.clone()
            },
            digits: Vec::new(),
            edge: Spring::new(edge_of(figure), SHIFT, now),
            color: figure.color,
            colored_at: now,
            shades: None,
        };
        turning.aim(figure, now);
        turning
    }

    fn aim(&mut self, figure: &Figure, now: Duration) {
        if self.figure == *figure {
            return;
        }
        if self.figure.color != figure.color {
            self.color = self.color_at(now);
            self.colored_at = now;
        }
        if self.figure.area != figure.area {
            self.edge.settle_on(edge_of(figure));
        }
        let mut wanted = figure.digits.chars().rev();
        for digit in &mut self.digits {
            digit.turn_to(wanted.next(), now);
        }
        for shown in wanted {
            self.digits.push(Digit {
                shown,
                from: Stroke::SEED,
                to: Stroke::of(shown),
                began: now,
            });
        }
        self.edge.follow(edge_of(figure), now);
        self.figure = figure.clone();
        self.shades = None;
    }

    /// Everything stands at its place.
    fn arrive(&mut self) {
        self.edge.settle_on(edge_of(&self.figure));
        self.color = self.figure.color;
        for digit in &mut self.digits {
            digit.from = digit.to;
        }
    }

    fn color_at(&self, now: Duration) -> Rgb {
        let steps = f32::from(1 + self.color.distance(self.figure.color) / COLOR_STEP);
        let at = progress(self.colored_at, TURN, now);
        self.color
            .mix(self.figure.color, (at * steps).ceil() / steps)
    }

    fn paint(&mut self, frame: &mut Frame, now: Duration) -> bool {
        let edge = self.edge.follow(edge_of(&self.figure), now);
        self.digits
            .retain(|digit| digit.shown != ' ' || digit.moving(now));
        let turning = self.edge.moving() || self.digits.iter().any(|digit| digit.moving(now));
        let color = self.color_at(now);
        let shades = match self.shades.take() {
            Some(shades) if !turning => shades,
            _ => self.shades(edge, frame.area(), now),
        };
        shades.paint(frame, color, self.figure.area);
        self.paint_sign(frame, color, edge);
        if !turning {
            self.shades = Some(shades);
        }
        turning || color != self.figure.color
    }

    /// The cells the number covers with its last digit ending at `edge`.
    fn shades(&self, edge: f32, screen: Rect, now: Duration) -> Shades {
        let area = self.figure.area;
        let sizes = Sizes::of(area.height);
        let mut shades = Shades::new(
            Rect::new(
                area.x.saturating_sub(MARGIN),
                area.y.saturating_sub(MARGIN / 2),
                area.width + 2 * MARGIN,
                area.height + MARGIN - 1,
            )
            .intersection(screen),
        );
        let left = f32::from(area.x);
        let top = f32::from(area.y) * 2.0;
        let mut right = left + edge;
        for digit in &self.digits {
            let place = (right - sizes.width, top);
            shades.draw(
                &digit.at(now),
                place,
                (sizes.width, sizes.height),
                sizes.pen,
            );
            right -= sizes.width + sizes.gap;
        }
        shades
    }

    fn paint_sign(&self, frame: &mut Frame, color: Rgb, edge: f32) {
        let area = self.figure.area;
        let columns = scaled_floor(f64::from(edge + 1.0), u16::MAX);
        if self.digits.is_empty() {
            return;
        }
        if let Some(cell) = frame.cell_mut((area.x.saturating_add(columns), area.y)) {
            if cell.symbol() == HALF {
                cell.bg = Rgb::of(cell.fg, Rgb::default())
                    .mix(Rgb::of(cell.bg, Rgb::default()), 0.5)
                    .into();
            }
            cell.set_symbol(SIGN)
                .set_fg(color.mix(Rgb::WHITE, HEAD).into())
                .modifier
                .insert(Modifier::BOLD);
        }
    }
}

/// Where the last digit of `figure` ends, from the left of its area.
fn edge_of(figure: &Figure) -> f32 {
    let digits = Sizes::of(figure.area.height).columns(figure.digits.len());
    ((f32::from(figure.area.width) - digits) / 2.0).round() + digits
}

impl Digit {
    fn turn_to(&mut self, wanted: Option<char>, now: Duration) {
        let wanted = wanted.unwrap_or(' ');
        if wanted != self.shown {
            self.from = self.at(now);
            self.to = Stroke::of(wanted);
            self.shown = wanted;
            self.began = now;
        }
    }

    fn at(&self, now: Duration) -> Stroke {
        let at = progress(self.began, TURN, now);
        self.from.toward(&self.to, ease_in_out(at))
    }

    fn moving(&self, now: Duration) -> bool {
        self.from != self.to && progress(self.began, TURN, now) < 1.0
    }
}

impl Shades {
    fn new(area: Rect) -> Self {
        let cells = usize::from(area.width) * usize::from(area.height);
        Self {
            area,
            cells: vec![[Shade::default(); 2]; cells],
        }
    }

    /// Adds `stroke`, drawn in `size` half cells from `place` with a `pen`
    /// that wide.
    fn draw(&mut self, stroke: &Stroke, place: Point, size: Point, pen: f32) {
        let half = pen / 2.0;
        let line = stroke.0.map(|(x, y)| {
            (
                place.0 + half + x * (size.0 - pen),
                place.1 + half + y * (size.1 - pen),
            )
        });
        let reach = f32::from(MARGIN);
        let width = usize::from(self.area.width).max(1);
        for (y, row) in (self.area.y..).zip(self.cells.chunks_mut(width)) {
            let middle = f32::from(y) * 2.0 + 1.0;
            if middle < place.1 - reach || middle > place.1 + size.1 + reach {
                continue;
            }
            for (x, cell) in (self.area.x..).zip(row) {
                let x = f32::from(x) + 0.5;
                if x < place.0 - reach || x > place.0 + size.0 + reach {
                    continue;
                }
                for (shade, y) in cell.iter_mut().zip([middle - 0.5, middle + 0.5]) {
                    let away = distance((x, y), &line) - half;
                    let far = away.max(0.0) / GLOW;
                    let ink = (0.5 - away).clamp(0.0, 1.0);
                    let glow = GLOW_SHARE * (-far * far).exp();
                    shade.ink = shade.ink.max((ink * INK_STEPS).round() / INK_STEPS);
                    shade.glow = shade.glow.max((glow * GLOW_STEPS).round() / GLOW_STEPS);
                }
            }
        }
    }

    /// Lays the ink over the cells of `frame`; it grows lighter from the
    /// foot of `digits` to their head.
    fn paint(&self, frame: &mut Frame, color: Rgb, digits: Rect) {
        let width = usize::from(self.area.width).max(1);
        let height = f32::from(digits.height) * 2.0;
        for (y, row) in (self.area.y..).zip(self.cells.chunks(width)) {
            let below = f32::from(digits.bottom()) - f32::from(y);
            for (x, shades) in (self.area.x..).zip(row) {
                if shades.iter().all(|shade| shade.ink.max(shade.glow) < FAINT) {
                    continue;
                }
                let Some(cell) = frame.cell_mut((x, y)) else {
                    continue;
                };
                let behind = Rgb::of(cell.bg, Rgb::default());
                let [upper, lower] = *shades;
                let inked = upper.ink.max(lower.ink) >= FAINT;
                let above = match cell.symbol() {
                    HALF => Rgb::of(cell.fg, behind),
                    " " => behind,
                    STAR if inked => behind,
                    _ => {
                        // What stands beside a digit is only shone upon.
                        let glow = f32::midpoint(upper.glow, lower.glow);
                        cell.set_bg(behind.mix(color, glow).into());
                        continue;
                    }
                };
                let ink = |half: f32| {
                    let up = ((below * 2.0 - half) / height).clamp(0.0, 1.0);
                    color.mix(Rgb::WHITE, FOOT + (HEAD - FOOT) * up)
                };
                let lay = |under: Rgb, shade: Shade, half: f32| {
                    under
                        .mix(color, shade.glow * (1.0 - shade.ink))
                        .mix(ink(half), shade.ink)
                };
                cell.set_symbol(HALF)
                    .set_fg(lay(above, upper, 0.5).into())
                    .set_bg(lay(behind, lower, 1.5).into());
            }
        }
    }
}

/// How far `at` is from the nearest place on `line`.
fn distance(at: Point, line: &[Point]) -> f32 {
    let mut nearest = f32::MAX;
    for (from, to) in line.iter().zip(line.iter().skip(1)) {
        let along = (to.0 - from.0, to.1 - from.1);
        let away = (at.0 - from.0, at.1 - from.1);
        let long = along.0 * along.0 + along.1 * along.1;
        let share = if long > 0.0 {
            ((away.0 * along.0 + away.1 * along.1) / long).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let left = (away.0 - along.0 * share, away.1 - along.1 * share);
        nearest = nearest.min(left.0 * left.0 + left.1 * left.1);
    }
    nearest.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;

    const AREA: Rect = Rect::new(10, 2, 60, 12);

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn figure(digits: &str) -> Figure {
        Figure {
            of: "gpu".into(),
            area: AREA,
            digits: digits.into(),
            color: Rgb(200, 80, 60),
        }
    }

    /// The half cells the number covers at `now`, and whether it still
    /// turns.
    fn inked(figures: &mut Figures, now: Duration) -> (Vec<(u16, u16)>, bool) {
        let screen = Rect::new(0, 0, 80, 20);
        let mut frame = Frame::of(&Buffer::empty(screen));
        let turning = figures.paint(&mut frame, now);
        let covered = screen
            .positions()
            .filter(|at| {
                frame
                    .cells()
                    .cell(*at)
                    .is_some_and(|cell| Rgb::of(cell.fg, Rgb::default()).0 > 150)
            })
            .map(|at| (at.x, at.y))
            .collect();
        (covered, turning)
    }

    #[test]
    fn a_digit_turns_into_the_next_and_then_stands_still() {
        let mut figures = Figures::default();
        figures.aim(&[figure("8")], ms(0), true);
        let (seed, turning) = inked(&mut figures, ms(0));
        assert!(turning);
        let (eight, turning) = inked(&mut figures, ms(1000));
        assert!(!turning && eight.len() > seed.len(), "it grew");
        assert_eq!(inked(&mut figures, ms(5000)), (eight.clone(), false));

        figures.aim(&[figure("1")], ms(5000), true);
        let (first, turning) = inked(&mut figures, ms(5000));
        assert!(turning);
        assert_eq!(first, eight, "it sets out from where it was");
        let (halfway, _) = inked(&mut figures, ms(5230));
        let (one, turning) = inked(&mut figures, ms(6000));
        assert!(!turning && one.len() < eight.len());
        assert!(halfway != eight && halfway != one && !halfway.is_empty());

        // The same number again: nothing to do.
        figures.aim(&[figure("1")], ms(6000), true);
        assert_eq!(inked(&mut figures, ms(6000)), (one, false));
        // It goes with its GPU.
        figures.aim(&[], ms(6100), true);
        assert_eq!(inked(&mut figures, ms(6100)), (Vec::new(), false));
    }

    #[test]
    fn a_full_load_fits_beside_its_sign() {
        for columns in [12, 30, 62, 104] {
            let rows = rows_for_percent(columns);
            assert!(rows > 0);
            let mut figures = Figures::default();
            let area = Rect::new(0, 0, columns, rows);
            let whole = Figure {
                area,
                ..figure("100")
            };
            figures.aim(&[whole], ms(0), false);
            let mut frame = Frame::of(&Buffer::empty(area));
            assert!(!figures.paint(&mut frame, ms(0)), "no motion was asked for");
            let head = frame.cells().content.chunks(usize::from(columns)).next();
            let head: String = head
                .unwrap()
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect();
            assert!(
                head.contains(SIGN),
                "{columns} columns, {rows} rows: {head:?}"
            );
        }
    }
}
