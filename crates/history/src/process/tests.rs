//! From the process tables and the probes to the runs, to the file and back.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use dgxtop_core::entity::{self, Entity, EntityKind, attributes};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{
    EndCause, GpuFigure, MAX_LISTED_RUNS, MAX_LIVE_RUNS, RunBucket, RunDetails, RunEnd, RunInfo,
    RunMetric,
};
use dgxtop_core::process_model::RunRow;
use dgxtop_core::process_probe::{ExitStatus, IoCounters, ProbeLiveness, ProbeReading};
use dgxtop_core::process_table::{ProcessDescendants, ProcessRow, ProcessTable};
use dgxtop_core::testing::{
    self, FakeClock, MemoryLogger, gpu_process, measured, process_table, put, test_process_key,
};
use dgxtop_core::tiers::{BarSize, Bars};

use super::*;

const SECOND: u64 = 1_000_000_000;
const MINUTE: i64 = 60_000_000_000;
const GIB: u64 = 1 << 30;
const GPU_A: &str = "gpu:GPU-aaaa";
const GPU_B: &str = "gpu:GPU-bbbb";
/// When the tests' host booted, on a ten-minute boundary.
const BOOT_UTC: i64 = 1_789_999_800_000_000_000;

/// `second` seconds after the boot.
fn utc(second: u64) -> i64 {
    BOOT_UTC + i64::try_from(second * SECOND).unwrap()
}

/// The host at `read_ns`: 100 clock ticks a second, and two GPUs in NVML's
/// order, the first at 90 %, the second at 30 %.
fn snapshot(read_ns: u64, table: ProcessTable) -> Snapshot {
    let mut snapshot = testing::snapshot();
    let host = Entity::new(entity::HOST, EntityKind::Host, "host");
    let host = host.with(attributes::CLK_TCK, "100");
    snapshot.entities.insert(host.id.clone(), host);
    for (gpu, index, percent) in [(GPU_A, "0", 90.0), (GPU_B, "1", 30.0)] {
        let part = Entity::new(gpu, EntityKind::Gpu, "NVIDIA GB10");
        let part = part.with(attributes::NVML_INDEX, index);
        snapshot.entities.insert(part.id.clone(), part);
        let (metric, busy) = (Metric::GpuUtilizationCompute, measured(percent, read_ns));
        put(&mut snapshot, metric, gpu, entity::SCOPE_GPU, busy);
    }
    snapshot.processes = table;
    snapshot
}

/// A history whose clock the tests move, in seconds since the boot.
struct Rig {
    history: ProcessHistory,
    clock: Arc<FakeClock>,
}

impl Rig {
    fn new() -> Self {
        Self::started_at(0, false)
    }

    fn started_at(second: u64, kept_on_disk: bool) -> Self {
        let clock = FakeClock::new(0);
        clock.step_utc_ns(BOOT_UTC - i64::try_from(clock.now_utc_ns()).unwrap());
        clock.advance_ns(second * SECOND);
        let boot = testing::host().boot;
        Self {
            history: ProcessHistory::new(clock.clone(), boot, 0, kept_on_disk),
            clock,
        }
    }

    /// Starts on top of what a file held.
    fn open(&self, stored: Vec<StoredRun>) {
        self.history.open(stored, Now::of(self.clock.as_ref()));
    }

    fn wait_until(&self, second: u64) {
        let ahead = (second * SECOND).saturating_sub(self.clock.now_boot_ns());
        self.clock.advance_ns(ahead);
    }

    /// Shows the history `table` at `second`.
    fn show(&self, second: u64, table: ProcessTable) -> bool {
        self.wait_until(second);
        self.history.record(&snapshot(second * SECOND, table))
    }

    /// The table that lists `rows` at `second`.
    fn list(&self, second: u64, rows: Vec<ProcessRow>) -> bool {
        self.show(second, process_table(second * SECOND, rows))
    }

    /// The same, of a host with more processes than a table holds.
    fn list_cut(&self, second: u64, rows: Vec<ProcessRow>) {
        let mut table = process_table(second * SECOND, rows);
        table.truncated = true;
        self.show(second, table);
    }

    /// Hands over what a probe read at `second`.
    fn probe(&self, second: u64, oom_kills: Option<u64>, readings: Vec<ProbeReading>) {
        self.wait_until(second);
        self.history.take_probe(&ProbeReport {
            readings,
            oom_kills,
            read_boot_ns: second * SECOND,
        });
    }

    /// A signal dgxtop sent now.
    fn signal(&self, pid: i64, signal: Signal) {
        self.history.note_signal(&key(pid), signal);
    }

    fn listed(&self) -> Vec<i32> {
        let model = self.history.latest();
        model
            .runs
            .iter()
            .map(|run| run.info.key.pid.get())
            .collect()
    }

    fn run(&self, pid: i64) -> Arc<RunRow> {
        let model = self.history.latest();
        let run = model.runs.iter().find(|run| run.info.key == key(pid));
        Arc::clone(run.unwrap())
    }

    fn ended(&self, pid: i64) -> Option<EndCause> {
        self.run(pid).info.end.map(|end| end.cause)
    }

    fn bars(&self, pid: i64, bar: BarSize) -> Bars<RunBucket> {
        let request = RunRequest {
            key: key(pid),
            bar,
            columns: 80,
        };
        self.history.run(&request).unwrap().bars.unwrap()
    }
}

fn key(pid: i64) -> ProcessKey {
    test_process_key(pid)
}

/// A training job at 50 % CPU with 2 GiB of RAM and 4 GiB of GPU 0.
fn train(pid: i64) -> ProcessRow {
    let mut row = gpu_process(pid, "acme_llm.train", &[(GPU_A, Some(4 * GIB))]);
    row.cpu_percent = Some(50.0);
    row.rss_bytes = Some(2 * GIB);
    row.command = "python -m acme_llm.train".to_owned();
    row
}

fn reading(pid: i64, liveness: ProbeLiveness) -> ProbeReading {
    ProbeReading {
        liveness,
        ..ProbeReading::gone(key(pid))
    }
}

/// A run the file holds, last seen `last_seen` seconds after the boot.
fn stored(pid: i64, last_seen: u64, end: Option<EndCause>) -> StoredRun {
    let mut minute = RunBucket::new(Tier::OneMinute.align(utc(last_seen), 0));
    minute.add(RunMetric::Cpu, Some(50.0));
    let cause = |cause| RunEnd {
        utc_ns: utc(last_seen),
        cause,
    };
    StoredRun {
        info: RunInfo {
            key: key(pid),
            name: "acme_llm.eval".to_owned(),
            command: String::new(),
            cwd: String::new(),
            uid: None,
            gpus: vec!["GPU 0".to_owned()],
            details: RunDetails::default(),
            started_utc_ns: utc(0),
            last_seen_utc_ns: utc(last_seen),
            end: end.map(cause),
        },
        buckets: vec![(Tier::OneMinute, minute)],
    }
}

/// A GPU process becomes a run with its start placed on the wall clock; a
/// process without a GPU is not followed.
#[test]
fn gpu_processes_become_runs_with_their_start_time() {
    let rig = Rig::new();
    rig.list(100, vec![train(9), gpu_process(10, "bash", &[])]);
    assert_eq!(rig.listed(), vec![9]);
    let info = &rig.run(9).info;
    assert!(info.is_live());
    // Start ticks 7 at 100 per second: 70 ms after the boot.
    assert_eq!(info.started_utc_ns, BOOT_UTC + 70_000_000);
    assert_eq!(info.last_seen_utc_ns, utc(100));
    assert_eq!(info.gpus, vec!["GPU 0".to_owned()]);
    assert_eq!(info.command, "python -m acme_llm.train");
}

/// A run keeps each GPU it uses apart, in the order it first used them
/// (D-120): its utilization and memory there, and the GPU's own
/// utilization, which stands in where the driver samples no process. A GPU
/// used later takes the next place and moves none; the sums cover all.
#[test]
fn each_gpu_of_a_run_keeps_its_own_figures() {
    let rig = Rig::new();
    let mut first = gpu_process(9, "train", &[(GPU_B, Some(2 * GIB))]);
    first.gpus[0].utilization_percent = Some(25.0);
    rig.list(1, vec![first]);
    // Then on GPU 0 too, whose driver samples no process.
    let mut both = gpu_process(
        9,
        "train",
        &[(GPU_A, Some(4 * GIB)), (GPU_B, Some(2 * GIB))],
    );
    both.gpus[1].utilization_percent = Some(25.0);
    rig.list(2, vec![both]);
    let run = rig.run(9);
    assert_eq!(run.info.gpus, vec!["GPU 1".to_owned(), "GPU 0".to_owned()]);
    let figures = |slot| {
        GpuFigure::ALL.map(|figure| {
            let metric = RunMetric::of_gpu(slot, figure).unwrap();
            run.whole.value(metric).mean()
        })
    };
    let gib = |count: u64| Some((count * GIB).to_f64_lossy());
    assert_eq!(figures(0), [Some(25.0), gib(2), Some(30.0)]);
    assert_eq!(figures(1), [None, gib(4), Some(90.0)]);
    assert_eq!(run.whole.value(RunMetric::GpuMemory).peak(), gib(6));
}

/// Every sample is in the run's figures and in its bars, of its
/// descendants too (D-79); what was not read leaves no value.
#[test]
fn samples_add_up_to_the_figures_and_the_bars() {
    let rig = Rig::new();
    for second in 1..=130 {
        let mut row = train(9);
        row.cpu_percent = Some(if second % 2 == 0 { 100.0 } else { 0.0 });
        row.descendants = (second == 1).then_some(ProcessDescendants {
            processes: 3,
            cpu_percent: Some(150.0),
            rss_bytes: Some(GIB),
        });
        rig.list(second, vec![row]);
        let whole = rig.run(9).whole;
        assert_eq!(u64::from(whole.value(RunMetric::Cpu).count), second);
    }
    let whole = rig.run(9).whole;
    assert_eq!(whole.value(RunMetric::Cpu).mean(), Some(50.0));
    assert_eq!(whole.value(RunMetric::Cpu).peak(), Some(100.0));
    assert_eq!(whole.value(RunMetric::Children).count, 1);
    assert_eq!(whole.value(RunMetric::Children).mean(), Some(3.0));
    assert_eq!(whole.value(RunMetric::ChildrenCpu).mean(), Some(150.0));
    let gib = |count: u64| Some((count * GIB).to_f64_lossy());
    assert_eq!(whole.value(RunMetric::ChildrenMemory).mean(), gib(1));
    assert_eq!(whole.value(RunMetric::Memory).mean(), gib(2));
    assert_eq!(whole.value(RunMetric::DiskRead).mean(), None, "no probe");

    let minutes = rig.bars(9, BarSize::Auto);
    assert_eq!(minutes.bar, BarSize::OneMinute, "all of it, that finely");
    let counts = minutes.bars.iter().map(|bar| {
        let minute = (bar.start_utc_ns - BOOT_UTC) / MINUTE;
        (minute, bar.value(RunMetric::Cpu).count)
    });
    assert_eq!(counts.collect::<Vec<_>>(), vec![(0, 59), (1, 60), (2, 11)]);
    let mut merged = RunBucket::new(0);
    minutes.bars.iter().for_each(|bar| merged.merge(bar));
    assert_eq!(merged, whole);
    let hours = rig.bars(9, BarSize::OneHour);
    assert_eq!(hours.window.1 - hours.window.0, 80 * 60 * MINUTE);
    assert_eq!(hours.bars[0].value(RunMetric::Cpu).count, 130);
}

/// The probe's texts replace the table's short command line once, and its
/// details are read with them. What it read becomes the next samples'
/// values, the rates against the reading before it (D-79).
#[test]
fn a_probe_gives_the_texts_once_and_the_next_samples_their_values() {
    let rig = Rig::new();
    let read = |mebibytes: u64| {
        Some(IoCounters {
            read_bytes: mebibytes << 20,
            write_bytes: 0,
        })
    };
    rig.list(1, vec![train(9)]);
    assert!(rig.history.probe_targets()[0].with_text);
    let details = RunDetails {
        parent_pid: Some(7),
        parent_name: "torchrun".to_owned(),
        nice: Some(0),
        ..RunDetails::default()
    };
    let mut first = reading(9, ProbeLiveness::Running);
    first.command = Some("python -m acme_llm.train --data /srv/acme".to_owned());
    first.cwd = Some("/home/u/code/acme-llm".to_owned());
    first.details = Some(details.clone());
    first.threads = Some(24);
    first.io = read(10);
    rig.probe(1, None, vec![first]);
    assert!(!rig.history.probe_targets()[0].with_text, "read once");
    rig.list(2, vec![train(9)]);
    let second = ProbeReading {
        command: Some("other".to_owned()),
        threads: Some(30),
        io: read(14),
        ..reading(9, ProbeLiveness::Running)
    };
    rig.probe(3, None, vec![second]);
    rig.list(4, vec![train(9)]);
    rig.probe(5, None, vec![reading(9, ProbeLiveness::Gone)]);
    let run = rig.run(9);
    assert!(run.info.command.ends_with("--data /srv/acme"));
    assert_eq!(run.info.cwd, "/home/u/code/acme-llm");
    assert_eq!(run.info.details, details);
    let threads = run.whole.value(RunMetric::Threads);
    assert_eq!((threads.count, threads.mean()), (2, Some(27.0)));
    let disk = run.whole.value(RunMetric::DiskRead);
    let two_mebibytes = f64::from(2 << 20);
    assert_eq!((disk.count, disk.mean()), (1, Some(two_mebibytes)));
}

/// A run ends as its probe says: dgxtop's own signal first, a zombie's
/// status, the OOM killer while the kernel's count rises, else not visible.
#[test]
fn runs_end_with_the_cause_the_probe_shows() {
    let rig = Rig::new();
    rig.list(1, (1..=5).map(train).collect());
    rig.probe(1, Some(4), Vec::new());
    rig.signal(1, Signal::Sigterm);
    rig.list(2, Vec::new());
    assert_eq!(rig.history.probe_targets().len(), 5, "the lost ones too");
    let zombie = |status| ProbeLiveness::Zombie(Some(status));
    let readings = vec![
        reading(1, ProbeLiveness::Gone),
        reading(2, zombie(ExitStatus::Signaled(15))),
        reading(3, zombie(ExitStatus::Exited(2))),
        reading(4, ProbeLiveness::Gone),
    ];
    rig.probe(2, Some(4), readings);
    let by_dgxtop = EndCause::SignaledByDgxtop(Signal::Sigterm);
    assert_eq!(rig.ended(1), Some(by_dgxtop));
    assert_eq!(rig.ended(2), Some(EndCause::Signal(15)));
    assert_eq!(rig.ended(3), Some(EndCause::Exit(2)));
    assert_eq!(rig.ended(4), Some(EndCause::NotVisible));
    assert_eq!(rig.ended(5), None, "not probed yet");
    rig.probe(3, Some(5), vec![reading(5, ProbeLiveness::Gone)]);
    let oom = RunEnd {
        utc_ns: utc(3),
        cause: EndCause::OutOfMemory,
    };
    assert_eq!(rig.run(5).info.end, Some(oom));
    assert_eq!(rig.history.probe_targets(), Vec::new());
}

/// The probe reads the process itself, after the table: it ends a run the
/// table still lists, and on a busy host whose tables are all cut short.
#[test]
fn the_probe_decides_whether_a_run_ended() {
    let rig = Rig::new();
    rig.list_cut(1, vec![train(1), train(2), train(3)]);
    let readings = vec![
        reading(1, ProbeLiveness::Zombie(None)),
        reading(2, ProbeLiveness::Gone),
        reading(3, ProbeLiveness::Running),
    ];
    rig.probe(1, None, readings);
    let ended = [1, 2, 3].map(|pid| rig.ended(pid));
    let not_visible = Some(EndCause::NotVisible);
    assert_eq!(ended, [not_visible, not_visible, None]);
}

/// Without a probe's answer a run the tables lost ends after ten seconds; a
/// table cut short says nothing of the processes it left out, and a run
/// listed again never ended.
#[test]
fn lost_runs_end_after_the_grace_unless_the_table_was_cut() {
    let rig = Rig::new();
    rig.list(1, vec![train(1)]);
    rig.list_cut(30, Vec::new());
    rig.list(31, Vec::new());
    rig.list(40, Vec::new());
    assert_eq!(rig.ended(1), None, "9 s");
    rig.list(41, Vec::new());
    assert_eq!(rig.ended(1), Some(EndCause::NotVisible));
    rig.list(42, vec![train(1)]);
    assert_eq!(rig.ended(1), None);
    assert_eq!(rig.run(1).whole.value(RunMetric::Cpu).count, 2);
}

#[test]
fn a_signal_long_before_the_end_is_not_its_cause() {
    let rig = Rig::new();
    rig.list(1, vec![train(1)]);
    rig.signal(1, Signal::Sigterm);
    rig.probe(100, None, vec![reading(1, ProbeLiveness::Gone)]);
    assert_eq!(rig.ended(1), Some(EndCause::NotVisible));
}

/// A run the file kept goes on when the tables list it, cut short or not;
/// one that is gone ended while dgxtop was off, and an earlier boot's with
/// that boot, each when it was last seen.
#[test]
fn restored_runs_go_on_or_ended_meanwhile() {
    let rig = Rig::started_at(100, true);
    let mut old_boot = stored(3, 50, None);
    old_boot.info.key.boot_id = "boot-before".into();
    let old_key = old_boot.info.key.clone();
    rig.open(vec![stored(1, 50, None), stored(2, 60, None), old_boot]);
    for second in 101..130 {
        rig.list_cut(second, vec![train(1)]);
    }
    rig.probe(130, None, vec![reading(2, ProbeLiveness::Gone)]);
    assert_eq!(rig.ended(1), None);
    let cpu = rig.run(1).whole;
    assert_eq!(
        cpu.value(RunMetric::Cpu).count,
        1 + 29,
        "on top of the file's"
    );
    let away = RunEnd {
        utc_ns: utc(60),
        cause: EndCause::WhileAway,
    };
    assert_eq!(rig.run(2).info.end, Some(away));
    let model = rig.history.latest();
    let old = model.runs.iter().find(|run| run.info.key == old_key);
    let restarted = RunEnd {
        utc_ns: utc(50),
        cause: EndCause::HostRestarted,
    };
    assert_eq!(old.unwrap().info.end, Some(restarted));
}

/// At most the live-run limit is followed at once.
#[test]
fn runs_are_bounded() {
    let rig = Rig::new();
    let more = i64::try_from(MAX_LIVE_RUNS).unwrap() + 3;
    rig.list(1, (1..=more).map(train).collect());
    assert_eq!(rig.listed().len(), MAX_LIVE_RUNS);
    assert_eq!(rig.history.probe_targets().len(), MAX_LIVE_RUNS);
}

/// The running runs come first, however long ago they started, then the
/// ended ones, each part the latest start first (D-115).
#[test]
fn running_runs_come_first() {
    let rig = Rig::started_at(100, true);
    let ended = [(2, 30), (3, 40)].map(|(pid, started)| {
        let mut run = stored(pid, 50, Some(EndCause::Exit(0)));
        run.info.started_utc_ns = utc(started);
        run
    });
    rig.open(ended.into());
    let mut later = train(4);
    later.key.start_time_ticks = 9_000;
    rig.list(101, vec![train(1), later]);
    assert_eq!(rig.listed(), vec![4, 1, 3, 2]);
}

/// The same table in a later snapshot is taken once, and a list nobody
/// changed is not made again.
#[test]
fn a_table_is_taken_once() {
    let rig = Rig::new();
    assert!(!rig.show(0, ProcessTable::default()), "no table yet");
    assert!(rig.list(1, vec![train(9)]));
    let model = rig.history.latest();
    assert!(!rig.list(1, vec![train(9)]));
    rig.probe(2, None, vec![reading(8, ProbeLiveness::Gone)]);
    rig.history.delete(&[key(9)]);
    assert!(Arc::ptr_eq(&model, &rig.history.latest()));
    assert!(rig.list(2, vec![train(9)]));
    assert_eq!(rig.run(9).whole.value(RunMetric::Cpu).count, 2);
    assert_eq!(rig.history.latest().tracked.len(), 1, "it holds a color");
}

/// The GPUs' process lists may arrive after the processes they are joined
/// with: what each process holds follows them at once, and its run still
/// takes one sample of the reading.
#[test]
fn lists_that_arrive_later_change_what_a_process_holds_now() {
    let rig = Rig::new();
    let holding = |gib: u64| {
        let row = gpu_process(9, "train", &[(GPU_A, Some(gib * GIB))]);
        let mut table = process_table(SECOND, vec![row]);
        table.gpu_listed_bytes = vec![(GPU_A.into(), (gib + 1) * GIB)];
        table
    };
    assert!(rig.show(1, holding(4)));
    assert!(!rig.show(1, holding(6)), "the same processes");
    let model = rig.history.latest();
    assert!(!rig.show(1, holding(6)));
    assert!(Arc::ptr_eq(&model, &rig.history.latest()));
    assert_eq!(model.tracked[0].current, [(GPU_A.into(), 6 * GIB)]);
    assert_eq!(model.other_gpu_bytes, [(GPU_A.into(), GIB)]);
    let memory = *rig.run(9).whole.value(RunMetric::GpuMemory);
    assert_eq!(
        (memory.count, memory.mean()),
        (1, Some((4 * GIB).to_f64_lossy()))
    );
}

/// A run of five minutes that ends while dgxtop watches is worth a word;
/// not a short one, and not one that had ended before.
#[test]
fn long_runs_that_end_are_finished_runs() {
    let rig = Rig::started_at(400, true);
    let before = stored(5, 390, Some(EndCause::Exit(0)));
    rig.open(vec![before, stored(6, 390, None)]);
    let mut short = train(1);
    short.key.start_time_ticks = 38_000;
    let short_key = short.key.clone();
    rig.list(401, vec![short, train(2), train(3)]);
    let mut readings = [3, 2, 6].map(|pid| reading(pid, ProbeLiveness::Gone));
    rig.probe(402, None, vec![readings[0].clone()]);
    readings[0].key = short_key;
    rig.probe(403, None, readings.into());
    let model = rig.history.latest();
    let finished: Vec<i32> = model
        .finished
        .iter()
        .map(|run| run.info.key.pid.get())
        .collect();
    assert_eq!(finished, vec![3, 2], "the last one to end comes last");
}

/// A deletion (D-108) takes the ended runs asked for from the list at once;
/// one still running stays.
#[test]
fn a_deletion_takes_the_ended_runs_asked_for() {
    let rig = Rig::new();
    rig.list(1, vec![train(1), train(2), train(3)]);
    let ended = [1, 3].map(|pid| reading(pid, ProbeLiveness::Gone));
    rig.probe(2, None, ended.into());
    rig.history.delete(&[key(1), key(2), key(7)]);
    assert_eq!(rig.listed(), vec![2, 3]);
    let request = RunRequest {
        key: key(1),
        bar: BarSize::Auto,
        columns: 80,
    };
    assert_eq!(rig.history.run(&request), None);
}

/// The clock set back runs over the same time again: what the runs hold of
/// it goes, and new samples are taken at once.
#[test]
fn a_clock_set_back_does_not_stop_the_recording() {
    let rig = Rig::new();
    rig.list(1, vec![train(1)]);
    rig.list(1_000, vec![train(1)]);
    rig.clock.step_utc_ns(-10 * MINUTE);
    rig.list(1_001, vec![train(1)]);
    let minutes = rig.bars(1, BarSize::OneMinute).bars;
    let starts = minutes
        .iter()
        .map(|bar| (bar.start_utc_ns - BOOT_UTC) / MINUTE);
    assert_eq!(starts.collect::<Vec<_>>(), vec![0, 6]);
}

/// The runs' file, as the store keeps it.
#[derive(Default)]
struct File {
    runs: Mutex<BTreeMap<ProcessKey, StoredRun>>,
    fails: AtomicBool,
}

impl File {
    fn with(runs: impl IntoIterator<Item = StoredRun>) -> Arc<Self> {
        let runs = runs.into_iter().map(|run| (run.info.key.clone(), run));
        Arc::new(Self {
            runs: Mutex::new(runs.collect()),
            fails: AtomicBool::new(false),
        })
    }

    fn holds(&self) -> Vec<i32> {
        let runs = self.runs.lock().unwrap();
        runs.keys().map(|key| key.pid.get()).collect()
    }

    fn minutes(&self, pid: i64) -> Vec<(i64, u32)> {
        let runs = self.runs.lock().unwrap();
        runs[&key(pid)]
            .buckets
            .iter()
            .filter(|(tier, _)| *tier == Tier::OneMinute)
            .map(|(_, bucket)| {
                let minute = (bucket.start_utc_ns - BOOT_UTC) / MINUTE;
                (minute, bucket.value(RunMetric::Cpu).count)
            })
            .collect()
    }

    fn answer(&self) -> Result<(), InfraError> {
        if self.fails.load(Ordering::SeqCst) {
            return Err(InfraError::Database("disk full".to_owned()));
        }
        Ok(())
    }
}

struct Store(Arc<File>);

impl ProcessHistoryStore for Store {
    fn load(&mut self) -> Result<Vec<StoredRun>, InfraError> {
        self.0.answer()?;
        Ok(self.0.runs.lock().unwrap().values().cloned().collect())
    }

    fn save(&mut self, runs: &[StoredRun], gone: &[ProcessKey]) -> Result<(), InfraError> {
        self.0.answer()?;
        let mut kept = self.0.runs.lock().unwrap();
        for key in gone {
            kept.remove(key);
        }
        for run in runs {
            let mut buckets = BTreeMap::new();
            let held = kept.remove(&run.info.key).map(|run| run.buckets);
            for (tier, bucket) in held.unwrap_or_default().iter().chain(&run.buckets) {
                buckets.insert((*tier, bucket.start_utc_ns), *bucket);
            }
            let run = StoredRun {
                info: run.info.clone(),
                buckets: buckets
                    .into_iter()
                    .map(|((tier, _), bucket)| (tier, bucket))
                    .collect(),
            };
            kept.insert(run.info.key.clone(), run);
        }
        drop(kept);
        Ok(())
    }

    fn prune(&mut self) -> Result<(), InfraError> {
        Ok(())
    }
}

fn keeper(rig: &Rig, file: &Arc<File>) -> (Keeper<RunsFile>, Arc<MemoryLogger>) {
    let logger = Arc::new(MemoryLogger::default());
    let store = Box::new(Store(Arc::clone(file)));
    let runs = RunsFile::new(rig.history.clone(), store);
    let clock = rig.clock.clone();
    (Keeper::new(runs, clock, logger.clone()), logger)
}

/// A restart: the runs come back as they were, with the unfinished minute
/// and the bars being filled, and go on from there.
#[test]
fn runs_survive_a_restart() {
    let file = File::with([]);
    let before = Rig::started_at(0, true);
    let (mut kept, _) = keeper(&before, &file);
    assert!(kept.load());
    for second in 1..=130 {
        before.list(second, vec![train(9)]);
        if second == 64 {
            kept.save_ended_minutes();
            assert_eq!(file.minutes(9), vec![(0, 59)], "the ended minute");
        }
    }
    kept.save_the_rest();
    assert_eq!(file.minutes(9), vec![(0, 59), (1, 60), (2, 11)]);

    let after = Rig::started_at(140, true);
    let (mut kept, _) = keeper(&after, &file);
    assert!(kept.load());
    let (old, new) = (before.run(9), after.run(9));
    assert_eq!(new, old);
    assert_eq!(new.whole.value(RunMetric::Cpu).count, 130);
    assert_eq!(
        after.bars(9, BarSize::OneHour),
        before.bars(9, BarSize::OneHour)
    );
    after.list(141, vec![train(9)]);
    kept.save_the_rest();
    assert_eq!(file.minutes(9), vec![(0, 59), (1, 60), (2, 12)]);
}

/// A run is written when it ends, though no minute of it is lacking, one
/// that ended with its boot too; the deleted ones leave the file with its
/// next write.
#[test]
fn the_file_follows_the_ends_and_the_deletions() {
    let mut old_boot = stored(3, 50, None);
    old_boot.info.key.boot_id = "boot-before".into();
    let old_key = old_boot.info.key.clone();
    let ended = stored(2, 50, Some(EndCause::Exit(0)));
    let file = File::with([stored(1, 50, None), ended, old_boot]);
    let rig = Rig::started_at(100, true);
    let (mut kept, _) = keeper(&rig, &file);
    assert!(kept.load());
    rig.probe(101, None, vec![reading(1, ProbeLiveness::Gone)]);
    rig.history.delete(&[key(2)]);
    kept.save_ended_minutes();
    let runs = file.runs.lock().unwrap();
    let cause = |key: &ProcessKey| runs[key].info.end.map(|end| end.cause);
    assert_eq!(cause(&key(1)), Some(EndCause::WhileAway));
    assert_eq!(cause(&old_key), Some(EndCause::HostRestarted));
    assert_eq!(runs.len(), 2, "the deleted one went");
    drop(runs);
}

/// Of more runs than are listed, the ended ones last seen longest ago go,
/// from the file too (D-94).
#[test]
fn the_runs_last_seen_longest_ago_give_way() {
    let more = u64::try_from(MAX_LISTED_RUNS).unwrap() + 2;
    let file = File::with(
        (1..=more).map(|pid| stored(i64::try_from(pid).unwrap(), pid, Some(EndCause::Exit(0)))),
    );
    let rig = Rig::started_at(1_000, true);
    let (mut kept, _) = keeper(&rig, &file);
    assert!(kept.load());
    assert_eq!(rig.listed().len(), MAX_LISTED_RUNS);
    rig.list(1_001, vec![train(4_000)]);
    kept.save_ended_minutes();
    let holds = file.holds();
    assert_eq!(holds.len(), MAX_LISTED_RUNS);
    assert_eq!((holds[0], holds[holds.len() - 1]), (4, 4_000));
}

/// Runs are followed once the file was read, starting with the table shown
/// last; the colors do not wait for it.
#[test]
fn runs_start_on_top_of_what_the_file_holds() {
    let rig = Rig::started_at(100, true);
    assert!(rig.list(101, vec![train(1)]));
    assert_eq!(rig.listed(), Vec::<i32>::new());
    assert_eq!(rig.history.latest().tracked.len(), 1);
    let (mut kept, _) = keeper(&rig, &File::with([stored(1, 50, None)]));
    assert!(kept.load());
    assert!(rig.list(101, vec![train(1)]), "now for the runs");
    assert_eq!(rig.run(1).whole.value(RunMetric::Cpu).count, 2);
    assert!(rig.history.latest().kept_on_disk);
}

/// A file that cannot be read is left alone: the runs of this start are
/// followed in memory, and the owner learns why.
#[test]
fn a_file_that_cannot_be_read_is_left_alone() {
    let file = File::with([stored(2, 50, None)]);
    file.fails.store(true, Ordering::SeqCst);
    let rig = Rig::started_at(100, true);
    let (mut kept, logger) = keeper(&rig, &file);
    assert!(!kept.load());
    rig.list(101, vec![train(1)]);
    assert_eq!(rig.listed(), vec![1]);
    assert!(!rig.history.latest().kept_on_disk);
    let records = logger.records();
    assert!(records[0].2.contains("disk full"), "{records:?}");
    assert_eq!(file.holds(), vec![2]);
}
