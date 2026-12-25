//! The charts the screen draws from the Overview History: on the history
//! view a bar of the chosen size for each column of a plot, on the GPU view
//! the days of power its power bars scale to.
//!
//! The presentation picks the series ([`HistoryChartSpec`]) of each frame;
//! [`HistoryService::view`] reads their bars from the history's memory.
//! Every chart draws the same bars, aligned to the local clock and ending
//! with the one being filled now. A time without data has no point: a gap,
//! never a zero.

use std::collections::BTreeSet;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::{EntityId, MetricKey};
use dgxtop_core::metric::{CanonicalUnit, descriptor};
use dgxtop_core::overview_history::{OverviewBucket, SeriesInEveryBoot};
use dgxtop_core::ports::{OverviewReader, ProcessHistoryReader};
use dgxtop_core::tiers::{BarSize, Tier};
use dgxtop_core::view::{
    DiskHistory, HistoryChartKind, HistoryChartView, HistoryPart, HistoryPointView, HistoryView,
    SessionState, history_plot_columns,
};

/// Bars drawn are read again once they are this old: the bar being filled
/// moves slowly.
const REFRESH_NS: u64 = 5_000_000_000;
/// Charts a view draws at most: the host's fifteen and six for each of
/// eight GPUs.
pub(crate) const MAX_CHARTS: usize = 63;
/// Days of power the GPU view reads, a bar each.
const POWER_PEAK_DAYS: u16 = 30;

/// A series the history charts, picked by the presentation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HistoryChartSpec {
    pub(crate) kind: HistoryChartKind,
    /// The device charted; empty for the host's CPU and memory.
    pub(crate) subject: String,
    pub(crate) key: MetricKey,
    /// Fixed top of the scale; `None` scales the chart to its peak.
    pub(crate) scale_max: Option<f64>,
    /// The GPUs whose tracked processes' parts the chart stacks (a GPU's
    /// memory, or the unified GPUs under the RAM used); empty for other
    /// charts.
    pub(crate) parts_of: BTreeSet<EntityId>,
}

/// What the presentation picks the series from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChartRequest<'a> {
    /// The view that shows: the history view's charts, or the GPU view's
    /// power.
    pub(crate) view: ViewKind,
    /// The charts it shows now, so a pick can keep a device.
    pub(crate) shown: &'a [HistoryChartSpec],
}

/// The bars every chart draws, the last one being filled now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BarGrid {
    bar: BarSize,
    columns: u16,
}

impl BarGrid {
    /// The bars `state`'s view draws on a terminal `columns` wide; `None`
    /// for a view that draws nothing of the history.
    fn of(state: &SessionState, columns: u16) -> Option<Self> {
        match state.view {
            ViewKind::History => Some(Self {
                bar: state.overview_bar.for_overview(),
                columns: history_plot_columns(columns).max(1),
            }),
            ViewKind::GpuDetail => Some(Self {
                bar: BarSize::OneDay,
                columns: POWER_PEAK_DAYS,
            }),
            _ => None,
        }
    }

    fn tier(self) -> Tier {
        self.bar.tier().unwrap_or(Tier::OneMinute)
    }
}

/// What the screen was given last.
#[derive(Debug)]
struct Drawn {
    view: ViewKind,
    grid: BarGrid,
    charts: Vec<HistoryChartSpec>,
    read_boot_ns: u64,
    history: Arc<HistoryView>,
}

pub(crate) struct HistoryService {
    overview: Arc<dyn OverviewReader>,
    /// For the processes' parts of the memory charts.
    processes: Arc<dyn ProcessHistoryReader>,
    clock: Arc<dyn TimeProvider>,
    /// Local time's offset from UTC, seconds east: the bars' clock.
    utc_offset_s: i32,
    drawn: Option<Drawn>,
}

impl HistoryService {
    pub(crate) fn new(
        overview: Arc<dyn OverviewReader>,
        processes: Arc<dyn ProcessHistoryReader>,
        clock: Arc<dyn TimeProvider>,
        utc_offset_s: i32,
    ) -> Self {
        Self {
            overview,
            processes,
            clock,
            utc_offset_s,
            drawn: None,
        }
    }

    /// Whether the history is kept on disk, and why not when that failed.
    pub(crate) fn disk(&self) -> DiskHistory {
        self.overview.disk()
    }

    /// The charts of the view `state` is on, `None` for a view without any.
    /// `pick` chooses the series; their bars are read when other ones are
    /// drawn than before, or after [`REFRESH_NS`].
    pub(crate) fn view(
        &mut self,
        state: &SessionState,
        columns: u16,
        now_boot_ns: u64,
        pick: impl FnOnce(&ChartRequest<'_>) -> Vec<HistoryChartSpec>,
    ) -> Option<Arc<HistoryView>> {
        let Some(grid) = BarGrid::of(state, columns) else {
            // Opened again, the view picks its devices afresh.
            self.drawn = None;
            return None;
        };
        let last = self.drawn.as_ref().filter(|last| last.view == state.view);
        let charts = pick(&ChartRequest {
            view: state.view,
            shown: last.map_or(&[], |last| &last.charts),
        });
        if let Some(last) = last
            && last.grid == grid
            && last.charts == charts
            && now_boot_ns < last.read_boot_ns.saturating_add(REFRESH_NS)
        {
            return Some(Arc::clone(&last.history));
        }
        let history = Arc::new(self.read(grid, &charts));
        self.drawn = Some(Drawn {
            view: state.view,
            grid,
            charts,
            read_boot_ns: now_boot_ns,
            history: Arc::clone(&history),
        });
        Some(history)
    }

    fn read(&self, grid: BarGrid, charts: &[HistoryChartSpec]) -> HistoryView {
        let now = i64::try_from(self.clock.now_utc_ns()).unwrap_or(i64::MAX);
        let shift_ns = i64::from(self.utc_offset_s).saturating_mul(1_000_000_000);
        let window = grid
            .tier()
            .window_ending_at(now, shift_ns, i64::from(grid.columns));
        let (start, end) = (utc_u64(window.0), utc_u64(window.1));
        HistoryView {
            window_label: grid.bar.token().to_owned(),
            requested_span_ns: end.saturating_sub(start),
            start_utc_ns: start,
            end_utc_ns: end,
            utc_offset_s: self.utc_offset_s,
            charts: charts
                .iter()
                .map(|spec| self.chart(spec, grid, window))
                .collect(),
            disk: self.disk(),
            error: None,
        }
    }

    /// A point for each bar of `window` holding data, and the mean, peak
    /// and time held of all of them.
    fn chart(
        &self,
        spec: &HistoryChartSpec,
        grid: BarGrid,
        window: (i64, i64),
    ) -> HistoryChartView {
        let tier = grid.tier();
        let bars = self
            .overview
            .bars(&SeriesInEveryBoot::from(&spec.key), tier, window);
        let mut whole = OverviewBucket::new(window.0);
        for bar in &bars {
            whole.merge(bar);
        }
        HistoryChartView {
            kind: spec.kind,
            subject: spec.subject.clone(),
            series: spec.key.clone(),
            unit: descriptor(spec.key.metric_id.as_str())
                .map_or(CanonicalUnit::Count, |metric| metric.unit),
            scale_max: spec.scale_max,
            points: bars
                .iter()
                .map(|bar| HistoryPointView {
                    start_utc_ns: utc_u64(bar.start_utc_ns),
                    end_utc_ns: utc_u64(bar.start_utc_ns.saturating_add(tier.step_i64())),
                    mean: bar.mean(),
                    min: bar.low(),
                    max: bar.peak(),
                })
                .collect(),
            mean: whole.mean(),
            peak: whole.peak(),
            covered_ns: Some(whole.covered_ns),
            pending: false,
            error: None,
            parts: self.parts(&spec.parts_of, grid, window),
        }
    }

    /// Each tracked process's part of what `gpus` held, one cell for each
    /// bar, so a part stacks on the bar it belongs to.
    fn parts(
        &self,
        gpus: &BTreeSet<EntityId>,
        grid: BarGrid,
        (start, end): (i64, i64),
    ) -> Vec<HistoryPart> {
        if gpus.is_empty() {
            return Vec::new();
        }
        let window = (utc_u64(start), utc_u64(end));
        self.processes
            .memory_parts(gpus, window, usize::from(grid.columns))
            .into_iter()
            .map(|part| HistoryPart {
                slot: part.slot,
                means: part.means,
            })
            .collect()
    }
}

fn utc_u64(utc_ns: i64) -> u64 {
    u64::try_from(utc_ns).unwrap_or(0)
}

#[cfg(test)]
mod tests;
