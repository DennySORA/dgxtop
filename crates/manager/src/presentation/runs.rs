//! The Process History (D-76, D-77): the runs the filter keeps, and of the
//! one that is opened a chart of everything it used, against what the host
//! has of it.

use std::collections::BTreeMap;
use std::sync::Arc;

use dgxtop_core::bars::{Bar, SPARE_BARS};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{GpuFigure, RunInfo, RunMetric};
use dgxtop_core::process_model::{ProcessHistoryModel, RunRequest, RunRow};
use dgxtop_core::text::ProcessFilter;
use dgxtop_core::view::{
    FinishedRun, MAX_RUN_ROWS, ProcessHistoryView, RunChartView, RunDetailView, RunRowView,
    SessionState, history_bars,
};

use super::Moment;
use super::cells::Cells;
use super::cpu::logical_cpus;
use super::gpus::gpus;
use super::history_charts::{gpu_memory_total, ram_total};
use super::labels::label_text;
use crate::history::{OpenedRun, Present};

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

/// The run the screen shows, over as many bars as its plots have room for
/// on a terminal `columns` wide (D-77).
pub(crate) fn run_request(
    session: &SessionState,
    columns: u16,
    now: &Present,
) -> Option<RunRequest> {
    if session.view != ViewKind::History {
        return None;
    }
    Some(RunRequest {
        key: session.selected_process.clone()?,
        stretch: session.run,
        count: history_bars(columns),
        latest_s: now.latest_s(),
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
pub(super) fn finished_runs(moment: &Moment<'_>) -> Vec<FinishedRun> {
    let runs = moment.processes;
    let finished = |run: &Arc<RunRow>| {
        let end = run.info.end?;
        Some(FinishedRun {
            key: run.info.key.clone(),
            name: run.info.name.clone(),
            runtime_ns: run.info.runtime_ns(),
            cause: end.cause,
            ended_at: moment.time_of_day(end.utc_ns),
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
        peak_gpu_memory: whole.of(RunMetric::GpuMemory).peak(),
        mean_gpu_utilization: whole.of(RunMetric::GpuUtilization).mean(),
        mean_cpu: whole.of(RunMetric::Cpu).mean(),
        peak_memory: whole.of(RunMetric::Memory).peak(),
        peak_children: whole.of(RunMetric::Children).peak(),
        slot: runs.slot_of(&info.key),
    }
}

fn detail_view(opened: &OpenedRun, moment: &Moment<'_>, hardware: &Hardware) -> RunDetailView {
    let RunRow { info, whole } = &*opened.detail.run;
    let shows_all = !opened.axis.has_earlier() && !opened.axis.is_earlier();
    let chart = |metric: RunMetric| {
        let mut told = opened.detail.charts.iter();
        let bars = told.find(|(of, _)| *of == metric);
        let bars = bars.map_or(&[][..], |(_, bars)| bars);
        let mut shown = Bar::default();
        for bar in bars.iter().skip(SPARE_BARS) {
            shown.merge(bar);
        }
        let figures = if shows_all { *whole.of(metric) } else { shown };
        RunChartView {
            metric,
            unit: metric.unit(),
            scale_max: hardware.top_of(metric, info),
            means: bars.iter().map(Bar::mean).collect(),
            mean: figures.mean(),
            peak: figures.peak(),
        }
    };
    let user = info.uid.and_then(|uid| moment.users.name_of(uid));
    RunDetailView {
        info: info.clone(),
        user: user.map(str::to_owned),
        axis: opened.axis,
        charts: RunMetric::ALL.map(chart).into(),
        gpu_charts: opened.gpu_charts.clone(),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::bars::{BarSize, Stretch, Window};
    use dgxtop_core::entity::{
        Entity, EntityKind, MEMORY, SCOPE_GPU, SCOPE_SYSTEM, attributes, cpu_core,
    };
    use dgxtop_core::metric::{Metric, Unit};
    use dgxtop_core::process_history::{EndCause, RunDetails, RunEnd, RunFigures};
    use dgxtop_core::process_model::{RunDetail, TrackedProcess};
    use dgxtop_core::testing::{FakeClock, add, measured, put, test_process_key};
    use dgxtop_core::users::UserNames;
    use dgxtop_core::view::TimeAxis;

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

    /// What a process used that kept a CPU `cpu` percent busy for a minute.
    fn minute(cpu: f64) -> RunFigures {
        let mut minute = RunFigures::default();
        for (metric, level) in [
            (RunMetric::Cpu, cpu),
            (RunMetric::GpuMemory, 4e9),
            (RunMetric::Memory, 3e9),
        ] {
            minute.of_mut(metric).hold(60.0, level, level);
        }
        minute
    }

    fn run(pid: i64, name: &str) -> RunRow {
        let mut whole = minute(50.0);
        for metric in RunMetric::ALL {
            whole.of_mut(metric).merge(minute(100.0).of(metric));
        }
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

    /// A run that finished says what it was, how long it ran, and how and
    /// when it ended.
    #[test]
    fn a_finished_run_tells_what_it_was_and_how_it_ended() {
        let mut stage = stage(Vec::new());
        let run = ended(run(1, "train"), 6);
        stage.processes.finished = vec![Arc::new(run.clone())];
        let expected = FinishedRun {
            key: test_process_key(1),
            name: "train".to_owned(),
            runtime_ns: 360_000_000_000,
            cause: run.info.end.unwrap().cause,
            ended_at: "15:16".to_owned(),
            slot: None,
        };
        assert_eq!(finished_runs(&stage.moment()), [expected]);
    }

    #[test]
    fn an_opened_run_charts_everything_it_used_against_the_host() {
        let mut stage = stage(Vec::new());
        stage.users = UserNames::from_passwd("ada:x:1000:1000::/home/ada:/bin/sh\n");
        let window = Window::ending_at(0, 60, 80, 0);
        let mut cpu = vec![Bar::default(); 78];
        cpu.extend([50.0, 100.0].map(|cpu| *minute(cpu).of(RunMetric::Cpu)));
        let axis = TimeAxis {
            bar: BarSize::OneMinute,
            window,
            utc_offset_s: 0,
            recorded: (0, 119),
            came_ns: Some(7),
        };
        stage.opened_run = Some(OpenedRun {
            detail: RunDetail {
                run: Arc::new(run(1, "train")),
                bar: BarSize::OneMinute,
                window,
                lived: (0, 119),
                charts: vec![(RunMetric::Cpu, cpu)],
            },
            axis,
            gpu_charts: Vec::new(),
        });
        let opened = view(&stage).opened.unwrap();
        assert_eq!(opened.user.as_deref(), Some("ada"));
        assert_eq!(opened.axis, axis, "the size Auto chose");
        assert_eq!(opened.charts.len(), RunMetric::ALL.len());

        let chart = |metric: RunMetric| &opened.charts[metric.index()];
        let cpu = chart(RunMetric::Cpu);
        assert_eq!(cpu.means[77..], [None, Some(50.0), Some(100.0)]);
        assert_eq!((cpu.mean, cpu.peak), (Some(75.0), Some(100.0)));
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
        assert_eq!(chart(RunMetric::Threads).means, [], "never told");
        stage.users = UserNames::default();
        assert_eq!(view(&stage).opened.unwrap().user, None);
    }

    /// The mean and the peak are those of what shows: of the whole run once
    /// all of it does, even where its bars know less.
    #[test]
    fn the_figures_are_of_the_time_that_shows() {
        let mut stage = stage(Vec::new());
        let bar = |cpu| *minute(cpu).of(RunMetric::Cpu);
        let mut run = run(1, "train");
        run.whole = minute(30.0);
        let window = Window::ending_at(600, 60, 4, 0);
        let recorded = |from_s| TimeAxis {
            bar: BarSize::OneMinute,
            window,
            utc_offset_s: 0,
            recorded: (from_s, window.end_s() - 1),
            came_ns: None,
        };
        let detail = RunDetail {
            run: Arc::new(run),
            bar: BarSize::OneMinute,
            window,
            lived: (0, 600),
            charts: vec![(RunMetric::Cpu, [90.0, 90.0, 10.0, 20.0].map(bar).into())],
        };
        let mut figures = |axis| {
            let detail = detail.clone();
            stage.opened_run = Some(OpenedRun {
                detail,
                axis,
                gpu_charts: Vec::new(),
            });
            let cpu = &view(&stage).opened.unwrap().charts[RunMetric::Cpu.index()];
            (cpu.mean, cpu.peak)
        };
        let part = (Some(15.0), Some(20.0));
        assert_eq!(figures(recorded(0)), part, "not the two beyond the edge");
        assert_eq!(
            figures(recorded(window.end_s() - 60)),
            (Some(30.0), Some(30.0))
        );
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
    fn only_the_history_asks_for_the_run_that_is_opened() {
        let now = Present::of(&*FakeClock::new(1), 1_000);
        let mut session = SessionState {
            view: ViewKind::History,
            selected_process: Some(test_process_key(1)),
            run: Stretch {
                bar: BarSize::OneHour,
                until_s: Some(3),
            },
            ..SessionState::default()
        };
        let expected = RunRequest {
            key: test_process_key(1),
            stretch: session.run,
            count: history_bars(160),
            latest_s: now.latest_s(),
        };
        assert_eq!(run_request(&session, 160, &now), Some(expected));
        assert_eq!(run_request(&session, 0, &now).unwrap().count, 1);
        session.selected_process = None;
        assert_eq!(run_request(&session, 160, &now), None);
        session.selected_process = Some(test_process_key(1));
        session.view = ViewKind::Overview;
        assert_eq!(run_request(&session, 160, &now), None);
    }
}
