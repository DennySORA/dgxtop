//! How many points and bars the terminal has room for.

use dgxtop_core::view::history_plot_columns;

/// Upper bound of copied trend points (`TrendBook` capacity bounds it too).
const MAX_TREND_POINTS: usize = 512;
const MIN_TREND_POINTS: usize = 16;
/// Trend points the overview GPUs share: eight GPUs still get 256 each.
const GPU_OVERVIEW_POINT_BUDGET: usize = 2048;

/// Sizes derived from the session's terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewportLayout {
    pub(crate) columns: u16,
    pub(crate) rows: u16,
}

impl ViewportLayout {
    pub(crate) const fn new((columns, rows): (u16, u16)) -> Self {
        Self { columns, rows }
    }

    /// Full-width charts (CPU trend, selected GPU, history).
    pub(crate) fn chart_points(self) -> usize {
        usize::from(self.columns).clamp(MIN_TREND_POINTS, MAX_TREND_POINTS)
    }

    /// Bars of a Process History chart (D-77): one a column of its plot,
    /// which is laid out like a history chart's.
    pub(crate) fn run_chart_bars(self) -> usize {
        usize::from(history_plot_columns(self.columns)).max(1)
    }

    /// Half-width charts (disk and network rates).
    pub(crate) fn half_chart_points(self) -> usize {
        (usize::from(self.columns) / 2).clamp(MIN_TREND_POINTS, MAX_TREND_POINTS)
    }

    /// Utilization chart of one of `gpu_count` overview GPUs: the width of
    /// the full-width panel, within the share of a point budget the GPUs
    /// split (D-43).
    pub(crate) fn gpu_summary_points(self, gpu_count: usize) -> usize {
        let share = GPU_OVERVIEW_POINT_BUDGET / gpu_count.max(1);
        usize::from(self.columns)
            .min(share)
            .clamp(MIN_TREND_POINTS, MAX_TREND_POINTS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_follow_the_width_of_the_terminal() {
        let wide = ViewportLayout::new((160, 50));
        assert_eq!(wide.chart_points(), 160);
        assert_eq!(wide.half_chart_points(), 80);
        // A GPU chart spans the full-width panel (D-43); the GPUs share a
        // point budget, so many GPUs do not multiply the projection.
        assert_eq!(wide.gpu_summary_points(2), 160);
        assert_eq!(ViewportLayout::new((213, 41)).gpu_summary_points(2), 213);
        assert_eq!(ViewportLayout::new((300, 50)).gpu_summary_points(8), 256);
        assert_eq!(ViewportLayout::new((300, 50)).gpu_summary_points(64), 32);
        assert_eq!(
            ViewportLayout::new((u16::MAX, 10)).gpu_summary_points(1),
            512
        );
        assert_eq!(ViewportLayout::new((20, 5)).gpu_summary_points(0), 20);
        assert_eq!(ViewportLayout::new((10, 5)).gpu_summary_points(1), 16);
        assert_eq!(ViewportLayout::new((20, 5)).chart_points(), 20);
        assert_eq!(ViewportLayout::new((10, 5)).chart_points(), 16);
        assert_eq!(ViewportLayout::new((u16::MAX, 10)).chart_points(), 512);
    }
}
