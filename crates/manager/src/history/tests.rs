use super::*;
use dgxtop_core::testing::{
    FakeClock, HistoryCall, StaticOverview, StaticProcessHistory, metric_key,
};

const SECOND: u64 = 1_000_000_000;
const NOW: u64 = 100_000 * SECOND;
const MINUTE: i64 = 60 * 1_000_000_000;
const HOUR: i64 = 60 * MINUTE;
/// A plot of 60 columns inside an 86-column terminal: a bar each.
const COLUMNS: u16 = 86;
const BARS: i64 = 60;

struct Bench {
    service: HistoryService,
    overview: Arc<StaticOverview>,
    processes: Arc<StaticProcessHistory>,
    clock: Arc<FakeClock>,
}

/// A service whose local clock is `utc_offset_s` east of UTC.
fn bench(utc_offset_s: i32) -> Bench {
    let overview = Arc::new(StaticOverview::default());
    let processes = Arc::new(StaticProcessHistory::default());
    let clock = FakeClock::new(NOW);
    let service = HistoryService::new(
        overview.clone(),
        processes.clone(),
        clock.clone(),
        utc_offset_s,
    );
    Bench {
        service,
        overview,
        processes,
        clock,
    }
}

impl Bench {
    /// What `view` draws of `charts` with bars of `bar`.
    fn view(
        &mut self,
        (view, bar): (ViewKind, BarSize),
        charts: &[HistoryChartSpec],
    ) -> Option<Arc<HistoryView>> {
        let now = self.clock.now_boot_ns();
        self.service
            .view(&state(view, bar), COLUMNS, now, |_| charts.to_vec())
    }

    fn history(&mut self, bar: BarSize, charts: &[HistoryChartSpec]) -> Arc<HistoryView> {
        self.view((ViewKind::History, bar), charts).unwrap()
    }
}

fn state(view: ViewKind, bar: BarSize) -> SessionState {
    SessionState {
        view,
        overview_bar: bar,
        ..SessionState::default()
    }
}

fn spec(kind: HistoryChartKind, entity: &str, metric: &str, scope: &str) -> HistoryChartSpec {
    HistoryChartSpec {
        kind,
        subject: entity.to_owned(),
        key: metric_key(entity, metric, scope),
        scale_max: None,
        parts_of: BTreeSet::new(),
    }
}

fn cpu() -> HistoryChartSpec {
    let kind = HistoryChartKind::CpuUtilization;
    spec(kind, "cpu", "cpu.utilization.total", "host")
}

fn disk_read() -> HistoryChartSpec {
    let kind = HistoryChartKind::DiskRead;
    spec(kind, "blockdev:8:0", "disk.read.bytes_per_second", "device")
}

/// A bar starting at `start` that held `value` for `minutes`, and a moment
/// at `value + 5`.
fn bar(start: i64, minutes: u64, value: f64) -> OverviewBucket {
    let mut bucket = OverviewBucket::new(start);
    bucket.hold(value, minutes * 60 * SECOND);
    bucket.maximum = value + 5.0;
    bucket
}

/// Every chart reads the same bars: one per plot column, aligned to the
/// local clock, the last one being filled now.
#[test]
fn every_chart_reads_the_same_local_clock_bars() {
    let mut bench = bench(8 * 3_600);
    let view = bench.history(BarSize::OneHour, &[cpu(), disk_read()]);
    let now = i64::try_from(bench.clock.now_utc_ns()).unwrap();
    let end = Tier::OneHour.align(now, 8 * HOUR) + HOUR;
    let window = (end - BARS * HOUR, end);
    let read = |chart: &HistoryChartSpec| {
        let series = SeriesInEveryBoot::from(&chart.key);
        (series, Tier::OneHour, window)
    };
    assert_eq!(
        bench.overview.take_asked(),
        vec![read(&cpu()), read(&disk_read())]
    );
    assert_eq!(view.window_label, "1h");
    assert_eq!(view.requested_span_ns, (BARS * HOUR).unsigned_abs());
    assert_eq!(view.start_utc_ns, window.0.unsigned_abs());
    assert_eq!(view.end_utc_ns, window.1.unsigned_abs());
    assert_eq!(view.utc_offset_s, 8 * 3_600);
}

/// A bar is a point with the mean, lowest and highest of what it holds, a
/// missing bar is a gap, and the chart's mean, peak and time held are those
/// of all of them.
#[test]
fn a_chart_is_its_bars_and_what_they_hold_together() {
    let mut bench = bench(0);
    let open = 1_000 * HOUR;
    // Two hours ago a 45-minute hour, an hour ago nothing, now 20 minutes.
    let bars = vec![bar(open - 2 * HOUR, 45, 30.0), bar(open, 20, 60.0)];
    bench.overview.set(bars, DiskHistory::On);
    let view = bench.history(BarSize::OneHour, &[cpu()]);
    let chart = &view.charts[0];
    let points: Vec<_> = chart
        .points
        .iter()
        .map(|point| {
            let start = i64::try_from(point.start_utc_ns).unwrap();
            let end = i64::try_from(point.end_utc_ns).unwrap();
            let held = (point.mean, point.min, point.max);
            ((start - open) / HOUR, (end - start) / MINUTE, held)
        })
        .collect();
    assert_eq!(
        points,
        vec![
            (-2, 60, (Some(30.0), Some(30.0), Some(35.0))),
            (0, 60, (Some(60.0), Some(60.0), Some(65.0))),
        ]
    );
    assert_eq!(chart.covered_ns, Some(65 * 60 * SECOND));
    let mean = (30.0 * 45.0 + 60.0 * 20.0) / 65.0;
    assert!((chart.mean.unwrap() - mean).abs() < 1e-9);
    assert_eq!(chart.peak, Some(65.0));
    bench.overview.set(Vec::new(), DiskHistory::On);
    let empty = &bench.history(BarSize::OneDay, &[cpu()]).charts[0];
    assert_eq!((empty.mean, empty.peak), (None, None));
    assert_eq!(empty.covered_ns, Some(0), "nothing recorded");
}

/// A memory chart stacks the parts of the processes on the GPUs it names,
/// a cell for each of its bars; other charts ask for none.
#[test]
fn a_memory_chart_stacks_the_parts_of_its_gpus() {
    let mut bench = bench(0);
    let gpus = BTreeSet::from([EntityId::new("gpu:GPU-a").unwrap()]);
    let kind = HistoryChartKind::GpuMemory;
    let mut memory = spec(kind, "gpu:GPU-a", "gpu.memory.process_allocated", "gpu");
    memory.parts_of = gpus.clone();
    let parts = vec![HistoryPart {
        slot: 2,
        means: vec![Some(6.0), None],
    }];
    bench.processes.set_parts(parts.clone());
    let view = bench.history(BarSize::OneMinute, &[cpu(), memory]);
    let utc = |utc_ns: u64| i64::try_from(utc_ns).unwrap();
    let window = (utc(view.start_utc_ns), utc(view.end_utc_ns));
    let asked = HistoryCall::Parts(gpus, Tier::OneMinute, window);
    assert_eq!(bench.processes.take_asked(), vec![asked]);
    assert_eq!(view.charts[0].parts.len(), 0);
    assert_eq!(view.charts[1].parts, parts);
}

/// The GPU view reads a day a bar over 30 days, and a view that draws
/// nothing of the history gets nothing. Opened again, the history view
/// picks its devices afresh.
#[test]
fn each_view_draws_its_own_charts() {
    let mut bench = bench(0);
    let power = spec(
        HistoryChartKind::GpuPower,
        "gpu:GPU-a",
        "gpu.power.draw",
        "gpu",
    );
    let days = bench
        .view((ViewKind::GpuDetail, BarSize::OneMinute), &[power])
        .unwrap();
    assert_eq!(
        days.requested_span_ns,
        (30 * 24 * HOUR).unsigned_abs(),
        "whatever the history view's bar size is"
    );
    let shown_on = |bench: &mut Bench, view: ViewKind| {
        let now = bench.clock.now_boot_ns();
        let mut shown = None;
        let state = state(view, BarSize::OneMinute);
        bench.service.view(&state, COLUMNS, now, |request| {
            assert_eq!(request.view, view);
            shown = Some(request.shown.to_vec());
            vec![cpu()]
        });
        shown
    };
    let history = ViewKind::History;
    assert_eq!(shown_on(&mut bench, history), Some(vec![]));
    assert_eq!(shown_on(&mut bench, history), Some(vec![cpu()]));
    assert_eq!(shown_on(&mut bench, ViewKind::Overview), None);
    assert_eq!(shown_on(&mut bench, history), Some(vec![]));
}

/// The bars are read again when other ones are drawn or after a few
/// seconds; the frames between share one view.
#[test]
fn bars_are_read_again_when_they_change_or_grow_old() {
    let mut bench = bench(0);
    let reads = |bench: &mut Bench, bar: BarSize, charts: &[HistoryChartSpec]| {
        bench.history(bar, charts);
        bench.overview.take_asked().len()
    };
    let minute = BarSize::OneMinute;
    assert_eq!(reads(&mut bench, minute, &[cpu()]), 1);
    assert_eq!(reads(&mut bench, minute, &[cpu()]), 0);
    assert_eq!(reads(&mut bench, minute, &[disk_read()]), 1);
    assert_eq!(reads(&mut bench, BarSize::OneDay, &[disk_read()]), 1);
    bench.clock.advance_ns(REFRESH_NS - 1);
    assert_eq!(reads(&mut bench, BarSize::OneDay, &[disk_read()]), 0);
    bench.clock.advance_ns(1);
    assert_eq!(reads(&mut bench, BarSize::OneDay, &[disk_read()]), 1);
}

/// Where the history before this run comes from is what the history says.
#[test]
fn the_view_says_whether_the_history_is_on_disk() {
    let mut bench = bench(0);
    let failed = DiskHistory::Failed("disk full".to_owned());
    for (bar, disk) in [
        (BarSize::OneMinute, DiskHistory::Off),
        (BarSize::OneHour, DiskHistory::On),
        (BarSize::OneDay, failed),
    ] {
        bench.overview.set(Vec::new(), disk.clone());
        assert_eq!(bench.service.disk(), disk);
        assert_eq!(bench.history(bar, &[cpu()]).disk, disk);
    }
}
