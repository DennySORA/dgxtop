//! A chart of columns: the time of one beat or of two bars each, the latest
//! at the right edge. Columns take one color or that of their level, so a
//! busy stretch reads red at a glance (D-41), and can be divided among parts
//! stacked from the foot (D-64).

use dgxtop_core::view::Trend;
use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::color::{Ramp, Rgb};
use crate::scene::{Canvas, Curve, Pace, Plot};
use crate::theme::ThemePalette;

/// What stands in place of a chart that nothing is known of.
const NO_HISTORY: &str = "no trend data";

#[derive(Debug, Clone)]
pub(crate) struct Chart {
    pace: Pace,
    whole: Curve,
    color: Ramp,
    max: Option<f64>,
    /// What the columns fade toward below their top.
    ground: Option<Rgb>,
    parts: Vec<(Curve, Rgb)>,
    is_raised: bool,
    gap: Option<(&'static str, Color)>,
}

impl Chart {
    /// What `trend` holds, a column for each beat: it moves on with time.
    /// The columns take `color`, one for all or that of their level.
    pub(crate) fn new(trend: &Trend, color: impl Into<Ramp>) -> Self {
        let pace = Pace::Flowing {
            end_ns: trend.end_ns,
            step_ns: trend.step_ns,
        };
        Self::of(pace, trend.into(), color.into())
    }

    /// A bar for each half of a column; the last one came at `came_ns`,
    /// where more of them come.
    pub(crate) fn of_bars(
        bars: &[Option<f64>],
        came_ns: Option<u64>,
        color: impl Into<Ramp>,
    ) -> Self {
        let whole = Curve::of(bars.iter().copied());
        Self::of(Pace::Bars { came_ns }, whole, color.into())
    }

    const fn of(pace: Pace, whole: Curve, color: Ramp) -> Self {
        Self {
            pace,
            whole,
            color,
            max: None,
            ground: None,
            parts: Vec::new(),
            is_raised: false,
            gap: None,
        }
    }

    /// The value of a full column; without one the largest that shows.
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

    /// Parts of each value, stacked from the foot of the column in order in
    /// their colors, a part above zero at least an eighth while the column
    /// has room; together never more than the column, whose own color shows
    /// above them.
    pub(crate) fn parts(mut self, parts: Vec<(Curve, Rgb)>) -> Self {
        self.parts = parts;
        self
    }

    /// A column holding parts that ends below the top of its bottom row is
    /// drawn one row high instead, split in proportion between its parts and
    /// the rest of it, so however low the column, both colors show; a column
    /// of one color or reaching that row's top keeps its height (D-134).
    pub(crate) const fn raise_low_columns(mut self) -> Self {
        self.is_raised = true;
        self
    }

    /// Marks the columns nothing is known of with `glyph` at their foot.
    pub(crate) const fn mark_gaps(mut self, glyph: &'static str, color: Color) -> Self {
        self.gap = Some((glyph, color));
        self
    }

    /// The largest value that `width` columns show: the scale when none is
    /// fixed.
    pub(crate) fn peak(&self, width: u16) -> Option<f64> {
        self.whole.peak(self.pace, width)
    }

    pub(crate) fn draw(self, canvas: &mut Canvas<'_>, area: Rect) {
        let peak = || self.peak(area.width).filter(|peak| *peak > 0.0);
        let scale = self.max.or_else(peak).unwrap_or(1.0);
        let blank = canvas.blank(area);
        canvas.plot(Plot {
            area,
            pace: self.pace,
            whole: self.whole,
            color: self.color,
            ground: self.ground.filter(|_| self.parts.is_empty()),
            parts: self.parts,
            is_raised: self.is_raised,
            scale,
            gap: self.gap,
            blank,
        });
    }

    /// Draws it, or says that there is nothing to draw yet.
    pub(crate) fn draw_or_say(self, canvas: &mut Canvas<'_>, area: Rect, theme: &ThemePalette) {
        if self.peak(area.width).is_some() {
            self.draw(canvas, area);
        } else if !area.is_empty() && !canvas.is_printed() {
            let bottom = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            canvas.write(bottom, NO_HISTORY, theme.muted_style());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures::trend;
    use ratatui::buffer::Buffer;

    const RED: Rgb = Rgb(200, 0, 0);
    const BLUE: Rgb = Rgb(0, 0, 200);
    const GREEN: Rgb = Rgb(0, 200, 0);

    fn drawn(chart: Chart, width: u16, height: u16) -> Buffer {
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
        let halves = |value: f64| [Some(value); 2];
        let parts = parts.iter();
        let parts = parts.map(|(share, color)| (Curve::of(halves(*share)), *color));
        let chart = Chart::of_bars(&halves(whole), None, RED).max(Some(100.0));
        let mut chart = chart.parts(parts.collect());
        if raised {
            chart = chart.raise_low_columns();
        }
        drawn(chart, 1, height)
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
        let halves = [Some(0.0), None, Some(100.0), Some(50.0)].map(|value| [value; 2]);
        let chart = Chart::of_bars(&halves.concat(), None, RED).max(Some(100.0));
        assert_eq!(rows(&drawn(chart.clone(), 4, 1)), ["▁ ▆▃"]);
        assert_eq!(rows(&drawn(chart, 6, 1)), ["  ▁ ▆▃"], "newest right");
        let broken = [Some(1.0), Some(1.0), Some(f64::NAN), Some(f64::NAN)];
        let chart = Chart::of_bars(&broken, None, RED).max(Some(1.0));
        assert_eq!(rows(&drawn(chart, 2, 2)), ["▆ ", "█ "]);
    }

    #[test]
    fn the_peak_is_the_largest_visible_point() {
        let beats = trend([Some(9.0), Some(2.0), None, Some(5.0)]);
        let chart = Chart::new(&beats, RED);
        assert_eq!(chart.peak(4), Some(9.0));
        assert_eq!(chart.peak(1), Some(5.0), "older beats have passed");
        assert_eq!(Chart::new(&trend([None]), RED).peak(4), None);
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
        let chart = Chart::of_bars(&[Some(100.0); 2], None, RED).fading(Rgb(0, 0, 0));
        let buffer = drawn(chart, 1, 4);
        let reds: Vec<u8> = column(&buffer)
            .into_iter()
            .map(|(_, color, _)| Rgb::of(color, BLUE).0)
            .collect();
        assert!(reds.is_sorted_by(|above, below| above > below), "{reds:?}");
        assert_eq!(reds[0], 200);
    }
}
