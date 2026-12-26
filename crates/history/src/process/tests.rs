//! From the process tables and the probes to the runs.

use dgxtop_compression::{Grain, Sample, Strip, Strips};
use dgxtop_core::bars::Stretch;
use dgxtop_core::entity::{self, Entity, EntityKind, attributes};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{EndCause, RunDetails, RunEnd, RunFigures};
use dgxtop_core::process_probe::{ExitStatus, IoCounters, ProbeLiveness, ProbeReading};
use dgxtop_core::process_table::{ProcessDescendants, ProcessRow};
use dgxtop_core::recorded::{BlockId, Level};
use dgxtop_core::testing::{self, gpu_process, measured, process_table, put, test_process_key};

use crate::blocks::place_of;

use super::*;

const SECOND: u64 = NANOS_PER_SECOND;
const GIB: u64 = 1 << 30;
const GPU_A: &str = "gpu:GPU-aaaa";
const GPU_B: &str = "gpu:GPU-bbbb";
/// When the tests' host booted, on an hour (UTC).
const BOOT_S: i64 = 1_789_999_200;

fn at(second: u64) -> Now {
    Now {
        boot_ns: second * SECOND,
        utc_ns: utc(second),
    }
}

/// `second` seconds after the boot.
fn utc(second: u64) -> i64 {
    ns(BOOT_S) + i64::try_from(second * SECOND).unwrap()
}

#[expect(clippy::unnecessary_wraps, reason = "what the means are compared with")]
fn gib(count: u64) -> Option<f64> {
    Some((count * GIB).to_f64_lossy())
}

/// The host at `second`: 100 clock ticks a second, and two GPUs in NVML's
/// order, the first at 90 %, the second at 30 %.
fn snapshot(second: u64, table: ProcessTable) -> Snapshot {
    let mut snapshot = testing::snapshot();
    let host = Entity::new(entity::HOST, EntityKind::Host, "host");
    testing::add(&mut snapshot, host.with(attributes::CLK_TCK, "100"));
    for (gpu, index, percent) in [(GPU_A, "0", 90.0), (GPU_B, "1", 30.0)] {
        let part = Entity::new(gpu, EntityKind::Gpu, "NVIDIA GB10");
        testing::add(&mut snapshot, part.with(attributes::NVML_INDEX, index));
        let (metric, busy) = (
            Metric::GpuUtilizationCompute,
            measured(percent, second * SECOND),
        );
        put(&mut snapshot, metric, gpu, entity::SCOPE_GPU, busy);
    }
    snapshot.processes = table;
    snapshot
}

/// The runs of a host, and what is recorded of them.
struct Rig {
    runs: Runs,
    blocks: Blocks,
}

impl Rig {
    fn new() -> Self {
        Self::with(0, Vec::new())
    }

    /// Started at `second` on top of what a file held.
    fn with(second: u64, stored: Vec<StoredRun>) -> Self {
        let mut runs = Runs::new(testing::host().boot, at(second));
        runs.restore(stored, at(second));
        Self {
            runs,
            blocks: Blocks::default(),
        }
    }

    fn show(&mut self, second: u64, table: ProcessTable) -> bool {
        let snapshot = snapshot(second, table);
        self.runs
            .record(&snapshot, at(second), Some(&mut self.blocks))
    }

    /// The table that lists `rows` at `second`.
    fn list(&mut self, second: u64, rows: Vec<ProcessRow>) -> bool {
        self.show(second, process_table(second * SECOND, rows))
    }

    /// The same, of a host with more processes than a table holds.
    fn list_cut(&mut self, second: u64, rows: Vec<ProcessRow>) {
        let mut table = process_table(second * SECOND, rows);
        table.truncated = true;
        self.show(second, table);
    }

    /// Hands over what a probe read at `second`.
    fn probe(&mut self, second: u64, oom_kills: Option<u64>, readings: Vec<ProbeReading>) {
        let report = ProbeReport {
            readings,
            oom_kills,
            read_boot_ns: second * SECOND,
        };
        self.runs.take_probe(&report, at(second));
    }

    fn listed(&mut self) -> Vec<i32> {
        let model = self.runs.model(false);
        let runs = model.runs.iter();
        runs.map(|run| run.info.key.pid.get()).collect()
    }

    fn run(&self, pid: i64) -> &RunRow {
        self.runs.by_key[&key(pid)].row()
    }

    fn whole(&self, pid: i64, metric: RunMetric) -> Bar {
        *self.run(pid).whole.of(metric)
    }

    fn ended(&self, pid: i64) -> Option<EndCause> {
        self.run(pid).info.end.map(|end| end.cause)
    }

    fn detail(&mut self, pid: i64, bar: BarSize, second: i64) -> Option<RunDetail> {
        let request = RunRequest {
            key: key(pid),
            stretch: Stretch { bar, until_s: None },
            count: 150,
            latest_s: BOOT_S + second,
        };
        self.runs.detail(&request, &mut self.blocks, 0)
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

/// A run the file holds: from the second `started` after the boot to
/// `last_seen`.
fn stored(pid: i64, (started, last_seen): (u64, u64), end: Option<EndCause>) -> StoredRun {
    let mut whole = RunFigures::default();
    whole.of_mut(RunMetric::Cpu).hold(1.0, 50.0, 50.0);
    StoredRun {
        number: u32::try_from(pid).unwrap(),
        info: RunInfo {
            key: key(pid),
            name: "acme_llm.eval".to_owned(),
            command: String::new(),
            cwd: String::new(),
            uid: None,
            gpus: vec!["GPU 0".to_owned()],
            details: RunDetails::default(),
            started_utc_ns: utc(started),
            last_seen_utc_ns: utc(last_seen),
            end: end.map(|cause| RunEnd {
                utc_ns: utc(last_seen),
                cause,
            }),
        },
        whole,
    }
}

/// A GPU process becomes a run with its start placed on the wall clock; a
/// process without a GPU is not followed.
#[test]
fn gpu_processes_become_runs_with_their_start_time() {
    let mut rig = Rig::new();
    rig.list(100, vec![train(9), gpu_process(10, "bash", &[])]);
    assert_eq!(rig.listed(), [9]);
    let info = &rig.run(9).info;
    assert!(info.is_live());
    // Start ticks 7 at 100 per second: 70 ms after the boot.
    assert_eq!(info.started_utc_ns, utc(0) + 70_000_000);
    assert_eq!(info.last_seen_utc_ns, utc(100));
    assert_eq!(info.gpus, ["GPU 0"]);
    assert_eq!(info.command, "python -m acme_llm.train");
}

/// A run keeps each GPU it uses apart, in the order it first used them
/// (D-120): its utilization and memory there, and the GPU's own
/// utilization, which stands in where the driver samples no process. A GPU
/// used later takes the next place and moves none; the sums cover all.
#[test]
fn each_gpu_of_a_run_keeps_its_own_figures() {
    let mut rig = Rig::new();
    let mut first = gpu_process(9, "train", &[(GPU_B, Some(2 * GIB))]);
    first.gpus[0].utilization_percent = Some(25.0);
    rig.list(10, vec![first]);
    // Then on GPU 0 too, whose driver samples no process.
    let held = [(GPU_A, Some(4 * GIB)), (GPU_B, Some(2 * GIB))];
    let mut both = gpu_process(9, "train", &held);
    both.gpus[1].utilization_percent = Some(25.0);
    rig.list(11, vec![both]);
    assert_eq!(rig.run(9).info.gpus, ["GPU 1", "GPU 0"]);
    let figures = |slot| {
        GpuFigure::ALL.map(|figure| {
            let metric = RunMetric::of_gpu(slot, figure).unwrap();
            rig.whole(9, metric).mean()
        })
    };
    assert_eq!(figures(0), [Some(25.0), gib(2), Some(30.0)]);
    assert_eq!(figures(1), [None, gib(4), Some(90.0)]);
    assert_eq!(rig.whole(9, RunMetric::GpuMemory).peak(), gib(6));
}

/// Every table is in the run's figures and in its bars, each second at what
/// it was then: a use is of the time since the table before, a level held
/// from its own table on. What was not read leaves no value.
#[test]
fn tables_become_the_figures_and_the_seconds_of_a_run() {
    let mut rig = Rig::new();
    for second in 10..140 {
        let mut row = train(9);
        row.cpu_percent = Some(if second % 2 == 0 { 100.0 } else { 0.0 });
        row.rss_bytes = Some(if second < 100 { 2 * GIB } else { 3 * GIB });
        row.descendants = (second == 10).then_some(ProcessDescendants {
            processes: 3,
            cpu_percent: Some(150.0),
            rss_bytes: Some(GIB),
        });
        rig.list(second, vec![row]);
    }
    let cpu = rig.whole(9, RunMetric::Cpu);
    assert_eq!((cpu.held_s, cpu.mean()), (130.0, Some(50.0)));
    assert_eq!(cpu.peak(), Some(100.0));
    assert_eq!(rig.whole(9, RunMetric::Children).mean(), Some(3.0));
    assert_eq!(rig.whole(9, RunMetric::ChildrenMemory).mean(), gib(1));
    assert!(rig.whole(9, RunMetric::DiskRead).is_empty(), "no probe");

    let detail = rig.detail(9, BarSize::Auto, 139).unwrap();
    assert_eq!(detail.bar, BarSize::OneSecond, "150 bars show all of it");
    assert_eq!(detail.window.count, 150 + SPARE_BARS);
    let means = |detail: &RunDetail, metric| {
        let (_, bars) = detail.charts.iter().find(|(of, _)| *of == metric).unwrap();
        let second = |at: i64| bars[detail.window.place_of(BOOT_S + at).unwrap()].mean();
        [8, 9, 10, 98, 99, 100, 138, 139].map(second)
    };
    let (none, idle, busy) = (None, Some(0.0), Some(100.0));
    assert_eq!(
        means(&detail, RunMetric::Cpu),
        [none, busy, idle, idle, busy, idle, idle, none]
    );
    let (two, three) = (gib(2), gib(3));
    assert_eq!(
        means(&detail, RunMetric::Memory),
        [none, two, two, two, two, three, three, none]
    );
    let minutes = rig.detail(9, BarSize::OneMinute, 139).unwrap();
    let (_, cpu) = &minutes.charts[0];
    let held: Vec<f64> = cpu[cpu.len() - 3..].iter().map(|bar| bar.held_s).collect();
    assert_eq!(held, [51.0, 60.0, 19.0]);
    assert_eq!(rig.detail(8, BarSize::Auto, 139), None);
}

/// A run of six seconds that is recorded as a part of a minute shows over
/// these seconds, not over the whole minute.
#[test]
fn a_run_shows_only_while_it_lived() {
    let ended = Some(EndCause::NotVisible);
    let mut rig = Rig::with(200, vec![stored(9, (105, 110), ended)]);
    let minutes = BlockId::holding(Level::Minute, BOOT_S);
    let track = rig.runs.by_key[&key(9)].track(RunMetric::Cpu);
    let mut strip = Strip::new(Grain::Tenths);
    let sample = Sample {
        held_s: 6,
        mean: 50.0,
        peak: 80.0,
    };
    strip.put(place_of(minutes, BOOT_S + 60), sample);
    let strips = Strips::from([(track, strip)]);
    rig.blocks.lay(minutes, strips, BOOT_S + 200);
    for (bar, shown) in [(BarSize::OneSecond, 6), (BarSize::OneMinute, 1)] {
        let detail = rig.detail(9, bar, 200).unwrap();
        let (_, bars) = &detail.charts[0];
        let told: Vec<Option<f64>> = bars.iter().map(Bar::mean).collect();
        let known = told.iter().filter(|mean| mean.is_some());
        assert_eq!(known.count(), shown, "{bar:?}");
        assert_eq!(told.last(), Some(&Some(50.0)), "{bar:?}");
    }
}

/// Tables that did not come leave a gap: what one says is of three
/// intervals at most.
#[test]
fn a_table_tells_of_three_intervals_at_most() {
    let mut rig = Rig::new();
    for second in [10, 11, 60] {
        rig.list(second, vec![train(9)]);
    }
    assert_eq!(rig.whole(9, RunMetric::Cpu).held_s, 5.0);
    let detail = rig.detail(9, BarSize::OneSecond, 60).unwrap();
    let told = |second: i64| {
        let place = detail.window.place_of(BOOT_S + second).unwrap();
        !detail.charts[0].1[place].is_empty()
    };
    let seconds: Vec<i64> = (0..61).filter(|second| told(*second)).collect();
    assert_eq!(seconds, [9, 10, 57, 58, 59]);
}

/// The probe's texts replace the table's short command line once, and its
/// details are read with them. What it read becomes the next samples'
/// values, the rates against the reading before it (D-79).
#[test]
fn a_probe_gives_the_texts_once_and_the_next_samples_their_values() {
    let mut rig = Rig::new();
    let read = |mebibytes: u64| {
        Some(IoCounters {
            read_bytes: mebibytes << 20,
            write_bytes: 0,
        })
    };
    rig.list(1, vec![train(9)]);
    assert!(rig.runs.probe_targets()[0].with_text);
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
    assert!(!rig.runs.probe_targets()[0].with_text, "read once");
    rig.list(2, vec![train(9)]);
    let second = ProbeReading {
        command: Some("other".to_owned()),
        threads: Some(30),
        io: read(14),
        ..reading(9, ProbeLiveness::Running)
    };
    rig.probe(3, None, vec![second]);
    rig.list(3, vec![train(9)]);
    let info = &rig.run(9).info;
    assert!(info.command.ends_with("--data /srv/acme"));
    assert_eq!(info.cwd, "/home/u/code/acme-llm");
    assert_eq!(info.details, details);
    let threads = rig.whole(9, RunMetric::Threads);
    assert_eq!((threads.held_s, threads.mean()), (2.0, Some(27.0)));
    let disk = rig.whole(9, RunMetric::DiskRead);
    assert_eq!((disk.held_s, disk.mean()), (1.0, Some(f64::from(2 << 20))));
}

/// A run ends as its probe says: dgxtop's own signal first, a zombie's
/// status, the OOM killer while the kernel's count rises, else not visible.
#[test]
fn runs_end_with_the_cause_the_probe_shows() {
    let mut rig = Rig::new();
    rig.list(1, (1..=5).map(train).collect());
    rig.probe(1, Some(4), Vec::new());
    rig.runs.note_signal(&key(1), Signal::Sigterm, at(1));
    rig.list(2, Vec::new());
    assert_eq!(rig.runs.probe_targets().len(), 5, "the lost ones too");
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
    assert_eq!(rig.runs.probe_targets(), []);
}

/// What the driver reported of a GPU explains how the runs on it ended just
/// after: one of them where it was a program's own fault, all where the GPU
/// failed them.
#[test]
fn an_error_of_a_gpu_ends_the_runs_it_was_the_fault_of() {
    let ended = |code: u64| {
        let mut rig = Rig::new();
        let on_other = gpu_process(4, "render", &[(GPU_B, Some(GIB))]);
        let rows = vec![train(1), train(2), train(3), on_other];
        rig.list(1, rows.clone());
        let mut failed = snapshot(2, process_table(2 * SECOND, rows));
        for (metric, value) in [(Metric::GpuErrorCode, code), (Metric::GpuErrorTime, 1_500)] {
            let value = testing::counted(value, 2 * SECOND);
            put(&mut failed, metric, GPU_A, entity::SCOPE_GPU, value);
        }
        rig.runs.record(&failed, at(2), Some(&mut rig.blocks));
        let ended_well = ProbeLiveness::Zombie(Some(ExitStatus::Exited(0)));
        let gone = ProbeLiveness::Gone;
        let readings = [(1, ended_well), (2, gone), (3, gone), (4, gone)];
        let readings = readings.map(|(pid, liveness)| reading(pid, liveness));
        rig.probe(3, None, readings.into());
        [1, 2, 3, 4].map(|pid| rig.ended(pid).unwrap())
    };
    let (well, unknown) = (EndCause::Exit(0), EndCause::NotVisible);
    let address = EndCause::GpuError(31);
    assert_eq!(ended(31), [well, address, unknown, unknown]);
    let off_the_bus = EndCause::GpuError(79);
    assert_eq!(ended(79), [well, off_the_bus, off_the_bus, unknown]);
    assert_eq!(ended(0), [well, unknown, unknown, unknown]);
}

/// The probe reads the process itself, after the table: it ends a run the
/// table still lists, and on a busy host whose tables are all cut short.
#[test]
fn the_probe_decides_whether_a_run_ended() {
    let mut rig = Rig::new();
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
    let mut rig = Rig::new();
    rig.list(1, vec![train(1)]);
    rig.list_cut(30, Vec::new());
    rig.list(31, Vec::new());
    rig.list(40, Vec::new());
    assert_eq!(rig.ended(1), None, "9 s");
    rig.list(41, Vec::new());
    assert_eq!(rig.ended(1), Some(EndCause::NotVisible));
    rig.list(42, vec![train(1)]);
    assert_eq!(rig.ended(1), None);
}

#[test]
fn a_signal_long_before_the_end_is_not_its_cause() {
    let mut rig = Rig::new();
    rig.list(1, vec![train(1)]);
    rig.runs.note_signal(&key(1), Signal::Sigterm, at(1));
    rig.probe(100, None, vec![reading(1, ProbeLiveness::Gone)]);
    assert_eq!(rig.ended(1), Some(EndCause::NotVisible));
}

/// A run the file kept goes on when the tables list it, cut short or not;
/// one that is gone ended while dgxtop was off, and an earlier boot's with
/// that boot, each when it was last seen. The file learns of the ends.
#[test]
fn restored_runs_go_on_or_ended_meanwhile() {
    let mut old_boot = stored(3, (0, 50), None);
    old_boot.info.key.boot_id = "boot-before".into();
    let old_key = old_boot.info.key.clone();
    let held = vec![stored(1, (0, 50), None), stored(2, (0, 60), None), old_boot];
    let mut rig = Rig::with(100, held);
    let (unsaved, revision, _) = rig.runs.unsaved(Some(0));
    assert_eq!(unsaved.len(), 1, "it ended with its boot");
    for second in 101..130 {
        rig.list_cut(second, vec![train(1)]);
    }
    rig.probe(130, None, vec![reading(2, ProbeLiveness::Gone)]);
    assert_eq!(rig.ended(1), None);
    let cpu = rig.whole(1, RunMetric::Cpu);
    assert_eq!(cpu.held_s, 1.0 + 29.0, "on top of the file's");
    let end = |second, cause| {
        Some(RunEnd {
            utc_ns: utc(second),
            cause,
        })
    };
    assert_eq!(rig.run(2).info.end, end(60, EndCause::WhileAway));
    let old = &rig.runs.by_key[&old_key];
    assert_eq!(old.info().end, end(50, EndCause::HostRestarted));
    let (unsaved, ..) = rig.runs.unsaved(Some(revision));
    let unsaved: Vec<u32> = unsaved.iter().map(|run| run.number).collect();
    assert_eq!(unsaved, [1, 2]);
    assert_eq!(rig.runs.unsaved(None).0.len(), 3);
}

/// At most the live-run limit is followed at once.
#[test]
fn runs_are_bounded() {
    let mut rig = Rig::new();
    let more = i64::try_from(MAX_LIVE_RUNS).unwrap() + 3;
    rig.list(1, (1..=more).map(train).collect());
    assert_eq!(rig.listed().len(), MAX_LIVE_RUNS);
    assert_eq!(rig.runs.probe_targets().len(), MAX_LIVE_RUNS);
}

/// Of more runs than are listed, the ended ones last seen longest ago go,
/// from the file too (D-94): first the short ones, so that a loop of small
/// tries does not push out the long jobs.
#[test]
fn the_oldest_runs_give_way_the_short_ones_first() {
    let done = Some(EndCause::Exit(0));
    let long = |pid: u64| stored(i64::try_from(pid).unwrap(), (pid, pid + 90), done);
    let short = |pid: u64| stored(i64::try_from(pid).unwrap(), (pid, pid + 10), done);
    let most = u64::try_from(MAX_LISTED_RUNS).unwrap();
    let few = u64::try_from(MAX_SHORT_RUNS).unwrap();
    // The long ones ran before all the short ones.
    let held = (1..most - few)
        .map(long)
        .chain((most..most + few + 4).map(short));
    let mut rig = Rig::with(9_000, held.collect());
    let gone = |rig: &mut Rig| -> Vec<i32> {
        let (_, _, gone) = rig.runs.unsaved(Some(0));
        gone.iter().map(|key| key.pid.get()).collect()
    };
    assert_eq!(rig.listed().len(), MAX_LISTED_RUNS);
    let first_short = i32::try_from(most).unwrap();
    assert_eq!(
        gone(&mut rig),
        [first_short, first_short + 1, first_short + 2]
    );
    // 129 short ones are left; with 128 the longest ago gives way.
    rig.list(9_001, vec![train(4_000)]);
    rig.list(9_002, vec![train(4_000), train(4_001)]);
    assert_eq!(gone(&mut rig), [first_short + 3, 1]);
}

/// The running runs come first, however long ago they started, then the
/// ended ones, each part the latest start first (D-115).
#[test]
fn running_runs_come_first() {
    let done = Some(EndCause::Exit(0));
    let held = vec![stored(2, (30, 50), done), stored(3, (40, 50), done)];
    let mut rig = Rig::with(100, held);
    let mut later = train(4);
    later.key.start_time_ticks = 9_000;
    rig.list(101, vec![train(1), later]);
    assert_eq!(rig.listed(), [4, 1, 3, 2]);
}

/// The same table in a later snapshot is taken once, and a list nobody
/// changed is not made again.
#[test]
fn a_table_is_taken_once() {
    let mut rig = Rig::new();
    assert!(!rig.show(0, ProcessTable::default()), "no table yet");
    assert!(rig.list(1, vec![train(9)]));
    let model = rig.runs.model(false);
    assert!(!rig.list(1, vec![train(9)]));
    rig.probe(2, None, vec![reading(8, ProbeLiveness::Gone)]);
    rig.runs.delete(&[key(9)]);
    assert!(Arc::ptr_eq(&model, &rig.runs.model(false)));
    assert!(rig.list(2, vec![train(9)]));
    assert!(!Arc::ptr_eq(&model, &rig.runs.model(false)));
    assert_eq!(rig.runs.model(false).tracked.len(), 1, "it holds a color");
}

/// The GPUs' process lists may arrive after the processes they are joined
/// with: what each process holds follows them at once, and its run still
/// takes one sample of the reading.
#[test]
fn lists_that_arrive_later_change_what_a_process_holds_now() {
    let mut rig = Rig::new();
    let holding = |gib: u64| {
        let row = gpu_process(9, "train", &[(GPU_A, Some(gib * GIB))]);
        let mut table = process_table(SECOND, vec![row]);
        table.gpu_listed_bytes = vec![(GPU_A.into(), (gib + 1) * GIB)];
        table
    };
    assert!(rig.show(1, holding(4)));
    assert!(!rig.show(1, holding(6)), "the same processes");
    let model = rig.runs.model(false);
    assert!(!rig.show(1, holding(6)));
    assert!(Arc::ptr_eq(&model, &rig.runs.model(false)));
    assert_eq!(model.tracked[0].current, [(GPU_A.into(), 6 * GIB)]);
    assert_eq!(model.other_gpu_bytes, [(GPU_A.into(), GIB)]);
    assert_eq!(rig.whole(9, RunMetric::GpuMemory).mean(), gib(4));
}

/// A run of five minutes that ends while dgxtop watches is worth a word;
/// not a short one, and not one that had ended before.
#[test]
fn long_runs_that_end_are_finished_runs() {
    let before = stored(5, (0, 390), Some(EndCause::Exit(0)));
    let mut rig = Rig::with(400, vec![before, stored(6, (0, 390), None)]);
    let mut short = train(1);
    short.key.start_time_ticks = 38_000;
    let short_key = short.key.clone();
    rig.list(401, vec![short, train(2), train(3)]);
    let mut readings = [3, 2, 6].map(|pid| reading(pid, ProbeLiveness::Gone));
    rig.probe(402, None, vec![readings[0].clone()]);
    readings[0].key = short_key;
    rig.probe(403, None, readings.into());
    let model = rig.runs.model(false);
    let finished = model.finished.iter().map(|run| run.info.key.pid.get());
    let finished: Vec<i32> = finished.collect();
    assert_eq!(finished, [3, 2], "the last one to end comes last");
}

/// A deletion (D-108) takes the ended runs asked for from the list at once
/// and from the file; one still running stays.
#[test]
fn a_deletion_takes_the_ended_runs_asked_for() {
    let mut rig = Rig::new();
    rig.list(1, vec![train(1), train(2), train(3)]);
    let ended = [1, 3].map(|pid| reading(pid, ProbeLiveness::Gone));
    rig.probe(2, None, ended.into());
    rig.runs.delete(&[key(1), key(2), key(7)]);
    assert_eq!(rig.listed(), [2, 3]);
    assert_eq!(rig.detail(1, BarSize::Auto, 2), None);
    let (_, _, gone) = rig.runs.unsaved(None);
    assert_eq!(gone, [key(1)]);
    rig.runs.not_saved(gone);
    assert_eq!(
        rig.runs.unsaved(None).2,
        [key(1)],
        "not written the first time"
    );
}

/// The parts of the minutes from `from` to `to` of a chart of `gpus`, whose
/// total was told for `held_s` of each minute: color, means in GiB.
fn parts(rig: &mut Rig, gpus: &[&str], held_s: &[f64]) -> Vec<(u8, Vec<Option<f64>>)> {
    let window = Window {
        start_s: BOOT_S,
        step_s: 60,
        count: held_s.len(),
    };
    let total = held_s.iter().map(|held_s| {
        let mut bar = Bar::default();
        if *held_s > 0.0 {
            bar.hold(*held_s, 1.0, 1.0);
        }
        bar
    });
    let (total, gpus): (Vec<Bar>, _) = (
        total.collect(),
        gpus.iter().map(|gpu| (*gpu).to_owned()).collect(),
    );
    let parts = rig
        .runs
        .memory_parts(&gpus, &total, &window, &mut rig.blocks);
    let gib = |mean: f64| (mean / 1024.0_f64.powi(3) * 100.0).round() / 100.0;
    let means = |part: HistoryPart| part.means.iter().map(|mean| mean.map(gib)).collect();
    parts
        .into_iter()
        .map(|part| (part.slot, means(part)))
        .collect()
}

/// A part is a process's share of the time the chart was told: while it was
/// not listed it counts as 0, so the parts add up to what the processes held
/// together; a time without the total has none. The same job started again
/// goes on in its color, and each GPU has its own.
#[test]
fn memory_parts_add_up_to_what_the_processes_held() {
    let mut rig = Rig::new();
    let held = |pid, name: &str, a, b| {
        gpu_process(pid, name, &[(GPU_A, Some(a * GIB)), (GPU_B, Some(b * GIB))])
    };
    for second in 61..=240 {
        let mut rows = vec![held(1, "serve", 3, 1)];
        // It trains for a minute and a half, and again after half a minute.
        match second {
            ..=150 => rows.push(held(2, "train", 6, 0)),
            181.. => rows.push(held(3, "train", 8, 0)),
            _ => {}
        }
        rig.list(second, rows);
    }
    let (serve, train) = (preferred_color("serve"), preferred_color("train"));
    let in_order = |mut parts: Vec<(u8, Vec<Option<f64>>)>| {
        parts.sort_by_key(|(slot, _)| *slot);
        parts
    };
    let whole = [0.0, 60.0, 60.0, 60.0];
    let on_a = parts(&mut rig, &["GPU 0"], &whole);
    let expected = vec![
        (serve, vec![None, Some(3.0), Some(3.0), Some(3.0)]),
        (train, vec![None, Some(6.0), Some(3.0), Some(8.0)]),
    ];
    assert_eq!(on_a, in_order(expected));
    let on_b = parts(&mut rig, &["GPU 1"], &whole);
    assert_eq!(on_b, [(serve, vec![None, Some(1.0), Some(1.0), Some(1.0)])]);
    let both = parts(&mut rig, &["GPU 0", "GPU 1"], &whole);
    let serves = both.iter().find(|(slot, _)| *slot == serve);
    assert_eq!(serves.unwrap().1[1], Some(4.0));
    assert_eq!(parts(&mut rig, &["GPU 7"], &whole), []);
}
