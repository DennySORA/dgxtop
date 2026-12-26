//! The Manager as the screen and the readers see it, turn by turn under a
//! clock of its own, and on a real thread where the thread is what counts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use dgxtop_core::action::{Actor, Refusal, Signal, StopOutcome, StopReport, StopRequest, Stopping};
use dgxtop_core::clock::{Grid, TimeProvider};
use dgxtop_core::commands::{About, Command, CommandResult, Setting, ViewKind};
use dgxtop_core::config::{Settings, Theme};
use dgxtop_core::entity::{CPU, Entity, EntityKind, HOST, SCOPE_HOST, attributes};
use dgxtop_core::identity::{Pid, ProcessKey, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::ports::{ControlCompletion, NullLogger, Refused, SessionPort, Wake};
use dgxtop_core::process_table::GpuUsageKind;
use dgxtop_core::reading::{
    AdapterId, Catalog, GpuProcess, GpuProcessList, ProcessFacts, ReadGroup, Readings, Source,
};
use dgxtop_core::schedule::{Beat, Delivery, Schedule, Wanted};
use dgxtop_core::testing::{self, FakeClock, test_process_key};
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{ReaderState, ReaderStatus, SessionState, Severity, ViewModel};
use dgxtop_history::History;

use crate::{Inbox, Manager, ManagerPorts, ManagerSetup, SessionHandle, StartSettings};

const SECOND: u64 = 1_000_000_000;
const GPU: &str = "gpu:GPU-a";

/// A Manager with everything around it in the test's hands.
struct Bench {
    manager: Manager,
    screen: SessionHandle,
    clock: Arc<FakeClock>,
    schedule: Arc<Schedule>,
    deliveries: Sender<Delivery>,
    completions: Sender<ControlCompletion>,
    probes: Receiver<()>,
    saved: Receiver<Settings>,
    stops: Receiver<StopRequest>,
    exports: Receiver<()>,
}

fn bench(start: StartSettings) -> Bench {
    let clock = FakeClock::new(1_000 * SECOND);
    bench_with(start, Arc::clone(&clock) as Arc<dyn TimeProvider>, clock)
}

fn bench_with(start: StartSettings, time: Arc<dyn TimeProvider>, clock: Arc<FakeClock>) -> Bench {
    let settings = start.in_force();
    let wanted = Wanted {
        interval_ms: settings.interval_ms,
        gpus: settings.gpu_enabled,
        gpu_details: false,
        system_details: false,
        processes: Vec::new(),
    };
    let schedule = Arc::new(Schedule::new(wanted, Grid::of(&*clock)));
    let host = testing::host();
    let boot = host.boot.clone();
    let inbox = Inbox::default();
    let (deliveries, completions) = (inbox.deliveries(), inbox.completions());
    let (probe, probes) = bounded(1);
    let (writer, saved) = unbounded();
    let (stops, stop_requests) = bounded(2);
    let (export, exports) = bounded(1);
    let (history, _keeper) = History::new(Arc::clone(&time), boot, false);
    let manager = Manager::new(
        ManagerSetup {
            actor: Actor {
                host_id: host.id.clone(),
                boot_id: host.boot.clone(),
                pid_namespace: host.pid_namespace.clone(),
                pid: 4000,
                uid: Some(1000),
                any_user: false,
            },
            host,
            adapters: vec![AdapterId::Procfs, AdapterId::Nvml],
            settings: start,
            users: UserNames::default(),
            utc_offset_s: 0,
        },
        ManagerPorts {
            history,
            clock: time,
            logger: Arc::new(NullLogger),
            inbox,
            schedule: Arc::clone(&schedule),
            probe: Some(probe),
            settings: Some(writer),
            stops,
            black_box: None,
            export: Some(export),
        },
    );
    Bench {
        screen: manager.session(),
        manager,
        clock,
        schedule,
        deliveries,
        completions,
        probes,
        saved,
        stops: stop_requests,
        exports,
    }
}

impl Bench {
    /// One with a GPU, both readers at work and the first model taken.
    fn at_work() -> Self {
        let mut bench = bench(StartSettings::default());
        let mut cpu = Catalog::default();
        let host = Entity::new(HOST, EntityKind::Host, "test");
        cpu.entities = vec![host.with(attributes::CLK_TCK, "100")];
        let busy = Series::new(Metric::CpuUtilizationTotal, CPU, SCOPE_HOST);
        cpu.add(Source::new("procfs:cpu", busy, ReadGroup::Cpu));
        let gpu = Entity::new(GPU, EntityKind::Gpu, "RTX");
        let gpus = Catalog {
            entities: vec![gpu.with(attributes::NVML_INDEX, "0")],
            ..Catalog::default()
        };
        for (adapter, catalog) in [(AdapterId::Procfs, cpu), (AdapterId::Nvml, gpus)] {
            bench.deliver(Delivery::Catalog(adapter, catalog));
            bench.deliver(Delivery::Status(ReaderStatus {
                state: ReaderState::Healthy,
                ..ReaderStatus::starting(adapter)
            }));
        }
        bench.turn();
        bench
    }

    fn turn(&mut self) -> Option<Arc<ViewModel>> {
        assert!(self.manager.turn());
        self.screen.take_model()
    }

    fn deliver(&self, delivery: Delivery) {
        self.deliveries.send(delivery).unwrap();
    }

    fn beat(&self, adapter: AdapterId, readings: Vec<Readings>) {
        let due_ns = self.clock.now_boot_ns();
        self.deliver(Delivery::Beat(Beat {
            adapter,
            due_ns,
            next_ns: due_ns + SECOND,
            readings,
        }));
    }

    /// Both readers' beat: the CPU is `busy` percent, and `pids` are on the
    /// GPU.
    fn read(&self, busy: f64, pids: &[i64]) {
        let now_ns = self.clock.now_boot_ns();
        let mut cpu = Readings::new(ReadGroup::Cpu, now_ns);
        cpu.level(0, Ok(Scalar::Real(busy)));
        let mut processes = Readings::new(ReadGroup::Process, now_ns);
        processes.processes = pids.iter().map(|pid| facts(*pid)).collect();
        let mut lists = Readings::new(ReadGroup::GpuProcess, now_ns);
        lists.gpu_lists = vec![GpuProcessList {
            gpu: GPU.into(),
            processes: Ok(pids.iter().map(|pid| on_gpu(*pid)).collect()),
        }];
        self.beat(AdapterId::Nvml, vec![lists]);
        self.beat(AdapterId::Procfs, vec![cpu, processes]);
    }

    /// The model right after `command`.
    fn command(&mut self, command: Command) -> Option<Arc<ViewModel>> {
        self.screen.submit(command).unwrap();
        self.turn()
    }

    fn show(&mut self, view: ViewKind) -> Arc<ViewModel> {
        let asked = SessionState {
            view,
            ..SessionState::default()
        };
        self.command(Command::Show(asked)).unwrap()
    }

    fn told(&self) -> Vec<(About, Severity, String)> {
        let results = self.screen.drain_results(usize::MAX).into_iter();
        let told = |result: CommandResult| (result.about, result.severity, result.text);
        results.map(told).collect()
    }

    /// The groups to read again since the edition `seen`.
    fn nudged(&self, seen: u64) -> Vec<ReadGroup> {
        self.schedule.look(seen).nudged
    }
}

fn on_gpu(pid: i64) -> GpuProcess {
    GpuProcess {
        pid: Pid::new(pid).unwrap(),
        usage: GpuUsageKind::Compute,
        memory_bytes: Some(1 << 30),
        utilization_percent: None,
        encoder_percent: None,
        decoder_percent: None,
    }
}

fn facts(pid: i64) -> ProcessFacts {
    ProcessFacts {
        pid: Pid::new(pid).unwrap(),
        start_ticks: test_process_key(pid).start_time_ticks,
        name: format!("job-{pid}"),
        command: String::new(),
        uid: Some(1000),
        state: Some('R'),
        cpu_ticks: 0,
        rss_bytes: Some(1 << 20),
        descendants: None,
    }
}

fn cpu(model: &ViewModel) -> Option<f64> {
    model.modules.cpu.as_ref()?.total.value_f64()
}

/// The first model is there before anything was read; then there is one for
/// each beat, however many readers it takes, and one when the user asks for
/// something.
#[test]
fn the_screen_changes_once_for_a_beat() {
    let mut bench = bench(StartSettings::default());
    let first = bench.turn().unwrap();
    assert_eq!((first.frame_revision, cpu(&first)), (1, None));
    assert!(bench.turn().is_none(), "nothing is new");

    let mut bench = Bench::at_work();
    bench.read(12.0, &[]);
    let model = bench.turn().unwrap();
    assert_eq!(cpu(&model), Some(12.0));
    assert_eq!(model.session.view, ViewKind::Overview);
    let shown = bench.show(ViewKind::GpuDetail);
    assert_eq!(shown.session.view, ViewKind::GpuDetail);
    assert!(bench.turn().is_none());

    // Without a beat the ages grow all the same, and another width of the
    // terminal is drawn at once.
    bench.clock.advance_ms(1_099);
    assert!(bench.turn().is_none());
    bench.clock.advance_ms(1);
    assert!(bench.turn().is_some());
    bench.screen.set_columns(200);
    assert!(bench.turn().is_some());
    assert!(bench.turn().is_none());
}

/// What somebody looks at is read, and the rest is not.
#[test]
fn the_readers_hear_what_is_wanted() {
    let mut bench = Bench::at_work();
    let wanted = |bench: &Bench| bench.schedule.look(0).wanted;
    for view in ViewKind::ALL {
        bench.show(view);
        assert_eq!(wanted(&bench).gpu_details, view == ViewKind::GpuDetail);
        assert_eq!(wanted(&bench).system_details, view == ViewKind::System);
    }
    bench.command(Command::Set(Setting::Interval(2_000)));
    let model = bench.command(Command::Set(Setting::GpuEnabled(false)));
    assert_eq!(model.unwrap().settings.interval_ms, 2_000);
    let now = wanted(&bench);
    assert_eq!((now.interval_ms, now.gpus), (2_000, false));

    bench.read(1.0, &[10]);
    bench.turn();
    assert_eq!(wanted(&bench).processes, [Pid::new(10).unwrap()]);
}

/// A change counts at once and is given out to be saved. What the screen
/// shows of it needs no words; what goes wrong with it does.
#[test]
fn a_changed_setting_counts_at_once_and_is_saved() {
    let mut bench = Bench::at_work();
    let model = bench.command(Command::Set(Setting::Theme(Theme::Green)));
    assert_eq!(model.unwrap().settings.theme, Theme::Green);
    assert_eq!(bench.saved.try_recv().unwrap().theme, Theme::Green);
    assert_eq!(bench.told(), []);

    let failed = ControlCompletion::SettingsSaved(Err("disk full".to_owned()));
    bench.completions.send(failed).unwrap();
    let model = bench.turn().unwrap();
    let trouble = "settings not saved: disk full".to_owned();
    assert_eq!(model.settings_trouble.as_ref(), Some(&trouble));
    assert_eq!(model.settings.theme, Theme::Green, "it counts in this run");
    assert_eq!(bench.told(), [(About::Setting, Severity::Error, trouble)]);
}

#[test]
fn a_trouble_with_the_settings_file_is_told_first() {
    let trouble = "the settings file is not JSON".to_owned();
    let bench = bench(StartSettings {
        trouble: Some(trouble.clone()),
        ..StartSettings::default()
    });
    assert_eq!(bench.told(), [(About::Setting, Severity::Warning, trouble)]);
}

/// The package is written by its worker, one at a time, and the user hears
/// where it is, or why there is none.
#[test]
fn a_report_is_written_by_its_worker() {
    let mut bench = Bench::at_work();
    bench.command(Command::Export);
    bench.command(Command::Export);
    assert_eq!(bench.exports.try_iter().count(), 1);
    assert_eq!(bench.told(), []);
    let file = "/home/u/dgxtop-reports/1".to_owned();
    for (written, severity) in [
        (Ok(file.clone()), Severity::Info),
        (Err("no room".to_owned()), Severity::Error),
    ] {
        let about = About::Export(written.clone().ok());
        let exported = ControlCompletion::Exported(written);
        bench.completions.send(exported).unwrap();
        bench.turn();
        let told = bench.told();
        assert_eq!((&told[0].0, told[0].1), (&about, severity));
        assert!(told[0].2.contains(&file) || told[0].2.ends_with("no room"));
    }
}

fn kill(target: &ProcessKey) -> Command {
    Command::StopProcess {
        target: target.clone(),
        signal: Signal::Sigkill,
    }
}

/// The request goes out with the rule in force; when nobody can take it,
/// the user hears that nothing was sent.
#[test]
fn a_process_is_ended_by_its_worker() {
    let mut bench = Bench::at_work();
    let target = test_process_key(42);
    bench.command(Command::Set(Setting::Stopping(Stopping::Force)));
    for _ in 0..3 {
        bench.command(kill(&target));
    }
    let request = bench.stops.try_recv().unwrap();
    assert_eq!(
        (&request.target, request.signal),
        (&target, Signal::Sigkill)
    );
    assert_eq!(
        (request.stopping, request.actor.pid),
        (Stopping::Force, 4000)
    );
    let text = "signal not sent to pid 42: too many processes are being ended";
    let refused = (About::Stop(target), Severity::Error, text.to_owned());
    assert_eq!(bench.told(), [refused]);
}

/// Every outcome is told in words. A process that is gone leaves the table
/// without waiting for the next beat (D-109).
#[test]
fn what_became_of_a_stop_is_told() {
    use Severity::{Error, Info, Warning};
    let mut bench = Bench::at_work();
    let gone = [ReadGroup::Process, ReadGroup::GpuProcess];
    for (outcome, severity, text, nudged) in [
        (
            StopOutcome::Sent,
            Info,
            "pid 42: signal sent (exit not observed)",
            &[][..],
        ),
        (
            StopOutcome::Exited,
            Info,
            "pid 42: exit observed",
            &gone[..],
        ),
        (
            StopOutcome::StillRunning,
            Warning,
            "pid 42: still running",
            &[][..],
        ),
        (
            StopOutcome::Refused(Refusal::Exited),
            Error,
            "signal not sent to pid 42: process already exited",
            &gone[..],
        ),
        (
            StopOutcome::Refused(Refusal::Init),
            Error,
            "signal not sent to pid 42: PID 1 is protected",
            &[][..],
        ),
    ] {
        let seen = bench.schedule.look(0).edition;
        let report = StopReport {
            target: test_process_key(42),
            signal: Signal::Sigterm,
            outcome,
        };
        bench
            .completions
            .send(ControlCompletion::Stop(report))
            .unwrap();
        bench.turn();
        let about = About::Stop(test_process_key(42));
        assert_eq!(bench.told(), [(about, severity, text.to_owned())]);
        let mut again = bench.nudged(seen);
        again.sort_unstable();
        let mut nudged = nudged.to_vec();
        nudged.sort_unstable();
        assert_eq!(again, nudged, "{text}");
    }
}

/// A process on a GPU is recorded and looked at more closely with each new
/// table. Its run ends with it, and then it can be deleted.
#[test]
fn the_runs_are_recorded_and_deleted() {
    let mut bench = Bench::at_work();
    let delete_all = |filter: &str| Command::DeleteAllRuns {
        filter: filter.to_owned(),
    };
    bench.show(ViewKind::History);
    for _ in 0..2 {
        bench.read(1.0, &[10, 11]);
        bench.turn();
        assert_eq!(bench.probes.try_iter().count(), 1);
        bench.clock.advance_ms(1_000);
    }
    let runs = |bench: &Bench| bench.manager.history.runs().runs.len();
    assert_eq!(runs(&bench), 2);
    let told = |bench: &mut Bench, command: Command| {
        bench.command(command);
        let mut told = bench.told();
        assert_eq!(told.len(), 1);
        told.remove(0).2
    };
    assert_eq!(told(&mut bench, delete_all("")), "no ended run to delete");
    for _ in 0..30 {
        bench.read(1.0, &[]);
        bench.turn();
        bench.clock.advance_ms(1_000);
    }
    let text = "deleted 1 run from the Process History";
    assert_eq!(told(&mut bench, delete_all("job-11")), text);
    let run = bench.manager.history.runs().runs[0].info.key.clone();
    assert_eq!(run.pid.get(), 10);
    assert_eq!(told(&mut bench, Command::DeleteRuns(vec![run])), text);
    assert_eq!(runs(&bench), 0);
}

/// A live chart begins with what was recorded before, so another interval
/// empties none (D-174).
#[test]
fn a_new_interval_keeps_the_live_charts() {
    let mut bench = Bench::at_work();
    let chart = |model: &ViewModel| -> Vec<Option<f32>> {
        let cpu = model.modules.cpu.as_ref().unwrap();
        cpu.utilization_trend.steps.clone()
    };
    let beat = |bench: &mut Bench, busy: f64| {
        bench.clock.advance_ms(1_000);
        bench.read(busy, &[10]);
        chart(&bench.turn().unwrap())
    };
    for _ in 0..20 {
        beat(&mut bench, 40.0);
    }
    bench.command(Command::Set(Setting::Interval(500)));
    let steps = beat(&mut bench, 60.0);
    let told = steps.iter().filter(|step| **step == Some(40.0)).count();
    assert!(told > 18 * 8, "eight steps a second now: {steps:?}");
}

/// The history view has its charts in the frame that answers the key.
#[test]
fn the_history_is_drawn_at_once() {
    let mut bench = Bench::at_work();
    bench.read(12.0, &[]);
    bench.turn();
    let history = bench.show(ViewKind::History).modules.history.clone();
    let charts = &history.unwrap().charts;
    assert_eq!(charts.len(), 1);
    assert_eq!(charts[0].series.metric, Metric::CpuUtilizationTotal);
    let model = bench.show(ViewKind::Overview);
    assert!(model.modules.history.is_none());
}

/// What was asked for right before the quit still happens: `F9`, `y` and
/// `q` pressed at once. Then a command is refused instead of waiting.
#[test]
fn what_was_asked_before_the_quit_still_happens() {
    let bench = bench(StartSettings::default());
    let screen = bench.screen.clone();
    screen
        .submit(Command::Set(Setting::Interval(2_000)))
        .unwrap();
    screen.submit(kill(&test_process_key(42))).unwrap();
    bench.manager.shutdown_trigger().trigger("test");
    let manager = bench.manager;
    thread::spawn(move || manager.run()).join().unwrap();
    // The writer hears that nothing follows.
    let intervals: Vec<u32> = bench.saved.iter().map(|saved| saved.interval_ms).collect();
    assert_eq!(intervals, [2_000]);
    assert_eq!(bench.stops.iter().count(), 1);
    assert!(screen.shutdown_requested());
    let late = screen.submit(Command::Set(Setting::Interval(1_000)));
    assert_eq!(late, Err(Refused::Stopped));
}

/// A clock that breaks on demand.
struct BreakingClock(AtomicBool);

impl TimeProvider for BreakingClock {
    fn now_boot_ns(&self) -> u64 {
        assert!(!self.0.load(Ordering::Relaxed), "injected failure");
        SECOND
    }

    fn now_utc_ns(&self) -> i128 {
        testing::UTC_ON_A_WHOLE_MINUTE_NS
    }
}

/// The screen may not show a frozen view of a Manager that is gone.
#[test]
fn a_manager_that_breaks_takes_the_screen_with_it() {
    let time = Arc::new(BreakingClock(AtomicBool::new(false)));
    let clock = FakeClock::new(SECOND);
    let bench = bench_with(StartSettings::default(), Arc::clone(&time) as _, clock);
    let (screen, manager) = (bench.screen, bench.manager);
    assert!(!screen.shutdown_requested());
    time.0.store(true, Ordering::Relaxed);
    assert!(thread::spawn(move || manager.run()).join().is_err());
    assert!(screen.shutdown_requested());
}

/// Tells the test that the screen was woken.
struct Woken(Sender<()>);

impl Wake for Woken {
    fn wake(&self) {
        self.0.send(()).unwrap();
    }
}

/// The thread sleeps between two beats, and not through what arrives.
#[test]
fn the_thread_wakes_for_what_arrives() {
    const PATIENCE: Duration = Duration::from_secs(20);
    let bench = Bench::at_work();
    let (screen, manager) = (bench.screen.clone(), bench.manager);
    let stop = manager.shutdown_trigger();
    let (woken, wakes) = unbounded();
    screen.wake_with(Arc::new(Woken(woken)));
    let thread = thread::spawn(move || manager.run());
    let asked = SessionState {
        view: ViewKind::Settings,
        ..SessionState::default()
    };
    screen.submit(Command::Show(asked)).unwrap();
    wakes.recv_timeout(PATIENCE).unwrap();
    let shown = screen.take_model().unwrap();
    assert_eq!(shown.session.view, ViewKind::Settings);
    screen.set_columns(200);
    wakes.recv_timeout(PATIENCE).unwrap();
    stop.trigger("test");
    thread.join().unwrap();
}
