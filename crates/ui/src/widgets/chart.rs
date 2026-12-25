//! A chart of block columns: one column a sample, the newest at the right
//! edge. A missing sample leaves its column blank, a real zero shows the
//! lowest block, so the two never look alike. Columns take one color or
//! that of their level, so a busy stretch reads red at a glance (D-41), and
//! can be divided among parts stacked from the foot (D-64).

use ratatui::layout::Rect;

use crate::color::Rgb;
use crate::num::mark;
use crate::scene::{Canvas, Mark, Paint};
use crate::theme::{LevelScale, ThemePalette};

/// Eighths of one row, and how many of them stay empty above a column of
/// full scale.
const ROW: u16 = 8;
const HEADROOM: u16 = 2;

/// What stands in place of a chart without a point.
const NO_HISTORY: &str = "no trend data";

/// A part of every point, aligned with the points at the newest end, and
/// its color.
pub(crate) type Part<'a> = (&'a [Option<f64>], Rgb);

/// How a column gets its color.
#[derive(Debug, Clone, Copy)]
enum Fill<'a> {
    /// The same for all.
    One(Rgb),
    /// By where its value sits on the scale, or on the chart's own.
    Level(&'a ThemePalette, Option<LevelScale>),
}

#[derive(Debug, Clone)]
pub(crate) struct Chart<'a> {
    points: &'a [Option<f64>],
    max: Option<f64>,
    fill: Fill<'a>,
    /// What the columns fade toward below their top.
    ground: Option<Rgb>,
    parts: Vec<Part<'a>>,
    raise_low_columns: bool,
}

impl<'a> Chart<'a> {
    /// Columns of one `color`.
    pub(crate) const fn new(points: &'a [Option<f64>], color: Rgb) -> Self {
        Self::filled(points, Fill::One(color))
    }

    /// Columns in the color of their level: their share of the chart's
    /// scale, or where they sit on `levels`, as a temperature stays green up
    /// to 50 °C (D-126).
    pub(crate) const fn of_levels(
        points: &'a [Option<f64>],
        levels: Option<LevelScale>,
        theme: &'a ThemePalette,
    ) -> Self {
        Self::filled(points, Fill::Level(theme, levels))
    }

    const fn filled(points: &'a [Option<f64>], fill: Fill<'a>) -> Self {
        Self {
            points,
            max: None,
            fill,
            ground: None,
            parts: Vec::new(),
            raise_low_columns: false,
        }
    }

    /// The value of a full column; without one the largest visible point.
    pub(crate) fn max(mut self, max: Option<f64>) -> Self {
        self.max = max.filter(|value| value.is_finite() && *value > 0.0);
        self
    }

    /// Fades the columns toward `ground` below their top. A chart with parts
    /// does not: they tell their own colors apart.
    pub(crate) const fn fading(mut self, ground: Rgb) -> Self {
        self.ground = Some(ground);
        self
    }

    /// Parts of each point, stacked from the foot of the column in order in
    /// their colors, a part above zero at least an eighth while the column
    /// has room; together never more than the column, whose own color shows
    /// above them.
    pub(crate) fn parts(mut self, parts: Vec<Part<'a>>) -> Self {
        self.parts = parts;
        self
    }

    /// A column holding parts that ends below the top of its bottom row is
    /// drawn one row high instead, split in proportion between its parts and
    /// the rest of it, so however low the column, both colors show; a column
    /// of one color or reaching that row's top keeps its height (D-134).
    pub(crate) const fn raise_low_columns(mut self) -> Self {
        self.raise_low_columns = true;
        self
    }

    /// The largest visible point in `width` columns: the scale when none is
    /// fixed.
    pub(crate) fn peak(&self, width: u16) -> Option<f64> {
        visible(self.points, width)
            .iter()
            .flatten()
            .copied()
            .filter(|value| value.is_finite())
            .reduce(f64::max)
    }

    pub(crate) fn draw(&self, canvas: &mut Canvas<'_>, area: Rect) {
        if area.is_empty() {
            return;
        }
        let scale = self
            .max
            .or_else(|| self.peak(area.width).filter(|peak| *peak > 0.0))
            .unwrap_or(1.0);
        let columns = Columns {
            rows: area.height,
            full: f64::from((area.height * ROW).saturating_sub(HEADROOM).max(1)),
            scale,
        };
        let layers = self.parts.len() + 1;
        let points = visible(self.points, area.width);
        let mut marks = Vec::with_capacity(usize::from(area.width) * layers);
        let missing = usize::from(area.width) - points.len();
        marks.resize(missing * layers, Mark::default());
        for (index, point) in points.iter().enumerate() {
            let from_end = points.len() - index;
            match point.filter(|value| value.is_finite()) {
                Some(value) => self.push_column(value, from_end, &columns, &mut marks),
                None => marks.resize(marks.len() + layers, Mark::default()),
            }
        }
        let ground = self.ground.filter(|_| self.parts.is_empty());
        canvas.part(area, Paint::Chart { layers, ground }, marks);
    }

    /// Draws it, or says that there is no point to draw yet.
    pub(crate) fn draw_or_say(&self, canvas: &mut Canvas<'_>, area: Rect, theme: &ThemePalette) {
        if self.peak(area.width).is_some() {
            self.draw(canvas, area);
        } else if !area.is_empty() {
            let bottom = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            canvas.write(bottom, NO_HISTORY, theme.muted_style());
        }
    }

    /// Adds the marks of the column of `value`, `from_end` points before the
    /// newest end: one for each part, then its top.
    fn push_column(&self, value: f64, from_end: usize, columns: &Columns, marks: &mut Vec<Mark>) {
        let first = marks.len();
        let rest = self.color_of(value, columns.scale);
        let shares: Vec<f64> = self
            .parts
            .iter()
            .map(|(part, _)| aligned(part, from_end))
            .collect();
        // A real zero still shows an eighth.
        let whole = columns.eighths(value).max(1.0);
        let mut stacked = 0.0;
        let mut end = 0.0_f32;
        for (share, (_, color)) in shares.iter().zip(&self.parts) {
            if *share > 0.0 {
                stacked = (stacked + share).min(value);
                end = columns.eighths(stacked).max(end + 1.0).min(whole);
            }
            marks.push(Mark { end, color: *color });
        }
        marks.push(Mark {
            end: whole,
            color: rest,
        });
        let row = f32::from(ROW);
        if self.raise_low_columns && columns.rows > 1 && whole < row && value > 0.0 {
            let column = marks.get_mut(first..).unwrap_or_default();
            raise(column, &shares, value);
        }
    }

    fn color_of(&self, value: f64, scale: f64) -> Rgb {
        match self.fill {
            Fill::One(color) => color,
            Fill::Level(theme, levels) => {
                theme.level(levels.map_or(value / scale, |levels| levels.level(value)))
            }
        }
    }
}

/// The room of a chart's columns and the value that fills it.
#[derive(Debug)]
struct Columns {
    rows: u16,
    /// Eighths of a full column.
    full: f64,
    scale: f64,
}

impl Columns {
    /// Whole eighths of a column of `value`.
    fn eighths(&self, value: f64) -> f32 {
        mark(((value / self.scale).clamp(0.0, 1.0) * self.full).round())
    }
}

/// Draws a low `column` one row high (D-134): the parts together below, in
/// the color of the one holding most, and the rest of the column behind
/// them; where the parts fill it, the first below and the others behind it.
/// Both in proportion, each at least an eighth. A column of one color stays
/// as it is.
fn raise(column: &mut [Mark], shares: &[f64], value: f64) {
    let holding = |from: usize| {
        (from..shares.len())
            .filter(|index| shares[*index] > 0.0)
            .rev()
            .max_by(|left, right| shares[*left].total_cmp(&shares[*right]))
    };
    let together = shares.iter().sum::<f64>().min(value);
    let Some(first) = shares.iter().position(|share| *share > 0.0) else {
        return;
    };
    let (below, behind) = if together < value {
        (holding(0), Some((together, shares.len())))
    } else {
        (
            Some(first),
            holding(first + 1).map(|index| (shares[first], index)),
        )
    };
    let (Some(below), Some((share, behind))) = (below, behind) else {
        return;
    };
    let row = f32::from(ROW);
    let split = mark((f64::from(ROW) * share / value).round()).clamp(1.0, row - 1.0);
    for (index, layer) in column.iter_mut().enumerate() {
        layer.end = if index < below {
            0.0
        } else if index < behind {
            split
        } else {
            row
        };
    }
}

/// The newest `width` items of `items`.
fn visible<T>(items: &[T], width: u16) -> &[T] {
    let skip = items.len().saturating_sub(usize::from(width));
    items.get(skip..).unwrap_or_default()
}

/// The point of `part` `from_end` points before its newest end; 0 where it
/// has none.
fn aligned(part: &[Option<f64>], from_end: usize) -> f64 {
    part.len()
        .checked_sub(from_end)
        .and_then(|position| part.get(position).copied().flatten())
        .filter(|share| share.is_finite())
        .map_or(0.0, |share| share.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::saturate_u16 as cells;
    use crate::stage::at_rest;
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;

    const RED: Rgb = Rgb(200, 0, 0);
    const BLUE: Rgb = Rgb(0, 0, 200);
    const GREEN: Rgb = Rgb(0, 200, 0);

    fn drawn(chart: &Chart<'_>, width: u16, height: u16) -> Buffer {
        at_rest(Rect::new(0, 0, width, height), |canvas| {
            chart.draw(canvas, canvas.area());
        })
        .cells
    }

    fn rows(buffer: &Buffer) -> Vec<String> {
        buffer
            .content
            .chunks(usize::from(buffer.area.width))
            .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
            .collect()
    }

    /// Each row of a one-column chart, top first: glyph, color, backdrop.
    fn column(buffer: &Buffer) -> Vec<(&str, Color, Color)> {
        buffer
            .content
            .iter()
            .map(|cell| (cell.symbol(), cell.fg, cell.bg))
            .collect()
    }

    /// One column of `whole` on a scale of 100 with `parts` at its foot.
    fn stacked(height: u16, whole: f64, parts: &[(f64, Rgb)], raised: bool) -> Buffer {
        let points: Vec<[Option<f64>; 1]> = parts.iter().map(|(share, _)| [Some(*share)]).collect();
        let parts = points
            .iter()
            .zip(parts)
            .map(|(point, (_, color))| (point.as_slice(), *color))
            .collect();
        let whole = [Some(whole)];
        let mut chart = Chart::new(&whole, RED).max(Some(100.0)).parts(parts);
        if raised {
            chart = chart.raise_low_columns();
        }
        drawn(&chart, 1, height)
    }

    fn on(glyph: &'static str, color: Rgb, behind: Option<Rgb>) -> (&'static str, Color, Color) {
        (
            glyph,
            color.into(),
            behind.map_or(Color::Reset, Color::from),
        )
    }

    const BLANK: (&str, Color, Color) = (" ", Color::Reset, Color::Reset);

    #[test]
    fn a_gap_is_blank_and_a_zero_is_the_lowest_block() {
        let points = [Some(0.0), None, Some(100.0), Some(50.0)];
        let chart = Chart::new(&points, RED).max(Some(100.0));
        assert_eq!(rows(&drawn(&chart, 4, 1)), ["▁ ▆▃"]);
        assert_eq!(rows(&drawn(&chart, 6, 1)), ["  ▁ ▆▃"], "newest right");
        let broken = [Some(1.0), Some(f64::NAN)];
        let chart = Chart::new(&broken, RED).max(Some(1.0));
        assert_eq!(rows(&drawn(&chart, cells(2), 2)), ["▆ ", "█ "]);
    }

    #[test]
    fn the_peak_is_the_largest_visible_point() {
        let points = [Some(9.0), Some(2.0), None, Some(5.0)];
        let chart = Chart::new(&points, RED);
        assert_eq!(chart.peak(4), Some(9.0));
        assert_eq!(chart.peak(2), Some(5.0), "older points scrolled out");
        assert_eq!(Chart::new(&[None], RED).peak(4), None);
    }

    /// Parts stack in order from the foot, a cell holding two of them where
    /// one ends inside it; the rest of the column shows above them.
    #[test]
    fn parts_stack_under_the_rest_of_the_column() {
        // Three rows, 22 eighths: blue to 6, green to 17, red to 22.
        assert_eq!(
            column(&stacked(3, 100.0, &[(25.0, BLUE), (50.0, GREEN)], false)),
            [
                on("▆", RED, None),
                on("█", GREEN, None),
                on("▆", BLUE, Some(GREEN))
            ]
        );
        // However small, a part keeps an eighth; one above its column (read
        // at another instant) is cut to it; one of zero draws nothing.
        assert_eq!(
            column(&stacked(3, 100.0, &[(0.1, BLUE)], false))[2],
            on("▁", BLUE, Some(RED))
        );
        assert_eq!(
            column(&stacked(2, 20.0, &[(90.0, BLUE)], false))[1],
            on("▃", BLUE, None)
        );
        assert_eq!(
            column(&stacked(1, 60.0, &[(0.0, BLUE)], false))[0].1,
            Color::from(RED)
        );
    }

    /// A column inside its bottom cell has one color there: the widest
    /// part's, so a GPU process never vanishes from a short chart. A taller
    /// one keeps its own color where it ends (D-69).
    #[test]
    fn a_column_within_one_cell_shows_its_widest_part() {
        let foot = |whole: f64, parts: &[(f64, Rgb)]| {
            let buffer = stacked(3, whole, parts, false);
            let cell = &buffer[(0, 2)];
            (cell.symbol().to_owned(), cell.fg)
        };
        assert_eq!(foot(15.9, &[(10.0, BLUE)]), ("▃".to_owned(), BLUE.into()));
        assert_eq!(foot(15.9, &[(4.0, BLUE)]), ("▃".to_owned(), BLUE.into()));
        assert_eq!(
            foot(20.0, &[(3.0, BLUE), (9.0, GREEN)]),
            ("▄".to_owned(), GREEN.into())
        );
        let tall = stacked(2, 80.0, &[(70.0, BLUE)], false);
        assert_eq!(column(&tall), [on("▃", RED, None), on("█", BLUE, None)]);
    }

    /// Raised, as the Overview's memory chart is (D-134), a low column
    /// holding parts is a row high and split in proportion; one of a single
    /// color, or reaching past its bottom row, keeps its height.
    #[test]
    fn a_low_column_is_raised_to_a_row_and_split() {
        for (whole, parts, foot) in [
            (20.2, vec![(9.9, BLUE)], on("▄", BLUE, Some(RED))),
            (20.2, vec![(0.1, BLUE)], on("▁", BLUE, Some(RED))),
            (
                20.0,
                vec![(3.0, BLUE), (9.0, GREEN)],
                on("▅", GREEN, Some(RED)),
            ),
            (
                20.0,
                vec![(5.0, BLUE), (15.0, GREEN)],
                on("▂", BLUE, Some(GREEN)),
            ),
            (20.2, vec![(20.2, BLUE)], on("▄", BLUE, None)),
        ] {
            let buffer = stacked(3, whole, &parts, true);
            assert_eq!(column(&buffer), [BLANK, BLANK, foot], "{whole} {parts:?}");
        }
        let tall = stacked(3, 80.0, &[(70.0, BLUE)], true);
        assert_eq!(column(&tall)[0], on("▂", RED, None));
        assert_eq!(column(&tall)[2], on("█", BLUE, None));
    }

    /// A lit chart is brightest at the top of each column.
    #[test]
    fn a_fading_column_grows_dimmer_toward_its_foot() {
        let points = [Some(100.0)];
        let chart = Chart::new(&points, RED).fading(Rgb(0, 0, 0));
        let buffer = drawn(&chart, 1, 4);
        let reds: Vec<u8> = column(&buffer)
            .into_iter()
            .map(|(_, color, _)| Rgb::of(color, BLUE).0)
            .collect();
        assert!(reds.is_sorted_by(|above, below| above > below), "{reds:?}");
        assert_eq!(reds[0], 200);
    }
}
