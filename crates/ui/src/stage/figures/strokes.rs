//! The digits as strokes of a pen.
//!
//! Every digit is one line without lifting the pen, kept as the same number
//! of points at equal distances. So any digit can turn into any other: each
//! point moves from its place in the one to its place in the other.

use std::sync::LazyLock;

/// Points of a stroke.
const POINTS: usize = 40;
/// Straight pieces an arc or a curve is built from.
const PIECES: u16 = 40;
/// A digit's width as a share of its height.
pub(super) const ASPECT: f32 = 0.6;

/// A place in a digit: 0 to 1 from its left and from its top.
pub(super) type Point = (f32, f32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stroke(pub [Point; POINTS]);

impl Stroke {
    /// Everything in one point: where a digit comes from and goes to.
    pub(super) const SEED: Self = Self([(0.5, 0.5); POINTS]);

    /// The stroke of `digit`; a point for anything else.
    pub(super) fn of(digit: char) -> Self {
        static DIGITS: LazyLock<[Stroke; 10]> = LazyLock::new(digits);
        digit
            .to_digit(10)
            .and_then(|digit| DIGITS.get(usize::try_from(digit).ok()?))
            .copied()
            .unwrap_or(Self::SEED)
    }

    /// `at` (0 to 1) of the way to `other`.
    pub(super) fn toward(&self, other: &Self, at: f32) -> Self {
        let mut points = self.0;
        for (point, to) in points.iter_mut().zip(other.0) {
            point.0 += (to.0 - point.0) * at;
            point.1 += (to.1 - point.1) * at;
        }
        Self(points)
    }
}

fn digits() -> [Stroke; 10] {
    let six = Path::from((0.8, 0.0)).curve((0.1, 0.16), (0.0, 0.655)).arc(
        (0.5, 0.675),
        (0.5, 0.325),
        (180.0, -180.0),
    );
    let nine = Path(six.0.iter().map(|(x, y)| (1.0 - x, 1.0 - y)).collect());
    [
        Path::from((0.5, 0.0))
            .arc((0.5, 0.34), (0.5, 0.34), (-90.0, 0.0))
            .arc((0.5, 0.66), (0.5, 0.34), (0.0, 180.0))
            .arc((0.5, 0.34), (0.5, 0.34), (180.0, 270.0)),
        Path::from((0.12, 0.2)).line((0.56, 0.0)).line((0.56, 1.0)),
        Path::from((0.03, 0.24))
            .arc((0.49, 0.3), (0.47, 0.3), (192.0, 392.0))
            .line((0.02, 1.0))
            .line((1.0, 1.0)),
        Path::from((0.06, 0.15))
            .arc((0.46, 0.235), (0.43, 0.235), (200.0, 450.0))
            .arc((0.46, 0.735), (0.52, 0.265), (270.0, 520.0)),
        Path::from((0.74, 1.0))
            .line((0.74, 0.0))
            .line((0.0, 0.7))
            .line((1.0, 0.7)),
        Path::from((0.92, 0.0))
            .line((0.17, 0.0))
            .line((0.09, 0.45))
            .arc((0.46, 0.68), (0.52, 0.32), (222.0, 512.0)),
        six,
        Path::from((0.0, 0.0)).line((1.0, 0.0)).line((0.36, 1.0)),
        Path::from((0.5, 0.47))
            .arc((0.5, 0.235), (0.42, 0.235), (90.0, 450.0))
            .arc((0.5, 0.735), (0.5, 0.265), (270.0, 630.0)),
        nine,
    ]
    .map(|path| path.stroke())
}

/// A line the pen draws.
#[derive(Debug, Clone)]
struct Path(Vec<Point>);

impl Path {
    fn from(start: Point) -> Self {
        Self(vec![start])
    }

    fn line(mut self, to: Point) -> Self {
        self.0.push(to);
        self
    }

    /// Bends toward `control` on its way.
    fn curve(mut self, control: Point, to: Point) -> Self {
        let from = self.0.last().copied().unwrap_or(control);
        let bend = |from: f32, control: f32, to: f32, at: f32| {
            let left = 1.0 - at;
            left * left * from + 2.0 * at * left * control + at * at * to
        };
        for piece in 1..=PIECES {
            let at = f32::from(piece) / f32::from(PIECES);
            self.0.push((
                bend(from.0, control.0, to.0, at),
                bend(from.1, control.1, to.1, at),
            ));
        }
        self
    }

    /// Goes along an ellipse between two angles, in degrees: 0 is its right
    /// end, 90 its foot.
    fn arc(mut self, center: Point, radius: Point, (from, to): (f32, f32)) -> Self {
        for piece in 0..=PIECES {
            let at = f32::from(piece) / f32::from(PIECES);
            let angle = (from + (to - from) * at).to_radians();
            self.0.push((
                center.0 + radius.0 * angle.cos(),
                center.1 + radius.1 * angle.sin(),
            ));
        }
        self
    }

    /// The path as points at equal distances.
    fn stroke(&self) -> Stroke {
        let long = |(from, to): (Point, Point)| {
            let (across, down) = ((to.0 - from.0) * ASPECT, to.1 - from.1);
            (across * across + down * down).sqrt()
        };
        let pieces: Vec<(Point, Point)> = self
            .0
            .iter()
            .copied()
            .zip(self.0.iter().copied().skip(1))
            .collect();
        let whole: f32 = pieces.iter().copied().map(long).sum();
        let mut stroke = Stroke::SEED;
        let mut passed = 0.0;
        let mut rest = pieces.iter().copied().peekable();
        let steps = f32::from(u16::try_from(POINTS - 1).unwrap_or(u16::MAX));
        for (index, point) in (0_u16..).zip(&mut stroke.0) {
            let wanted = whole * f32::from(index) / steps;
            while let Some(piece) = rest.peek().copied() {
                let length = long(piece);
                let into = wanted - passed;
                let (from, to) = piece;
                if into <= length {
                    let at = if length > 0.0 { into / length } else { 0.0 };
                    *point = (from.0 + (to.0 - from.0) * at, from.1 + (to.1 - from.1) * at);
                    break;
                }
                // The end of the last piece is the end of the stroke.
                *point = to;
                passed += length;
                rest.next();
            }
            if rest.peek().is_none()
                && let Some((_, end)) = pieces.last()
            {
                *point = *end;
            }
        }
        stroke
    }
}
