//! The recorded charts of the screen: on the history view and on the System
//! view bars of the size asked for, on the GPU view the days of power its
//! power bars scale to, and those of the run that is opened.
//!
//! The presentation picks the series ([`ChartSpec`]). Every chart of a page
//! draws the same bars, aligned to the local clock: up to the one that holds
//! what was read last, or up to an earlier time that is looked at. A bar
//! without data is a gap, never a zero.

use std::collections::BTreeSet;
use std::sync::Arc;

use dgxtop_core::bars::{Bar, BarSize, SPARE_BARS, Stretch, Window};
use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider, ms_to_ns};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::Series;
use dgxtop_core::metric::Metric;
use dgxtop_core::process_model::{RunDetail, RunRequest};
use dgxtop_core::view::{
    HistoryChartKind, HistoryChartView, HistoryView, SessionState, TimeAxis, history_bars,
    system_bars,
};
use dgxtop_history::{History, Pages};

use crate::black_box::AT_REST_NS;

/// The last bar is read again after a twentieth of its time, but at least
/// once a minute and at most with every beat.
const REFRESHES: i64 = 20;
const LONGEST_REFRESH_S: i64 = 60;
/// Days of power the GPU view reads, a bar each.
const POWER_DAYS: usize = 30;
/// What only the file has is back in a few milliseconds. What was shown
/// before stays until then, but no longer than this.
const PATIENCE_NS: u64 = ms_to_ns(1_000);

/// A series the history charts.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChartSpec {
    pub(crate) kind: HistoryChartKind,
    /// The device charted; empty for the host's CPU and memory.
    pub(crate) subject: String,
    pub(crate) series: Series,
    /// The top of the scale; `None` scales the chart to its peak.
    pub(crate) scale_max: Option<f64>,
    /// The labels of the GPUs whose processes' parts the chart stacks: a
    /// GPU's memory, or the unified GPUs under the RAM used.
    pub(crate) parts_of: BTreeSet<String>,
}

/// The present on both clocks, and how much of it is known.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Present {
    boot_ns: u64,
    utc_ns: i64,
    /// What was read last tells of the time until so many seconds ago.
    behind_s: i64,
}

impl Present {
    pub(crate) fn of(clock: &dyn TimeProvider, interval_ms: u32) -> Self {
        Self {
            boot_ns: clock.now_boot_ns(),
            utc_ns: i64::try_from(clock.now_utc_ns()).unwrap_or(i64::MAX),
            behind_s: interval_ms.div_ceil(1_000).max(1).into(),
        }
    }

    /// The last second that everything is known of, UTC.
    pub(crate) const fn latest_s(&self) -> i64 {
        self.utc_ns
            .div_euclid(NANOS_PER_SECOND.cast_signed())
            .saturating_sub(self.behind_s)
    }

    /// When the boot clock stood at `boot_ns`, UTC.
    pub(crate) fn utc_ns_of(&self, boot_ns: u64) -> i64 {
        let ago_ns = self.boot_ns.saturating_sub(boot_ns);
        self.utc_ns
            .saturating_sub(i64::try_from(ago_ns).unwrap_or(i64::MAX))
    }

    /// When the second `utc_s` became the last one, on the boot clock.
    fn came_ns(&self, utc_s: i64) -> u64 {
        let second = utc_s.saturating_add(self.behind_s);
        let came_ns = second.saturating_mul(NANOS_PER_SECOND.cast_signed());
        let ago_ns = self.utc_ns.saturating_sub(came_ns);
        self.boot_ns
            .saturating_sub(u64::try_from(ago_ns).unwrap_or(0))
    }
}

/// The run that is opened, and the time its charts show.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenedRun {
    pub(crate) detail: RunDetail,
    pub(crate) axis: TimeAxis,
    /// What its GPUs did meanwhile.
    pub(crate) gpu_charts: Vec<HistoryChartView>,
}

/// The charts of a view.
#[derive(Debug)]
struct Page {
    view: ViewKind,
    specs: Vec<ChartSpec>,
    history: Arc<HistoryView>,
    /// Then they are read again although they show the same time.
    due_ns: u64,
}

/// Since when something is awaited that only the file has.
#[derive(Debug, Default)]
struct Wait(Option<u64>);

impl Wait {
    /// Whether what shows is to stay, as what was read now `is_waiting` for
    /// the rest of it.
    fn holds(&mut self, is_waiting: bool, now_ns: u64) -> bool {
        self.0 = is_waiting.then(|| self.0.unwrap_or(now_ns));
        self.0.is_some_and(|since| now_ns < since + PATIENCE_NS)
    }
}

/// Reads what the screen shows of the history.
#[derive(Debug)]
pub(crate) struct HistoryCharts {
    history: History,
    /// Local time's offset from UTC, seconds east: the clock of the bars.
    utc_offset_s: i32,
    page: Option<Page>,
    page_wait: Wait,
    run: Option<OpenedRun>,
    run_wait: Wait,
}

impl HistoryCharts {
    pub(crate) fn new(history: History, utc_offset_s: i32) -> Self {
        Self {
            history,
            utc_offset_s,
            page: None,
            page_wait: Wait::default(),
            run: None,
            run_wait: Wait::default(),
        }
    }

    /// Something was recorded: bars that hardly take longer than a beat are
    /// read again.
    pub(crate) fn outdate(&mut self) {
        if let Some(page) = &mut self.page
            && page.history.axis.window.step_s <= REFRESHES
        {
            page.due_ns = 0;
        }
    }

    /// The charts of the view `session` is on, `None` for a view without
    /// any. `pick` chooses the series, given those that are drawn now.
    pub(crate) fn view(
        &mut self,
        session: &SessionState,
        columns: u16,
        now: &Present,
        pick: impl FnOnce(&[ChartSpec]) -> Vec<ChartSpec>,
    ) -> Option<Arc<HistoryView>> {
        // Opened again, a view picks its devices afresh.
        let last = self.page.take().filter(|last| last.view == session.view);
        let (stretch, shown) = asked(session, columns)?;
        let specs = pick(last.as_ref().map_or(&[], |last| &last.specs));
        let until_s = stretch.until_s.unwrap_or_else(|| now.latest_s());
        let step_s = stretch.bar.step_s().unwrap_or(1);
        let shift_s = i64::from(self.utc_offset_s);
        let window = Window::ending_at(until_s, step_s, shown + SPARE_BARS, shift_s);
        let is_fresh = |last: &Page| {
            last.history.axis.window == window && last.specs == specs && now.boot_ns < last.due_ns
        };
        let page = match last {
            Some(last) if is_fresh(&last) => last,
            last => {
                let (history, is_waiting) = self.read(&specs, (stretch.bar, window), now);
                let page = Page {
                    view: session.view,
                    specs,
                    history: Arc::new(history),
                    due_ns: if is_waiting {
                        0
                    } else {
                        now.boot_ns + refresh_ns(step_s)
                    },
                };
                let stays = self.page_wait.holds(is_waiting, now.boot_ns);
                last.filter(|_| stays).unwrap_or(page)
            }
        };
        let history = Arc::clone(&page.history);
        self.page = Some(page);
        Some(history)
    }

    /// The charts of `specs`, and whether something of them is missing that
    /// the file has.
    fn read(
        &self,
        specs: &[ChartSpec],
        (bar, window): (BarSize, Window),
        now: &Present,
    ) -> (HistoryView, bool) {
        let disk = self.history.disk();
        let mut pages = self.history.open();
        let latest_s = now.latest_s();
        let charts = specs.iter();
        let charts = charts.map(|spec| chart(&mut pages, spec, &window, latest_s));
        let charts = charts.collect();
        let first_s = pages.first_s().unwrap_or_else(|| now.latest_s());
        let is_waiting = pages.is_waiting();
        drop(pages);
        let recorded = (first_s, now.latest_s());
        let view = HistoryView {
            axis: self.axis((bar, window), recorded, Some(now)),
            charts,
            disk,
            is_partial: is_waiting,
        };
        (view, is_waiting)
    }

    /// The run `request` names with its charts, also those that `pick`
    /// chooses of the GPUs with its labels; `None` when it is not listed.
    pub(crate) fn run(
        &mut self,
        request: Option<&RunRequest>,
        now: &Present,
        pick: impl FnOnce(&[String]) -> Vec<ChartSpec>,
    ) -> Option<&OpenedRun> {
        let last = self.run.take();
        let request = request?;
        let mut pages = self.history.open();
        let detail = pages.run(request, self.utc_offset_s)?;
        let specs = pick(&detail.run.info.gpus).into_iter();
        let latest_s = now.latest_s();
        let gpu_charts = specs.map(|spec| chart(&mut pages, &spec, &detail.window, latest_s));
        let gpu_charts = gpu_charts.collect();
        let is_waiting = pages.is_waiting();
        drop(pages);
        let stays = self.run_wait.holds(is_waiting, now.boot_ns);
        let last = last.filter(|last| stays && last.detail.run.info.key == request.key);
        let run = last.unwrap_or_else(|| {
            let goes_on = detail.run.info.is_live().then_some(now);
            OpenedRun {
                axis: self.axis((detail.bar, detail.window), detail.lived, goes_on),
                detail,
                gpu_charts,
            }
        });
        Some(self.run.insert(run))
    }

    /// The axis of bars of which more come while something is `recorded`
    /// `now`.
    fn axis(
        &self,
        (bar, window): (BarSize, Window),
        recorded: (i64, i64),
        now: Option<&Present>,
    ) -> TimeAxis {
        let mut axis = TimeAxis {
            bar,
            window,
            utc_offset_s: self.utc_offset_s,
            recorded,
            came_ns: None,
        };
        let now = now.filter(|_| !axis.is_earlier());
        axis.came_ns = now.map(|now| now.came_ns(window.end_s() - window.step_s));
        axis
    }
}

/// After this bars of `step_s` seconds are read again.
fn refresh_ns(step_s: i64) -> u64 {
    let seconds = (step_s / REFRESHES).clamp(1, LONGEST_REFRESH_S);
    seconds.unsigned_abs() * NANOS_PER_SECOND
}

/// The time that the view `session` is on looks at, and the bars it shows of
/// it on a terminal `columns` wide; `None` when it draws nothing of the
/// history.
const fn asked(session: &SessionState, columns: u16) -> Option<(Stretch, usize)> {
    match session.view {
        ViewKind::History => Some((session.charts, history_bars(columns))),
        ViewKind::System => Some((session.charts, system_bars(columns))),
        ViewKind::GpuDetail => {
            let days = Stretch {
                bar: BarSize::OneDay,
                until_s: None,
            };
            Some((days, POWER_DAYS))
        }
        ViewKind::Overview | ViewKind::Settings => None,
    }
}

/// How many bars of `step_s` seconds can lie between two readings of
/// `metric`: nobody looks at a mainboard's chip, and it is read once a
/// minute.
fn bars_apart(metric: Metric, step_s: i64) -> usize {
    let is_of_the_board = matches!(
        metric,
        Metric::BoardTemperature | Metric::BoardVoltage | Metric::FanSpeed
    );
    let rest_s = (AT_REST_NS / NANOS_PER_SECOND).cast_signed();
    let apart = usize::try_from((rest_s - 1) / step_s.max(1));
    apart.ok().filter(|_| is_of_the_board).unwrap_or(0)
}

/// In each of `means` that is nothing the reading before, where after
/// `apart` bars at most the next one follows or the time is `now`, the place
/// of the first bar to come: it stood until then. After a longer time
/// nothing is known, for dgxtop did not run.
fn standing(means: &[Option<f64>], apart: usize, now: usize) -> Vec<Option<f64>> {
    let mut stood = vec![None; means.len()];
    let mut last: Option<(usize, f64)> = None;
    for (at, read) in means.iter().enumerate() {
        if read.is_none() && at != now {
            continue;
        }
        if let Some((from, before)) = last.filter(|(from, _)| at - from <= apart + 1) {
            stood[from + 1..at].fill(Some(before));
        }
        last = read.map(|read| (at, read)).or(last);
    }
    stood
}

/// One series over `window`, with the mean, the peak and the time held of
/// the bars that show.
fn chart(
    pages: &mut Pages<'_>,
    spec: &ChartSpec,
    window: &Window,
    latest_s: i64,
) -> HistoryChartView {
    // What stands in the first bar was read before it.
    let apart = bars_apart(spec.series.metric, window.step_s);
    let wider = window.wider_by(apart);
    let mut bars = pages.bars(&spec.series, &wider);
    let mut stood = Vec::new();
    if apart > 0 {
        let means: Vec<Option<f64>> = bars.iter().map(Bar::mean).collect();
        let passed = (latest_s - wider.start_s) / window.step_s + 1;
        let now = usize::try_from(passed).unwrap_or(0);
        stood = standing(&means, apart, now);
        stood = stood.split_off(apart);
        stood.truncate(window.count);
        bars = bars.split_off(apart);
        bars.truncate(window.count);
    }
    let mut whole = Bar::default();
    for bar in bars.iter().skip(SPARE_BARS) {
        whole.merge(bar);
    }
    let parts = if spec.parts_of.is_empty() {
        Vec::new()
    } else {
        pages.memory_parts(&spec.parts_of, &bars, window)
    };
    HistoryChartView {
        kind: spec.kind,
        subject: spec.subject.clone(),
        series: spec.series.clone(),
        unit: spec.series.metric.unit(),
        scale_max: spec.scale_max,
        means: bars.iter().map(Bar::mean).collect(),
        standing: stood,
        mean: whole.mean(),
        peak: whole.peak(),
        held_s: whole.held_s,
        parts,
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{
        CPU, Entity, EntityKind, SCOPE_DEVICE, SCOPE_GPU, SCOPE_HOST, attributes,
    };
    use dgxtop_core::metric::Metric;
    use dgxtop_core::snapshot::Value;
    use dgxtop_core::testing::{
        self, FakeClock, add, gpu_process, measured, process_table, put, test_process_key,
    };
    use dgxtop_core::view::DiskHistory;

    use super::*;

    const SECOND: u64 = NANOS_PER_SECOND;
    const HOUR_S: i64 = 3_600;
    const DAY_S: i64 = 24 * HOUR_S;
    const GPU: &str = "gpu:GPU-a";
    const CHIP: &str = "board:chip";
    /// A terminal whose plots have 60 columns: 120 bars.
    const COLUMNS: u16 = 86;

    struct Desk {
        charts: HistoryCharts,
        clock: Arc<FakeClock>,
    }

    impl Desk {
        fn new(utc_offset_s: i32) -> Self {
            let clock = FakeClock::new(100_000 * SECOND);
            let time = Arc::clone(&clock) as Arc<dyn TimeProvider>;
            let (history, _keeper) = History::new(time, testing::host().boot, false);
            let charts = HistoryCharts::new(history, utc_offset_s);
            Self { charts, clock }
        }

        /// The CPU is `busy` percent and a process holds a GiB of the GPU,
        /// now and at each of the next `seconds`.
        fn record(&self, busy: f64, seconds: u64) {
            for second in 0..=seconds {
                if second > 0 {
                    self.clock.advance_ms(1_000);
                }
                let now_ns = self.clock.now_boot_ns();
                let mut snapshot = testing::snapshot();
                let gpu = Entity::new(GPU, EntityKind::Gpu, "RTX");
                add(&mut snapshot, gpu.with(attributes::NVML_INDEX, "0"));
                let level = |level| Value {
                    stale_ns: now_ns + 3 * SECOND,
                    ..measured(level, now_ns)
                };
                let metric = Metric::CpuUtilizationTotal;
                put(&mut snapshot, metric, CPU, SCOPE_HOST, level(busy));
                let held = Metric::GpuMemoryFbUsed;
                put(&mut snapshot, held, GPU, SCOPE_GPU, level(3e9));
                // The board's chip is read once a minute.
                let read_ns = now_ns - now_ns % (60 * SECOND);
                let warm = Value {
                    stale_ns: read_ns + 15 * SECOND,
                    ..measured(44.0, read_ns)
                };
                let metric = Metric::BoardTemperature;
                put(&mut snapshot, metric, CHIP, SCOPE_DEVICE, warm);
                let job = gpu_process(10, "job", &[(GPU, Some(1 << 30))]);
                snapshot.processes = process_table(now_ns, vec![job]);
                assert!(self.charts.history.record(&snapshot));
            }
        }

        fn now(&self) -> Present {
            Present::of(&*self.clock, 1_000)
        }

        fn view(&mut self, session: &SessionState, charts: &[ChartSpec]) -> Drawing {
            let mut shown = Vec::new();
            let now = self.now();
            let drawn = self.charts.view(session, COLUMNS, &now, |before| {
                shown = before.to_vec();
                charts.to_vec()
            });
            Drawing { drawn, shown }
        }

        fn history(&mut self, bar: BarSize, charts: &[ChartSpec]) -> Arc<HistoryView> {
            let view = self.view(&on(ViewKind::History, bar), charts);
            view.drawn.unwrap()
        }
    }

    struct Drawing {
        drawn: Option<Arc<HistoryView>>,
        /// What the pick was told of.
        shown: Vec<ChartSpec>,
    }

    fn on(view: ViewKind, bar: BarSize) -> SessionState {
        SessionState {
            view,
            charts: Stretch { bar, until_s: None },
            ..SessionState::default()
        }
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

    /// The history view has bars of the chosen size on the local clock, two
    /// in each column of a plot, the last one of what was read last; the GPU
    /// view has days.
    #[test]
    fn each_view_has_its_own_bars() {
        const KATHMANDU_S: i32 = 20_700;
        let mut desk = Desk::new(KATHMANDU_S);
        let latest_s = desk.now().latest_s();
        let view = desk.history(BarSize::OneHour, &[cpu()]);
        let axis = view.axis;
        assert_eq!((axis.shown(), axis.span_s()), (120, 120 * HOUR_S));
        assert!(axis.end_s() > latest_s && axis.end_s() - latest_s <= HOUR_S);
        assert_eq!((axis.end_s() + 20_700) % HOUR_S, 0, "a local hour");
        assert_eq!(axis.recorded, (latest_s, latest_s), "nothing yet");
        assert_eq!(view.disk, DiskHistory::Off);

        let on_system = on(ViewKind::System, BarSize::OneHour);
        let system = desk.view(&on_system, &[cpu()]).drawn.unwrap();
        assert_eq!(system.axis.shown(), 88, "of a plot of 44 columns");
        assert_eq!(system.axis.end_s(), axis.end_s());

        let on_gpu = on(ViewKind::GpuDetail, BarSize::OneHour);
        let days = desk.view(&on_gpu, &[]).drawn.unwrap();
        assert_eq!(days.axis.span_s(), 30 * DAY_S);
        for nothing in [ViewKind::Overview, ViewKind::Settings] {
            let nothing = on(nothing, BarSize::OneHour);
            assert!(desk.view(&nothing, &[cpu()]).drawn.is_none());
        }
    }

    /// A second is the last bar once everything of it was read, and from
    /// then on the chart moves; at an earlier time it stands still.
    #[test]
    fn the_last_bar_is_of_what_was_read_last() {
        let mut desk = Desk::new(0);
        desk.record(50.0, 9);
        let now_ns = desk.clock.now_boot_ns();
        desk.clock.advance_ms(40);
        let axis = desk.history(BarSize::OneSecond, &[cpu()]).axis;
        assert_eq!(axis.end_s(), desk.now().latest_s() + 1);
        assert_eq!(axis.came_ns, Some(now_ns));
        let slower = Present::of(&*desk.clock, 4_500);
        assert_eq!(slower.latest_s(), axis.end_s() - 5);

        let earlier = SessionState {
            charts: axis.beside(Stretch::default(), false),
            ..on(ViewKind::History, BarSize::OneSecond)
        };
        let before = desk.view(&earlier, &[cpu()]).drawn.unwrap().axis;
        assert_eq!(axis.end_s() - before.end_s(), 60, "half of what shows");
        assert_eq!((before.came_ns, before.is_earlier()), (None, true));
    }

    /// What is read once a minute stands until it is read again, also from
    /// before the first bar on; not while dgxtop did not run.
    #[test]
    fn a_reading_stands_until_the_next_one() {
        let mut desk = Desk::new(0);
        // The chip is read for the first time as the recording begins.
        desk.clock.advance_ms(20_000);
        desk.record(50.0, 300);
        let warm = Series::new(Metric::BoardTemperature, CHIP, SCOPE_DEVICE);
        let specs = [spec(HistoryChartKind::PartTemperature, warm), cpu()];
        for (bar, most) in [
            (BarSize::OneSecond, 50),
            (BarSize::FiveSeconds, 30),
            (BarSize::FifteenSeconds, 12),
        ] {
            let view = desk.history(bar, &specs);
            let [chip, cpu] = view.charts.as_slice() else {
                panic!("two charts");
            };
            assert_eq!(cpu.standing, [], "read with every beat");
            assert_eq!(chip.standing.len(), chip.means.len());
            let read = chip.means.iter().flatten().count();
            assert!((1..=most).contains(&read), "{read} of {bar:?}");
            let known = cpu.means.iter().zip(chip.means.iter().zip(&chip.standing));
            for (runs, (read, stood)) in known {
                let told = usize::from(read.is_some()) + usize::from(stood.is_some());
                assert_eq!(told, usize::from(runs.is_some()), "{bar:?}");
            }
        }
        let view = desk.history(BarSize::OneMinute, &specs);
        assert_eq!(view.charts[0].standing, [], "each bar has a reading");

        desk.clock.advance_ms(180_000);
        desk.record(50.0, 0);
        let view = desk.history(BarSize::OneSecond, &specs);
        let stood = view.charts[0].standing.iter().flatten().count();
        assert_eq!(stood, 0, "nothing was read for three minutes");
    }

    /// A bar without data is a gap, and the chart's mean, peak and time
    /// held are those of the bars that show.
    #[test]
    fn a_chart_is_its_bars_and_what_they_hold_together() {
        let mut desk = Desk::new(0);
        desk.record(20.0, 60);
        desk.clock.advance_ns(2 * 3_600 * SECOND);
        desk.record(80.0, 20);
        let view = desk.history(BarSize::OneHour, &[cpu(), disk()]);
        let [chart, empty] = view.charts.as_slice() else {
            panic!("two charts");
        };
        let told: Vec<f64> = chart.means.iter().flatten().copied().collect();
        assert_eq!(told, [20.0, 80.0]);
        assert_eq!(chart.means.len(), 120 + SPARE_BARS);
        let last = chart.means.iter().rev().take(3);
        assert_eq!(last.flatten().count(), 2, "a gap between them");
        assert_eq!(chart.peak, Some(80.0));
        let mean = chart.mean.unwrap();
        assert!((20.0..80.0).contains(&mean), "{mean}");
        assert!((80.0..=90.0).contains(&chart.held_s), "{}", chart.held_s);
        assert_eq!(empty.means, vec![None; 120 + SPARE_BARS]);
        assert_eq!((empty.mean, empty.peak, empty.held_s), (None, None, 0.0));
    }

    /// The last bar fills slowly: it is read again now and then, and at
    /// once when it is not the last any more or something else is shown.
    #[test]
    fn bars_are_read_again_when_they_change() {
        let mut desk = Desk::new(0);
        desk.record(20.0, 2);
        let mut last = desk.history(BarSize::TwoHours, &[cpu()]);
        let mut is_new = |desk: &mut Desk, bar, charts: &[ChartSpec]| {
            let view = desk.history(bar, charts);
            let is_new = !Arc::ptr_eq(&view, &last);
            last = view;
            is_new
        };
        assert!(!is_new(&mut desk, BarSize::TwoHours, &[cpu()]));
        assert!(is_new(&mut desk, BarSize::TwoHours, &[disk()]));
        assert!(is_new(&mut desk, BarSize::FifteenSeconds, &[disk()]));
        assert!(!is_new(&mut desk, BarSize::FifteenSeconds, &[disk()]));
        desk.charts.outdate();
        assert!(is_new(&mut desk, BarSize::FifteenSeconds, &[disk()]));
        assert!(is_new(&mut desk, BarSize::TwoHours, &[disk()]));
        desk.charts.outdate();
        desk.clock.advance_ms(59_900);
        assert!(!is_new(&mut desk, BarSize::TwoHours, &[disk()]));
        desk.clock.advance_ms(200);
        assert!(is_new(&mut desk, BarSize::TwoHours, &[disk()]));
        assert!(is_new(&mut desk, BarSize::OneSecond, &[disk()]));
        desk.clock.advance_ms(1_000);
        assert!(is_new(&mut desk, BarSize::OneSecond, &[disk()]), "moved on");
    }

    /// The disk charted is the busiest when the view opens, and stays.
    #[test]
    fn a_view_picks_afresh_when_it_opens_again() {
        let mut desk = Desk::new(0);
        let mut shown = |view| {
            let drawing = desk.view(&on(view, BarSize::OneMinute), &[cpu()]);
            drawing.shown.len()
        };
        assert_eq!(shown(ViewKind::History), 0);
        assert_eq!(shown(ViewKind::History), 1);
        assert_eq!(shown(ViewKind::Overview), 0);
        assert_eq!(shown(ViewKind::History), 0);
    }

    /// A memory chart has the parts of the processes on its GPUs, over the
    /// same bars.
    #[test]
    fn a_memory_chart_has_its_processes_parts() {
        let mut desk = Desk::new(0);
        desk.record(20.0, 30);
        let series = Series::new(Metric::GpuMemoryFbUsed, GPU, SCOPE_GPU);
        let memory = ChartSpec {
            parts_of: BTreeSet::from(["GPU 0".to_owned()]),
            ..spec(HistoryChartKind::GpuMemory, series)
        };
        let view = desk.history(BarSize::OneSecond, &[cpu(), memory]);
        assert_eq!(view.charts[0].parts, []);
        let [part] = view.charts[1].parts.as_slice() else {
            panic!("one process");
        };
        let gib = f64::from(1 << 30);
        assert_eq!(part.means.len(), view.charts[1].means.len());
        assert_eq!(part.means.last().unwrap(), &Some(gib));
        assert_eq!(part.means[SPARE_BARS], None, "before it was recorded");
    }

    /// What only the file has is waited for: what showed before stays for a
    /// moment instead of a blank page, and no longer.
    #[test]
    fn a_page_stays_until_the_next_one_is_there() {
        let mut wait = Wait::default();
        assert!(!wait.holds(false, SECOND));
        assert!(wait.holds(true, 2 * SECOND));
        assert!(wait.holds(true, 2 * SECOND + PATIENCE_NS - 1));
        assert!(!wait.holds(true, 2 * SECOND + PATIENCE_NS));
        assert!(!wait.holds(false, 5 * SECOND));
        assert!(wait.holds(true, 6 * SECOND), "a new wait");
    }

    /// A run ends with its last sample, one that goes on with the present.
    #[test]
    fn a_runs_bars_end_with_the_run() {
        let mut desk = Desk::new(0);
        desk.record(20.0, 30);
        let request = |desk: &Desk, pid, until_s| RunRequest {
            key: test_process_key(pid),
            stretch: Stretch {
                bar: BarSize::Auto,
                until_s,
            },
            count: 120,
            latest_s: desk.now().latest_s(),
        };
        let (now, asked) = (desk.now(), request(&desk, 10, None));
        let other = request(&desk, 11, None);
        let mut run_of = |asked: Option<&RunRequest>| {
            let run = desk.charts.run(asked, &now, |gpus| {
                assert_eq!(gpus, ["GPU 0"]);
                vec![cpu()]
            });
            run.cloned()
        };
        let run = run_of(Some(&asked)).unwrap();
        assert_eq!(run.axis.bar, BarSize::OneSecond);
        assert_eq!(run.axis.end_s(), now.latest_s() + 1);
        assert!(run.axis.came_ns.is_some());
        let [chart] = run.gpu_charts.as_slice() else {
            panic!("one chart was picked");
        };
        assert_eq!(chart.means.len(), run.detail.window.count, "the same bars");
        assert_eq!((chart.mean, chart.peak), (Some(20.0), Some(20.0)));
        assert_eq!(run_of(Some(&other)), None);
        assert_eq!(run_of(None), None);
        // All of it shows, so there is nothing to go back to.
        assert_eq!(run.axis.beside(Stretch::default(), false).until_s, None);
    }
}
