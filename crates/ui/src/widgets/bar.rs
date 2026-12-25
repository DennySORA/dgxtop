//! Bars one row high: a gauge filled to its level, and one whole divided
//! among shares.

use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::color::Rgb;
use crate::format::{NOT_AVAILABLE, display_width, truncate_to_width};
use crate::num::{mark, saturate_u16, scaled_round};
use crate::scene::{Canvas, Mark, Paint};
use crate::theme::ThemePalette;

/// A bar with its label beside it (`▆▆▆▆▆▆▆▆▆▆ 45.3%`), in the color of its
/// level over a dim track. A missing value draws a dotted track and `n/a`
/// (or the caller's words) instead of an empty bar.
#[derive(Debug, Clone)]
pub(crate) struct Gauge<'a> {
    ratio: Option<f64>,
    /// Where the value sits on the level colors, when that is not its fill.
    level: Option<f64>,
    label: &'a str,
    theme: &'a ThemePalette,
}

impl<'a> Gauge<'a> {
    /// `ratio` is the fill, 0 to 1; `None` means the value is missing.
    pub(crate) const fn new(ratio: Option<f64>, label: &'a str, theme: &'a ThemePalette) -> Self {
        Self {
            ratio,
            level: None,
            label,
            theme,
        }
    }

    /// Colors the fill by `level` rather than by its share of the bar: a
    /// temperature stays green up to 50 °C (D-126).
    pub(crate) const fn level(mut self, level: Option<f64>) -> Self {
        self.level = level;
        self
    }

    pub(crate) fn draw(self, canvas: &mut Canvas<'_>, area: Rect) {
        if area.is_empty() {
            return;
        }
        let ratio = self.ratio.filter(|ratio| ratio.is_finite());
        let label = if self.ratio.is_none() && self.label.is_empty() {
            NOT_AVAILABLE
        } else {
            self.label
        };
        let label_width = saturate_u16(display_width(label));
        let taken = label_width.saturating_add(u16::from(label_width > 0));
        let bar = Rect {
            width: area.width.saturating_sub(taken),
            height: 1,
            ..area
        };
        self.draw_bar(canvas, bar, ratio);
        let label_x = bar.right() + u16::from(bar.width > 0 && label_width > 0);
        let style = if ratio.is_some() {
            self.theme.text_style()
        } else {
            self.theme.muted_style()
        };
        let room = usize::from(area.right().saturating_sub(label_x));
        canvas
            .buffer_mut()
            .set_string(label_x, area.y, truncate_to_width(label, room), style);
    }

    fn draw_bar(&self, canvas: &mut Canvas<'_>, bar: Rect, ratio: Option<f64>) {
        let Some(ratio) = ratio else {
            let dots = "·".repeat(usize::from(bar.width));
            canvas
                .buffer_mut()
                .set_string(bar.x, bar.y, dots, self.theme.muted_style());
            return;
        };
        let fill = ratio.clamp(0.0, 1.0);
        canvas.part(
            bar,
            Paint::Bar {
                track: self.theme.track,
                lit: true,
            },
            [Mark {
                end: mark(fill * f64::from(bar.width)),
                color: self.theme.level(self.level.unwrap_or(fill)),
            }],
        );
    }
}

/// A colored share of a whole bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Segment {
    /// 0 to 1; anything else counts as the nearest, not a number as 0.
    pub fraction: f64,
    pub color: Color,
}

/// Draws `segments` side by side from the left of the row `area`, what they
/// leave as the track. A share above zero keeps at least one cell, however
/// small (D-133), and together they never overrun the bar.
pub(crate) fn draw_shares(
    canvas: &mut Canvas<'_>,
    area: Rect,
    segments: &[Segment],
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let mut end = 0;
    let marks = segments
        .iter()
        .zip(share_widths(segments, area.width))
        .map(|(segment, width)| {
            end += width;
            Mark {
                end: f32::from(end),
                color: Rgb::of(segment.color, theme.track),
            }
        });
    canvas.part(
        Rect { height: 1, ..area },
        Paint::Bar {
            track: theme.track,
            lit: false,
        },
        marks,
    );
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

    fn gauge(ratio: Option<f64>, label: &str, width: u16) -> Buffer {
        let theme = ThemePalette::dark();
        at_rest(Rect::new(0, 0, width, 1), |canvas| {
            Gauge::new(ratio, label, theme).draw(canvas, canvas.area());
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
    fn a_gauge_fills_its_share_of_the_track_beside_its_label() {
        let theme = ThemePalette::dark();
        let half = gauge(Some(0.5), "50.0%", 16);
        assert_eq!(text(&half), "▆▆▆▆▆▆▆▆▆▆ 50.0%");
        let track = Color::from(theme.track);
        let bar = &colors(&half)[..10];
        assert!(bar[..5].iter().all(|color| *color != track));
        assert!(bar[5..].iter().all(|color| *color == track));
        // A value between two cells colors a share of the one it ends in.
        let ends = colors(&gauge(Some(0.55), "50.0%", 16));
        assert!(ends[5] != track && ends[5] != ends[4] && ends[6] == track);
    }

    #[test]
    fn a_missing_value_is_said_so_and_a_corrupt_one_is_harmless() {
        assert_eq!(text(&gauge(None, "", 12)), "········ n/a");
        assert_eq!(text(&gauge(Some(f64::NAN), "unsupported", 2)), "u…");
        let full = gauge(Some(2.0), "", 4);
        assert_eq!(text(&full), BAR.repeat(4));
        assert!(!colors(&full).contains(&Color::from(ThemePalette::dark().track)));
    }

    const MAGENTA: Color = Color::Rgb(200, 0, 200);
    const BLUE: Color = Color::Rgb(0, 0, 200);
    const GREEN: Color = Color::Rgb(0, 200, 0);

    /// How many cells each color takes, from the left; the track last.
    fn shares(segments: &[(f64, Color)], width: u16) -> Vec<(Color, usize)> {
        let theme = ThemePalette::dark();
        let segments: Vec<Segment> = segments
            .iter()
            .map(|&(fraction, color)| Segment { fraction, color })
            .collect();
        let buffer = at_rest(Rect::new(0, 0, width, 1), |canvas| {
            draw_shares(canvas, canvas.area(), &segments, theme);
        })
        .cells;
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
