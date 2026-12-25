//! Bars one row high: a gauge filled to its level, and one whole divided
//! among shares.

use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::color::Rgb;
use crate::num::{mark, scaled_round};
use crate::scene::{Canvas, Mark, Paint};
use crate::theme::ThemePalette;

/// What a bar shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fill {
    /// No value: dots instead of an empty bar.
    Unknown,
    /// A value's share of the whole, 0 to 1, in the color of its `level`.
    UpTo { share: f64, level: f64 },
    /// The whole divided among shares.
    Shares(Vec<Segment>),
}

impl Fill {
    /// Up to `ratio`, colored by `level` or, without one, by itself.
    pub(crate) fn up_to(ratio: Option<f64>, level: Option<f64>) -> Self {
        let ratio = ratio.filter(|ratio| ratio.is_finite());
        ratio.map_or(Self::Unknown, |ratio| Self::UpTo {
            share: ratio.clamp(0.0, 1.0),
            level: level.unwrap_or(ratio),
        })
    }
}

/// Draws a bar across `row`: what `fill` leaves of it is a dim track.
pub(crate) fn draw_bar(canvas: &mut Canvas<'_>, row: Rect, fill: &Fill, theme: &ThemePalette) {
    let row = Rect {
        height: row.height.min(1),
        ..row
    };
    let paint = |lit| Paint::Bar {
        track: theme.track,
        lit,
    };
    match fill {
        Fill::Unknown => {
            let dots = "·".repeat(usize::from(row.width));
            canvas.write(row, &dots, theme.muted_style());
        }
        Fill::UpTo { share, level } => {
            let filled = Mark {
                end: mark(share * f64::from(row.width)),
                color: theme.level(*level),
            };
            canvas.part(row, paint(true), [filled]);
        }
        Fill::Shares(segments) => {
            let mut end = 0;
            let widths = share_widths(segments, row.width);
            let marks = segments.iter().zip(widths).map(|(segment, width)| {
                end += width;
                Mark {
                    end: f32::from(end),
                    color: Rgb::of(segment.color, theme.track),
                }
            });
            canvas.part(row, paint(false), marks);
        }
    }
}

/// A colored share of a whole bar. One above zero keeps at least one cell,
/// however small (D-133), and together they never overrun the bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Segment {
    /// 0 to 1; anything else counts as the nearest, not a number as 0.
    pub fraction: f64,
    pub color: Color,
}

/// The cells of each segment within `width`: their edges come from the
/// cumulative shares, then a share above zero that rounded to no cell takes
/// one from the widest segment, or from the track while none has one to
/// spare.
fn share_widths(segments: &[Segment], width: u16) -> Vec<u16> {
    let mut total = 0.0;
    let mut start = 0;
    let mut widths: Vec<u16> = segments
        .iter()
        .map(|segment| {
            total = (total + share(segment)).min(1.0);
            let end = scaled_round(total * f64::from(width), width);
            let cells = end.saturating_sub(start);
            start = start.max(end);
            cells
        })
        .collect();
    for index in 0..widths.len() {
        if widths[index] > 0 || share(&segments[index]) <= 0.0 {
            continue;
        }
        if let Some(widest) = widest_to_spare(&widths) {
            widths[widest] -= 1;
            widths[index] = 1;
        } else if widths.iter().sum::<u16>() < width {
            widths[index] = 1;
        }
    }
    widths
}

const fn share(segment: &Segment) -> f64 {
    if segment.fraction.is_finite() {
        segment.fraction.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The widest segment with more than one cell, the first of a tie.
fn widest_to_spare(widths: &[u16]) -> Option<usize> {
    widths
        .iter()
        .enumerate()
        .filter(|(_, width)| **width > 1)
        .rev()
        .max_by_key(|(_, width)| **width)
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::BAR;
    use crate::stage::at_rest;
    use ratatui::buffer::Buffer;

    fn bar(fill: &Fill, width: u16) -> Buffer {
        at_rest(Rect::new(0, 0, width, 1), |canvas| {
            draw_bar(canvas, canvas.area(), fill, ThemePalette::dark());
        })
        .cells
    }

    fn text(buffer: &Buffer) -> String {
        buffer
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect()
    }

    fn colors(buffer: &Buffer) -> Vec<Color> {
        buffer.content.iter().map(|cell| cell.fg).collect()
    }

    #[test]
    fn a_bar_fills_its_share_of_the_track() {
        let track = Color::from(ThemePalette::dark().track);
        let half = colors(&bar(&Fill::up_to(Some(0.5), None), 10));
        assert!(half[..5].iter().all(|color| *color != track));
        assert!(half[5..].iter().all(|color| *color == track));
        // A value between two cells colors a share of the one it ends in.
        let ends = colors(&bar(&Fill::up_to(Some(0.55), None), 10));
        assert!(ends[5] != track && ends[5] != ends[4] && ends[6] == track);
        let full = bar(&Fill::up_to(Some(2.0), None), 4);
        assert_eq!(text(&full), BAR.repeat(4));
        assert!(!colors(&full).contains(&track));
    }

    #[test]
    fn a_missing_or_corrupt_value_has_dots_for_a_bar() {
        assert_eq!(text(&bar(&Fill::up_to(None, Some(0.4)), 8)), "········");
        assert_eq!(text(&bar(&Fill::up_to(Some(f64::NAN), None), 2)), "··");
    }

    const MAGENTA: Color = Color::Rgb(200, 0, 200);
    const BLUE: Color = Color::Rgb(0, 0, 200);
    const GREEN: Color = Color::Rgb(0, 200, 0);

    /// How many cells each color takes, from the left; the track last.
    fn shares(segments: &[(f64, Color)], width: u16) -> Vec<(Color, usize)> {
        let segments = segments.iter();
        let segments = segments.map(|&(fraction, color)| Segment { fraction, color });
        let buffer = bar(&Fill::Shares(segments.collect()), width);
        assert_eq!(text(&buffer), BAR.repeat(usize::from(width)));
        colors(&buffer)
            .chunk_by(|left, right| left == right)
            .map(|cells| (cells[0], cells.len()))
            .collect()
    }

    /// However small, a share above zero keeps one cell: taken from the
    /// widest segment, so the bar's length holds, or from the track when no
    /// segment has a cell to spare. Shares over the whole never overrun it.
    #[test]
    fn shares_keep_their_order_and_every_one_shows() {
        let track = Color::from(ThemePalette::dark().track);
        for (segments, width, expected) in [
            (
                vec![(0.25, MAGENTA), (0.5, BLUE)],
                8,
                vec![(MAGENTA, 2), (BLUE, 4), (track, 2)],
            ),
            (
                vec![(0.62, MAGENTA), (0.02, BLUE), (0.3, GREEN)],
                10,
                vec![(MAGENTA, 5), (BLUE, 1), (GREEN, 3), (track, 1)],
            ),
            (
                vec![(0.04, MAGENTA), (0.04, BLUE)],
                10,
                vec![(MAGENTA, 1), (BLUE, 1), (track, 8)],
            ),
            (
                vec![(0.98, MAGENTA), (0.02, BLUE)],
                2,
                vec![(MAGENTA, 1), (BLUE, 1)],
            ),
            (
                vec![
                    (0.7, MAGENTA),
                    (0.7, BLUE),
                    (f64::NAN, GREEN),
                    (-1.0, GREEN),
                ],
                10,
                vec![(MAGENTA, 7), (BLUE, 3)],
            ),
        ] {
            assert_eq!(shares(&segments, width), expected, "{segments:?}");
        }
    }
}
