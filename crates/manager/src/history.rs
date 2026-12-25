//! The charts the screen draws of the Overview History: on the history view
//! a bar of the chosen size for each column of a plot, on the GPU view the
//! days of power its power bars scale to.
//!
//! The presentation picks the series ([`ChartSpec`]). Every chart draws the
//! same bars, aligned to the local clock and ending with the one that is
//! filled now. A time without data has no point: a gap, never a zero.

use std::collections::BTreeSet;
use std::sync::Arc;

use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::{EntityId, Series};
use dgxtop_core::overview_history::OverviewBucket;
use dgxtop_core::tiers::{BarSize, Tier};
use dgxtop_core::view::{
    HistoryChartKind, HistoryChartView, HistoryPart, HistoryPointView, HistoryView, SessionState,
    history_plot_columns,
};
use dgxtop_history::{OverviewHistory, ProcessHistory};

/// Bars are read again once they are this old: the last one fills slowly.
const REFRESH_NS: u64 = 5 * NANOS_PER_SECOND;
/// Days of power the GPU view reads, a bar each.
const POWER_DAYS: u16 = 30;

/// A series the history charts.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChartSpec {
    pub(crate) kind: HistoryChartKind,
    /// The device charted; empty for the host's CPU and memory.
    pub(crate) subject: String,
    pub(crate) series: Series,
    /// The top of the scale; `None` scales the chart to its peak.
    pub(crate) scale_max: Option<f64>,
    /// The GPUs whose processes' parts the chart stacks: a GPU's memory, or
    /// the unified GPUs under the RAM used.
    pub(crate) parts_of: BTreeSet<EntityId>,
}

/// The bars every chart draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Grid {
    bar: BarSize,
    columns: u16,
}

impl Grid {
    /// Those of the view `session` is on, on a terminal `columns` wide;
    /// `None` when it draws nothing of the history.
    fn of(session: &SessionState, columns: u16) -> Option<Self> {
        let (bar, columns) = match session.view {
            ViewKind::History => {
                let plot = history_plot_columns(columns).max(1);
                (session.overview_bar.for_overview(), plot)
            }
            ViewKind::GpuDetail => (BarSize::OneDay, POWER_DAYS),
            ViewKind::Overview | ViewKind::Settings => return None,
        };
        Some(Self { bar, columns })
    }

    fn tier(self) -> Tier {
        self.bar.tier().unwrap_or(Tier::OneMinute)
    }
}

/// What the screen was given last.
#[derive(Debug)]
struct Drawn {
    view: ViewKind,
    grid: Grid,
    charts: Vec<ChartSpec>,
    read_ns: u64,
    history: Arc<HistoryView>,
}

/// Draws the charts from the memory of the histories.
pub(crate) struct HistoryCharts {
    overview: OverviewHistory,
    /// For the processes' parts of the memory charts.
    processes: ProcessHistory,
    clock: Arc<dyn TimeProvider>,
    /// Local time's offset from UTC, seconds east: the clock of the bars.
    utc_offset_s: i32,
    drawn: Option<Drawn>,
}

impl HistoryCharts {
    pub(crate) const fn new(
        overview: OverviewHistory,
        processes: ProcessHistory,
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

    /// The charts of the view `session` is on, `None` for a view without
    /// any. `pick` chooses the series, given those that are drawn now.
    pub(crate) fn view(
        &mut self,
        session: &SessionState,
        columns: u16,
        now_ns: u64,
        pick: impl FnOnce(&[ChartSpec]) -> Vec<ChartSpec>,
    ) -> Option<Arc<HistoryView>> {
        // Opened again, a view picks its devices afresh.
        let last = self.drawn.take().filter(|last| last.view == session.view);
        let grid = Grid::of(session, columns)?;
        let charts = pick(last.as_ref().map_or(&[], |last| &last.charts));
        let as_before = last.filter(|last| {
            last.grid == grid && last.charts == charts && now_ns < last.read_ns + REFRESH_NS
        });
        let drawn = as_before.unwrap_or_else(|| Drawn {
            view: session.view,
            grid,
            history: Arc::new(self.read(grid, &charts)),
            charts,
            read_ns: now_ns,
        });
        let history = Arc::clone(&drawn.history);
        self.drawn = Some(drawn);
        Some(history)
    }

    fn read(&self, grid: Grid, charts: &[ChartSpec]) -> HistoryView {
        let now_utc_ns = i64::try_from(self.clock.now_utc_ns()).unwrap_or(i64::MAX);
        let shift_ns = i64::from(self.utc_offset_s) * 1_000_000_000;
        let tier = grid.tier();
        let window = tier.window_ending_at(now_utc_ns, shift_ns, i64::from(grid.columns));
        let (start_utc_ns, end_utc_ns) = (utc(window.0), utc(window.1));
        let charts = charts.iter();
        HistoryView {
            requested_span_ns: end_utc_ns.saturating_sub(start_utc_ns),
            start_utc_ns,
            end_utc_ns,
            utc_offset_s: self.utc_offset_s,
            charts: charts.map(|spec| self.chart(spec, tier, window)).collect(),
            disk: self.overview.disk(),
        }
    }

    /// A point for each bar of `window` that holds something, and the mean,
    /// the peak and the time held of all of them.
    fn chart(&self, spec: &ChartSpec, tier: Tier, window: (i64, i64)) -> HistoryChartView {
        let bars = self.overview.bars(&spec.series, tier, window);
        let mut whole = OverviewBucket::new(window.0);
        for bar in &bars {
            whole.merge(bar);
        }
        let points = bars.iter().map(|bar| HistoryPointView {
            start_utc_ns: utc(bar.start_utc_ns),
            end_utc_ns: utc(bar.start_utc_ns.saturating_add(tier.step_i64())),
            mean: bar.mean(),
            max: bar.peak(),
        });
        HistoryChartView {
            kind: spec.kind,
            subject: spec.subject.clone(),
            series: spec.series.clone(),
            unit: spec.series.metric.unit(),
            scale_max: spec.scale_max,
            points: points.collect(),
            mean: whole.mean(),
            peak: whole.peak(),
            covered_ns: Some(whole.covered_ns),
            parts: self.parts(&spec.parts_of, tier, window),
        }
    }

    /// Each followed process's part of what `gpus` held in each bar.
    fn parts(&self, gpus: &BTreeSet<EntityId>, tier: Tier, window: (i64, i64)) -> Vec<HistoryPart> {
        if gpus.is_empty() {
            return Vec::new();
        }
        self.processes.memory_parts(gpus, tier, window)
    }
}

/// A time on the axis of the views, which starts in 1970.
fn utc(utc_ns: i64) -> u64 {
    u64::try_from(utc_ns).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{CPU, SCOPE_DEVICE, SCOPE_GPU, SCOPE_HOST};
    use dgxtop_core::metric::Metric;
    use dgxtop_core::snapshot::Value;
    use dgxtop_core::testing::{self, FakeClock, gpu_process, measured, process_table, put};
    use dgxtop_core::view::DiskHistory;

    use super::*;

    const SECOND: u64 = NANOS_PER_SECOND;
    const HOUR: u64 = 3_600 * SECOND;
    const GPU: &str = "gpu:GPU-a";
    /// A terminal whose plots have 60 columns: a bar each.
    const COLUMNS: u16 = 86;

    struct Desk {
        charts: HistoryCharts,
        clock: Arc<FakeClock>,
    }

    impl Desk {
        fn new(utc_offset_s: i32) -> Self {
            let clock = FakeClock::new(100_000 * SECOND);
            let time = || Arc::clone(&clock) as Arc<dyn TimeProvider>;
            let boot = testing::host().boot;
            let charts = HistoryCharts::new(
                OverviewHistory::new(time(), utc_offset_s, false),
                ProcessHistory::new(time(), boot, utc_offset_s, false),
                time(),
                utc_offset_s,
            );
            Self { charts, clock }
        }

        /// The CPU is `busy` percent and a process holds a GiB of the GPU,
        /// for so many seconds.
        fn record(&self, busy: f64, seconds: u64) {
            for _ in 0..=seconds {
                let now_ns = self.clock.now_boot_ns();
                let mut snapshot = testing::snapshot();
                let busy = Value {
                    stale_ns: now_ns + 3 * SECOND,
                    ..measured(busy, now_ns)
                };
                let metric = Metric::CpuUtilizationTotal;
                put(&mut snapshot, metric, CPU, SCOPE_HOST, busy);
                let job = gpu_process(10, "job", &[(GPU, Some(1 << 30))]);
                snapshot.processes = process_table(now_ns, vec![job]);
                self.charts.overview.record(&snapshot);
                assert!(self.charts.processes.record(&snapshot));
                self.clock.advance_ms(1_000);
            }
        }

        fn view(&mut self, view: ViewKind, bar: BarSize, charts: &[ChartSpec]) -> Drawing {
            let session = SessionState {
                view,
                overview_bar: bar,
                ..SessionState::default()
            };
            let now_ns = self.clock.now_boot_ns();
            let mut shown = Vec::new();
            let drawn = self.charts.view(&session, COLUMNS, now_ns, |before| {
                shown = before.to_vec();
                charts.to_vec()
            });
            Drawing { drawn, shown }
        }

        fn history(&mut self, bar: BarSize, charts: &[ChartSpec]) -> Arc<HistoryView> {
            self.view(ViewKind::History, bar, charts).drawn.unwrap()
        }
    }

    struct Drawing {
        drawn: Option<Arc<HistoryView>>,
        /// What the pick was told of.
        shown: Vec<ChartSpec>,
    }

    fn spec(kind: HistoryChartKind, series: Series) -> ChartSpec {
        ChartSpec {
            kind,
            subject: String::new(),
            series,
            scale_max: None,
            parts_of: BTreeSet::new(),
        }
    }

    fn cpu() -> ChartSpec {
        let series = Series::new(Metric::CpuUtilizationTotal, CPU, SCOPE_HOST);
        spec(HistoryChartKind::CpuUtilization, series)
    }

    fn disk() -> ChartSpec {
        let series = Series::new(Metric::DiskReadBps, "blockdev:8:0", SCOPE_DEVICE);
        spec(HistoryChartKind::DiskRead, series)
    }

    /// The history view has a bar of the chosen size for each column, on the
    /// local clock and the last one filling now; the GPU view has days.
    #[test]
    fn each_view_has_its_own_bars() {
        const KATHMANDU_S: i32 = 20_700;
        let mut desk = Desk::new(KATHMANDU_S);
        let now = u64::try_from(desk.clock.now_utc_ns()).unwrap();
        let view = desk.history(BarSize::OneHour, &[cpu()]);
        assert_eq!(view.requested_span_ns, 60 * HOUR);
        assert_eq!(view.end_utc_ns - view.start_utc_ns, 60 * HOUR);
        assert!(view.end_utc_ns > now && view.end_utc_ns - now <= HOUR);
        let local_ns = view.end_utc_ns + 20_700 * SECOND;
        assert_eq!(local_ns % HOUR, 0, "an hour of the local clock");
        assert_eq!(
            (view.utc_offset_s, &view.disk),
            (KATHMANDU_S, &DiskHistory::Off)
        );

        let days = desk.view(ViewKind::GpuDetail, BarSize::OneHour, &[]).drawn;
        assert_eq!(days.unwrap().requested_span_ns, 30 * 24 * HOUR);
        for nothing in [ViewKind::Overview, ViewKind::Settings] {
            assert!(
                desk.view(nothing, BarSize::OneHour, &[cpu()])
                    .drawn
                    .is_none()
            );
        }
    }

    /// A bar without data is a gap, and the chart's mean, peak and time
    /// held are those of all of its bars.
    #[test]
    fn a_chart_is_its_bars_and_what_they_hold_together() {
        let mut desk = Desk::new(0);
        desk.record(20.0, 60);
        desk.clock.advance_ns(2 * HOUR);
        desk.record(80.0, 20);
        let view = desk.history(BarSize::OneHour, &[cpu(), disk()]);
        let chart = &view.charts[0];
        let bars: Vec<(u64, Option<f64>)> = chart
            .points
            .iter()
            .map(|bar| ((view.end_utc_ns - bar.end_utc_ns) / HOUR, bar.mean))
            .collect();
        assert_eq!(bars, [(2, Some(20.0)), (0, Some(80.0))]);
        assert_eq!(chart.peak, Some(80.0));
        let held_s = chart.covered_ns.unwrap() / SECOND;
        assert!((80..=90).contains(&held_s), "{held_s}");
        let mean = chart.mean.unwrap();
        assert!((30.0..40.0).contains(&mean), "{mean}");
        let empty = &view.charts[1];
        assert_eq!((empty.points.len(), empty.mean), (0, None));
        assert_eq!(empty.covered_ns, Some(0));
    }

    /// The frames between two readings of the memory share one view.
    #[test]
    fn bars_are_read_again_when_they_change_or_grow_old() {
        let mut desk = Desk::new(0);
        let mut last = desk.history(BarSize::OneMinute, &[cpu()]);
        let mut is_new = |desk: &mut Desk, bar, charts: &[ChartSpec]| {
            let view = desk.history(bar, charts);
            !Arc::ptr_eq(&view, &std::mem::replace(&mut last, Arc::clone(&view)))
        };
        assert!(!is_new(&mut desk, BarSize::OneMinute, &[cpu()]));
        assert!(is_new(&mut desk, BarSize::OneMinute, &[disk()]));
        assert!(is_new(&mut desk, BarSize::OneDay, &[disk()]));
        desk.clock.advance_ns(REFRESH_NS - 1);
        assert!(!is_new(&mut desk, BarSize::OneDay, &[disk()]));
        desk.clock.advance_ns(1);
        assert!(is_new(&mut desk, BarSize::OneDay, &[disk()]));
    }

    #[test]
    fn a_view_that_is_opened_again_picks_its_devices_afresh() {
        let mut desk = Desk::new(0);
        let mut shown = |view| {
            let drawing = desk.view(view, BarSize::OneMinute, &[cpu()]);
            drawing.shown
        };
        assert_eq!(shown(ViewKind::History), []);
        assert_eq!(shown(ViewKind::History), [cpu()]);
        assert_eq!(shown(ViewKind::Overview), []);
        assert_eq!(shown(ViewKind::History), []);
        assert_eq!(shown(ViewKind::GpuDetail), []);
    }

    #[test]
    fn a_memory_chart_stacks_the_parts_of_its_gpus() {
        let mut desk = Desk::new(0);
        desk.record(1.0, 60);
        let held = Series::new(Metric::GpuMemoryFbUsed, GPU, SCOPE_GPU);
        let mut memory = spec(HistoryChartKind::GpuMemory, held);
        memory.parts_of = BTreeSet::from([GPU.into()]);
        let view = desk.history(BarSize::OneMinute, &[cpu(), memory]);
        assert_eq!(view.charts[0].parts, []);
        let [part] = &view.charts[1].parts[..] else {
            panic!("one process")
        };
        assert_eq!(part.means.len(), 60, "a cell for each bar");
        assert_eq!(part.means[59], Some(f64::from(1 << 30)));
    }
}
