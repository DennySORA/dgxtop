//! The Process History (D-76, D-77): the runs the filter keeps, and of the
//! one that is opened a chart of everything it used, against what the host
//! has of it.

use std::collections::BTreeMap;
use std::sync::Arc;

use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{GpuFigure, RunBucket, RunInfo, RunMetric};
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail, RunRequest, RunRow};
use dgxtop_core::text::ProcessFilter;
use dgxtop_core::tiers::Bars;
use dgxtop_core::view::{
    FinishedRun, HistoryPointView, MAX_RUN_ROWS, ProcessHistoryView, RunChartView, RunDetailView,
    RunRowView, SessionState, history_plot_columns,
};

use super::Moment;
use super::cells::Cells;
use super::cpu::logical_cpus;
use super::gpus::gpus;
use super::history_charts::{gpu_memory_total, ram_total};
use super::labels::label_text;

const PERCENT: f64 = 100.0;

pub(crate) fn runs_view(moment: &Moment<'_>, cells: &Cells<'_>) -> ProcessHistoryView {
    let hardware = Hardware::of(cells);
    let runs = moment.processes;
    let filter = ProcessFilter::new(&moment.session.filter);
    let mut kept = runs.runs.iter().filter(|run| is_kept(&filter, run));
    ProcessHistoryView {
        runs: kept
            .by_ref()
            .take(MAX_RUN_ROWS)
            .map(|run| row_view(run, runs, &hardware))
            .collect(),
        more_runs: kept.count(),
        opened: moment
            .opened_run
            .map(|opened| detail_view(opened, moment, &hardware)),
        utc_offset_s: moment.utc_offset_s,
        cpu_scale: hardware.cpu,
    }
}

/// The run the screen shows, over a bar for each of the `columns` its plots
/// have (D-77).
pub(crate) fn run_request(session: &SessionState, columns: u16) -> Option<RunRequest> {
    if session.view != ViewKind::History {
        return None;
    }
    Some(RunRequest {
        key: session.selected_process.clone()?,
        bar: session.process_bar,
        columns: usize::from(history_plot_columns(columns)).max(1),
    })
}

/// Every ended run `filter` keeps, also those beyond the rows shown: what
/// deleting them all deletes (D-128).
pub(crate) fn ended_runs(runs: &ProcessHistoryModel, filter: &str) -> Vec<ProcessKey> {
    let filter = ProcessFilter::new(filter);
    let runs = runs.runs.iter();
    runs.filter(|run| !run.info.is_live() && is_kept(&filter, run))
        .map(|run| run.info.key.clone())
        .collect()
}

/// The long runs that ended since dgxtop started, for a word on any view.
pub(crate) fn finished_runs(runs: &ProcessHistoryModel) -> Vec<FinishedRun> {
    let finished = |run: &Arc<RunRow>| {
        Some(FinishedRun {
            key: run.info.key.clone(),
            name: run.info.name.clone(),
            runtime_ns: run.info.runtime_ns(),
            peak_gpu_memory: run.whole.value(RunMetric::GpuMemory).peak(),
            end: run.info.end?,
            slot: runs.slot_of(&run.info.key),
        })
    };
    runs.finished.iter().filter_map(finished).collect()
}

/// Whether the filter keeps it: its name or its PID holds the text (D-113).
fn is_kept(filter: &ProcessFilter, run: &RunRow) -> bool {
    filter.keeps(&run.info.name, run.info.key.pid.get())
}

/// What the host has now. A GPU is known by its label, as a run names the
/// ones it used.
struct Hardware {
    /// 100 % for each logical CPU.
    cpu: Option<f64>,
    ram: Option<f64>,
    gpus: BTreeMap<String, GpuNow>,
}

struct GpuNow {
    model: String,
    memory: Option<f64>,
}

impl Hardware {
    fn of(cells: &Cells<'_>) -> Self {
        let cpus = logical_cpus(cells.snapshot);
        let gpus = gpus(cells.snapshot).into_iter().map(|gpu| {
            let now = GpuNow {
                model: label_text(&gpu.name),
                memory: gpu_memory_total(cells, gpu),
            };
            (gpu.gpu_label(), now)
        });
        Self {
            cpu: (cpus > 0).then(|| cpus.to_f64_lossy() * PERCENT),
            ram: ram_total(cells),
            gpus: gpus.collect(),
        }
    }

    fn memory_of(&self, gpu: &str) -> Option<f64> {
        self.gpus.get(gpu)?.memory
    }

    /// The top of the scale `metric` of `run` is drawn against; `None`: its
    /// own peak.
    fn top_of(&self, metric: RunMetric, run: &RunInfo) -> Option<f64> {
        match (metric, metric.gpu_slot()) {
            (_, Some((slot, GpuFigure::Memory))) => self.memory_of(run.gpus.get(slot)?),
            (_, Some(_)) => Some(PERCENT),
            (RunMetric::Cpu | RunMetric::ChildrenCpu, _) => self.cpu,
            (RunMetric::Memory | RunMetric::ChildrenMemory | RunMetric::Swap, _) => self.ram,
            (RunMetric::GpuUtilization, _) => Some(PERCENT * run.gpus.len().max(1).to_f64_lossy()),
            (RunMetric::GpuMemory, _) => {
                let gpus = run.gpus.iter();
                let together: Option<f64> = gpus.map(|gpu| self.memory_of(gpu)).sum();
                together.filter(|bytes| *bytes > 0.0)
            }
            _ => None,
        }
    }
}

fn row_view(run: &RunRow, runs: &ProcessHistoryModel, hardware: &Hardware) -> RunRowView {
    let RunRow { info, whole } = run;
    // A GPU that is gone leaves its label alone (D-122).
    let model_of = |gpu: &String| hardware.gpus.get(gpu).map(|now| now.model.clone());
    RunRowView {
        key: info.key.clone(),
        name: info.name.clone(),
        started_utc_ns: info.started_utc_ns,
        runtime_ns: info.runtime_ns(),
        end: info.end,
        gpus: info.gpus.clone(),
        gpu_names: info
            .gpus
            .iter()
            .map(|gpu| model_of(gpu).unwrap_or_default())
            .collect(),
        peak_gpu_memory: whole.value(RunMetric::GpuMemory).peak(),
        mean_gpu_utilization: whole.value(RunMetric::GpuUtilization).mean(),
        mean_cpu: whole.value(RunMetric::Cpu).mean(),
        peak_memory: whole.value(RunMetric::Memory).peak(),
        peak_children: whole.value(RunMetric::Children).peak(),
        slot: runs.slot_of(&info.key),
    }
}

fn detail_view(opened: &RunDetail, moment: &Moment<'_>, hardware: &Hardware) -> RunDetailView {
    let RunRow { info, whole } = &*opened.run;
    let bars = opened.bars.as_ref();
    let window = bars.map_or((0, 0), |bars| bars.window);
    let chart = |metric: RunMetric| {
        let points = bars.map_or_else(Vec::new, |bars| points_of(bars, metric));
        RunChartView {
            metric,
            unit: unit_of(metric),
            scale_max: hardware.top_of(metric, info),
            latest: points.last().and_then(|point| point.mean),
            points,
            mean: whole.value(metric).mean(),
            peak: whole.value(metric).peak(),
        }
    };
    let user = info.uid.and_then(|uid| moment.users.name_of(uid));
    RunDetailView {
        info: info.clone(),
        user: user.map(str::to_owned),
        bar: bars.map_or(moment.session.process_bar, |bars| bars.bar),
        window_start_utc_ns: utc(window.0),
        window_end_utc_ns: utc(window.1),
        charts: RunMetric::ALL.map(chart).into(),
    }
}

/// The bars that hold `metric`.
fn points_of(bars: &Bars<RunBucket>, metric: RunMetric) -> Vec<HistoryPointView> {
    let held = bars.bars.iter().filter(|bar| bar.value(metric).count > 0);
    held.map(|bar| HistoryPointView {
        start_utc_ns: utc(bar.start_utc_ns),
        end_utc_ns: utc(bar.start_utc_ns.saturating_add(bars.step_ns)),
        mean: bar.value(metric).mean(),
        max: bar.value(metric).peak(),
    })
    .collect()
}

/// A time on the axis of the views, which starts in 1970.
fn utc(utc_ns: i64) -> u64 {
    u64::try_from(utc_ns).unwrap_or(0)
}

const fn unit_of(metric: RunMetric) -> Unit {
    match (metric, metric.gpu_slot()) {
        (_, Some((_, GpuFigure::Memory)))
        | (
            RunMetric::Memory | RunMetric::GpuMemory | RunMetric::ChildrenMemory | RunMetric::Swap,
            _,
        ) => Unit::Bytes,
        (_, Some(_)) | (RunMetric::Cpu | RunMetric::GpuUtilization | RunMetric::ChildrenCpu, _) => {
            Unit::Percent
        }
        (
            RunMetric::DiskRead
            | RunMetric::DiskWrite
            | RunMetric::HostNetworkReceive
            | RunMetric::HostNetworkTransmit,
            _,
        ) => Unit::BytesPerSecond,
        _ => Unit::Count,
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{
        Entity, EntityKind, MEMORY, SCOPE_GPU, SCOPE_SYSTEM, attributes, cpu_core,
    };
    use dgxtop_core::metric::Metric;
    use dgxtop_core::process_history::{EndCause, RunDetails, RunEnd};
    use dgxtop_core::process_model::TrackedProcess;
    use dgxtop_core::testing::{add, measured, put, test_process_key};
    use dgxtop_core::tiers::BarSize;
    use dgxtop_core::users::UserNames;

    use super::super::testkit::Stage;
    use super::*;

    const MINUTE: i64 = 60_000_000_000;
    /// UTC of the first minute.
    const START: i64 = 1_789_999_800_000_000_000;
    const RAM: f64 = 128e9;
    const VRAM: f64 = 16e9;

    /// Two CPUs, the RAM and `GPU 0`, an RTX 5080.
    fn stage(runs: Vec<RunRow>) -> Stage {
        let mut stage = Stage::new();
        let snapshot = &mut stage.snapshot;
        for core in 0..2 {
            add(
                snapshot,
                Entity::new(cpu_core(core), EntityKind::CpuCore, ""),
            );
        }
        let gpu = Entity::new("gpu:GPU-a", EntityKind::Gpu, "RTX 5080");
        add(snapshot, gpu.with(attributes::NVML_INDEX, "0"));
        let total = Metric::GpuMemoryFbTotal;
        put(snapshot, total, "gpu:GPU-a", SCOPE_GPU, measured(VRAM, 1));
        put(
            snapshot,
            Metric::MemoryTotal,
            MEMORY,
            SCOPE_SYSTEM,
            measured(RAM, 1),
        );
        stage.processes.runs = runs.into_iter().map(Arc::new).collect();
        stage.session.view = ViewKind::History;
        stage
    }

    fn view(stage: &Stage) -> ProcessHistoryView {
        let moment = stage.moment();
        runs_view(&moment, &moment.cells())
    }

    /// Samples of a minute from `start` on.
    fn bucket(start: i64, cpu: f64) -> RunBucket {
        let mut bucket = RunBucket::new(start);
        for _ in 0..30 {
            bucket.add(RunMetric::Cpu, Some(cpu));
            bucket.add(RunMetric::GpuMemory, Some(4e9));
            bucket.add(RunMetric::Memory, Some(3e9));
        }
        bucket
    }

    fn run(pid: i64, name: &str) -> RunRow {
        let mut whole = bucket(0, 50.0);
        whole.merge(&bucket(0, 100.0));
        RunRow {
            info: RunInfo {
                key: test_process_key(pid),
                name: name.to_owned(),
                command: String::new(),
                cwd: String::new(),
                uid: Some(1000),
                gpus: vec!["GPU 0".to_owned()],
                details: RunDetails::default(),
                started_utc_ns: START,
                last_seen_utc_ns: START + 2 * MINUTE,
                end: None,
            },
            whole,
        }
    }

    fn ended(mut run: RunRow, after_minutes: i64) -> RunRow {
        run.info.end = Some(RunEnd {
            utc_ns: START + after_minutes * MINUTE,
            cause: EndCause::OutOfMemory,
        });
        run
    }

    fn pids(view: &ProcessHistoryView) -> Vec<i32> {
        view.runs.iter().map(|run| run.key.pid.get()).collect()
    }

    /// A row has the figures of the whole run, its color and the card it
    /// ran on (D-122); a card that is gone leaves the label alone.
    #[test]
    fn rows_come_in_the_historys_order_with_figures_and_color() {
        let mut second = run(1, "train");
        second.info.gpus.push("GPU 7".to_owned());
        let mut stage = stage(vec![run(2, "serve"), second]);
        stage.processes.tracked = vec![TrackedProcess {
            slot: 2,
            key: test_process_key(1),
            pid: 1,
            name: "train".to_owned(),
            current: Vec::new(),
        }];
        let view = view(&stage);
        assert_eq!((pids(&view), view.more_runs), (vec![2, 1], 0));
        assert_eq!(view.cpu_scale, Some(200.0));
        let row = &view.runs[1];
        assert_eq!((row.slot, view.runs[0].slot), (Some(2), None));
        assert_eq!(row.gpu_names, ["RTX 5080", ""]);
        assert_eq!(row.peak_gpu_memory, Some(4e9));
        assert_eq!((row.mean_cpu, row.peak_memory), (Some(75.0), Some(3e9)));
        assert_eq!(row.peak_children, None, "never probed");
        assert_eq!(row.runtime_ns, 120_000_000_000);
    }

    /// The filter searches every run, not the newest that fit (D-113), and
    /// so does deleting them all, which leaves the running ones (D-128).
    #[test]
    fn the_filter_keeps_the_runs_whose_name_or_pid_hold_it() {
        let named = |pid| run(pid, if pid % 3 == 0 { "ComfyUI" } else { "py" });
        let runs = (1..=300).map(|pid| match pid {
            300 => named(pid),
            _ => ended(named(pid), 1),
        });
        let mut stage = stage(runs.collect());
        let all = view(&stage);
        assert_eq!((all.runs.len(), all.more_runs), (MAX_RUN_ROWS, 100));
        for (filter, first, count) in [("  comfyui ", 3, 100), ("249", 249, 1), ("none", 0, 0)] {
            filter.clone_into(&mut stage.session.filter);
            let kept = view(&stage);
            let shown = pids(&kept);
            assert_eq!(shown.first().copied().unwrap_or(0), first, "{filter}");
            assert_eq!(shown.len() + kept.more_runs, count, "{filter}");
        }
        let running = test_process_key(300);
        let every = ended_runs(&stage.processes, "");
        assert_eq!(every.len(), 299);
        assert!(!every.contains(&running));
        assert_eq!(ended_runs(&stage.processes, "comfyui").len(), 99);
    }

    /// A run that finished says what it was, how long it ran, the most
    /// memory it held and how it ended.
    #[test]
    fn a_finished_run_tells_what_it_was_and_how_it_ended() {
        let mut stage = stage(Vec::new());
        let run = ended(run(1, "train"), 6);
        stage.processes.finished = vec![Arc::new(run.clone())];
        let expected = FinishedRun {
            key: test_process_key(1),
            name: "train".to_owned(),
            runtime_ns: 360_000_000_000,
            peak_gpu_memory: Some(4e9),
            end: run.info.end.unwrap(),
            slot: None,
        };
        assert_eq!(finished_runs(&stage.processes), [expected]);
    }

    fn open(stage: &mut Stage, bars: Option<Bars<RunBucket>>) {
        stage.opened_run = Some(RunDetail {
            run: Arc::new(run(1, "train")),
            bars,
        });
    }

    #[test]
    fn an_opened_run_charts_everything_it_used_against_the_host() {
        let mut stage = stage(Vec::new());
        stage.users = UserNames::from_passwd("ada:x:1000:1000::/home/ada:/bin/sh\n");
        open(
            &mut stage,
            Some(Bars {
                bar: BarSize::OneMinute,
                step_ns: MINUTE,
                window: (START - 78 * MINUTE, START + 2 * MINUTE),
                bars: vec![bucket(START, 50.0), bucket(START + MINUTE, 100.0)],
            }),
        );
        let opened = view(&stage).opened.unwrap();
        assert_eq!(opened.user.as_deref(), Some("ada"));
        assert_eq!(opened.bar, BarSize::OneMinute, "the size Auto chose");
        let window = opened.window_end_utc_ns - opened.window_start_utc_ns;
        assert_eq!(window, 80 * 60_000_000_000);
        assert_eq!(opened.charts.len(), RunMetric::ALL.len());

        let chart = |metric: RunMetric| &opened.charts[metric.index()];
        let cpu = chart(RunMetric::Cpu);
        let means: Vec<Option<f64>> = cpu.points.iter().map(|point| point.mean).collect();
        assert_eq!(means, [Some(50.0), Some(100.0)]);
        assert_eq!(
            (cpu.latest, cpu.mean, cpu.peak),
            (Some(100.0), Some(75.0), Some(100.0))
        );
        for (metric, unit, top) in [
            (RunMetric::Cpu, Unit::Percent, Some(200.0)),
            (RunMetric::Memory, Unit::Bytes, Some(RAM)),
            (RunMetric::GpuUtilization, Unit::Percent, Some(100.0)),
            (RunMetric::GpuMemory, Unit::Bytes, Some(VRAM)),
            (RunMetric::DiskRead, Unit::BytesPerSecond, None),
            (RunMetric::Threads, Unit::Count, None),
            (RunMetric::Gpu0Device, Unit::Percent, Some(100.0)),
            (RunMetric::Gpu0Memory, Unit::Bytes, Some(VRAM)),
            // It used no second GPU.
            (RunMetric::Gpu1Memory, Unit::Bytes, None),
        ] {
            let chart = chart(metric);
            assert_eq!((chart.unit, chart.scale_max), (unit, top), "{metric:?}");
        }
        assert_eq!(chart(RunMetric::Threads).points, []);
    }

    /// Scales of GPUs that are gone are unknown, not those of the others.
    #[test]
    fn a_gpu_that_is_gone_leaves_a_chart_to_its_own_peak() {
        let stage = stage(Vec::new());
        let hardware = Hardware::of(&stage.moment().cells());
        let mut run = run(1, "train").info;
        for (gpus, utilization) in [(vec!["GPU 0", "GPU 7"], 200.0), (vec![], 100.0)] {
            run.gpus = gpus.into_iter().map(str::to_owned).collect();
            assert_eq!(hardware.top_of(RunMetric::GpuMemory, &run), None);
            let top = hardware.top_of(RunMetric::GpuUtilization, &run);
            assert_eq!(top, Some(utilization));
        }
    }

    #[test]
    fn a_run_without_a_sample_has_no_bars() {
        let mut stage = stage(Vec::new());
        open(&mut stage, None);
        let opened = view(&stage).opened.unwrap();
        assert_eq!((opened.bar, opened.window_end_utc_ns), (BarSize::Auto, 0));
        assert_eq!(opened.user, None, "nobody names its uid");
        assert!(opened.charts.iter().all(|chart| chart.points.is_empty()));
    }

    #[test]
    fn only_the_history_asks_for_the_run_that_is_opened() {
        let mut session = SessionState {
            view: ViewKind::History,
            selected_process: Some(test_process_key(1)),
            process_bar: BarSize::OneHour,
            ..SessionState::default()
        };
        let expected = RunRequest {
            key: test_process_key(1),
            bar: BarSize::OneHour,
            columns: usize::from(history_plot_columns(160)),
        };
        assert_eq!(run_request(&session, 160), Some(expected));
        assert_eq!(run_request(&session, 0).unwrap().columns, 1);
        session.selected_process = None;
        assert_eq!(run_request(&session, 160), None);
        session.selected_process = Some(test_process_key(1));
        session.view = ViewKind::Overview;
        assert_eq!(run_request(&session, 160), None);
    }
}
