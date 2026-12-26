//! The file across restarts, and the files of earlier versions.

use dgxtop_core::action::Signal;
use dgxtop_core::bars::Bar;
use dgxtop_core::entity;
use dgxtop_core::process_history::{EndCause, RunDetails, RunEnd, RunFigures, RunInfo, RunMetric};
use dgxtop_core::recorded::{Earlier, EarlierBar, Gone, Level, StoredRun};
use dgxtop_core::testing::{MemoryLogger, host, test_process_key};

use super::*;
use crate::scratch::Scratch;

/// 2026-11-07T11:45:00Z, which starts a block of seconds.
const START: i64 = 1_794_051_900;
const NANOS: i64 = 1_000_000_000;

fn open(folder: &Scratch) -> (HistoryFile, Arc<MemoryLogger>) {
    open_on(folder, host().id)
}

fn open_on(folder: &Scratch, host: HostId) -> (HistoryFile, Arc<MemoryLogger>) {
    let logger = Arc::new(MemoryLogger::default());
    let path = folder.path("recorded.sqlite3");
    (HistoryFile::new(path, host, logger.clone()), logger)
}

fn power(number: u32, entity: &str) -> StoredSeries {
    StoredSeries {
        number,
        series: Series::new(Metric::GpuPowerDraw, entity, entity::SCOPE_GPU),
    }
}

fn run(number: u32, end: Option<EndCause>) -> StoredRun {
    let mut whole = RunFigures::default();
    whole.of_mut(RunMetric::Cpu).hold(90.0, 50.0, 75.0);
    whole.of_mut(RunMetric::GpuMemory).hold(0.5, 4e9, 4e9);
    StoredRun {
        number,
        info: RunInfo {
            key: test_process_key(number.into()),
            name: "acme_llm.train".to_owned(),
            command: "python -m acme_llm.train --epochs 3".to_owned(),
            cwd: "/home/u/code/acme-llm".to_owned(),
            uid: Some(1000),
            gpus: vec!["GPU 0".to_owned(), "GPU 1".to_owned()],
            started_utc_ns: (START - 1_800) * NANOS,
            last_seen_utc_ns: START * NANOS,
            end: end.map(|cause| RunEnd {
                utc_ns: START * NANOS + 1,
                cause,
            }),
            details: RunDetails {
                parent_pid: Some(7),
                parent_name: "torchrun".to_owned(),
                executable: "/venv/bin/python3.12".to_owned(),
                cgroup: "/user.slice/user-1000.slice/session-3.scope".to_owned(),
                nice: Some(-5),
            },
        },
        whole,
    }
}

fn block(level: Level, is_open: bool, packed: &[u8]) -> StoredBlock {
    StoredBlock {
        id: BlockId::holding(level, START),
        is_open,
        packed: packed.to_vec(),
    }
}

/// What was written comes back at the next start, whatever ended a run; one
/// written again replaces the earlier. A closed block is only listed, and
/// read when it is asked for.
#[test]
fn what_was_recorded_survives_a_restart() {
    let folder = Scratch::new();
    let (mut file, _) = open(&folder);
    assert_eq!(file.load().unwrap(), Recorded::default());
    let causes = [
        EndCause::SignaledByDgxtop(Signal::Sigterm),
        EndCause::SignaledByDgxtop(Signal::Sigkill),
        EndCause::Signal(9),
        EndCause::Exit(2),
        EndCause::OutOfMemory,
        EndCause::NotVisible,
        EndCause::WhileAway,
        EndCause::HostRestarted,
    ];
    let ended = (4..)
        .zip(causes)
        .map(|(number, cause)| run(number, Some(cause)));
    let runs: Vec<StoredRun> = std::iter::once(run(3, None)).chain(ended).collect();
    let first = Changes {
        series: vec![power(1, "gpu:0"), power(2, "gpu:1")],
        runs: runs.clone(),
        blocks: vec![
            block(Level::Second, true, b"the first half"),
            block(Level::Minute, true, b"minutes"),
        ],
        last_number: 11,
        ..Changes::default()
    };
    file.save(&first).unwrap();
    let closed = Changes {
        blocks: vec![block(Level::Second, false, b"the whole of it")],
        last_number: 12,
        ..Changes::default()
    };
    file.save(&closed).unwrap();
    drop(file);
    let (mut file, logger) = open(&folder);
    let recorded = Recorded {
        series: first.series,
        runs,
        open: vec![block(Level::Minute, true, b"minutes")],
        closed: vec![(closed.blocks[0].id, 15)],
        last_number: 12,
        ..Recorded::default()
    };
    assert_eq!(file.load().unwrap(), recorded);
    let packed = file.read(closed.blocks[0].id).unwrap();
    assert_eq!(packed.as_deref(), Some(b"the whole of it".as_slice()));
    let other = BlockId::holding(Level::Quarter, START);
    assert_eq!(file.read(other).unwrap(), None);
    assert_eq!(logger.records(), []);
}

#[test]
fn what_is_gone_leaves_the_file() {
    let folder = Scratch::new();
    let (mut file, _) = open(&folder);
    let blocks = [Level::Second, Level::Minute].map(|level| block(level, false, b"packed"));
    file.save(&Changes {
        series: vec![power(1, "gpu:0"), power(2, "gpu:1")],
        runs: vec![run(3, None), run(4, None)],
        blocks: blocks.to_vec(),
        last_number: 4,
        ..Changes::default()
    })
    .unwrap();
    file.save(&Changes {
        gone: Gone {
            series: vec![1, 77],
            runs: vec![test_process_key(4), test_process_key(77)],
            blocks: vec![blocks[0].id, BlockId::holding(Level::Second, 0)],
        },
        last_number: 4,
        ..Changes::default()
    })
    .unwrap();
    let left = file.load().unwrap();
    assert_eq!(left.series, [power(2, "gpu:1")]);
    assert_eq!(left.runs, [run(3, None)]);
    assert_eq!(left.closed, [(blocks[1].id, 6)]);
    assert_eq!(left.last_number, 4);
}

/// The file of another host, copied along with the folder, shows no series
/// of that host here, and nothing in it is lost. Nor does a metric or a
/// level that a later version names.
#[test]
fn what_is_not_of_here_stays_in_the_file() {
    let folder = Scratch::new();
    for (host, number) in [("host-a", 1), ("host-b", 2)] {
        let (mut file, _) = open_on(&folder, host.into());
        assert_eq!(file.load().unwrap().series, []);
        let changes = Changes {
            series: vec![power(number, "gpu:0")],
            last_number: number,
            ..Changes::default()
        };
        file.save(&changes).unwrap();
    }
    let (mut file, _) = open_on(&folder, "host-a".into());
    let later = "INSERT INTO series VALUES (3, 'host-a', 'gpu:0', 'gpu.later', 'gpu');
        INSERT INTO blocks VALUES (3, 0, x'00');";
    file.database
        .connection()
        .unwrap()
        .execute_batch(later)
        .unwrap();
    let recorded = file.load().unwrap();
    assert_eq!(recorded.series, [power(1, "gpu:0")]);
    assert_eq!((recorded.closed, recorded.last_number), (vec![], 2));
    let count = "SELECT count(*) FROM series";
    let connection = file.database.connection().unwrap();
    let rows: i64 = connection.query_row(count, [], |row| row.get(0)).unwrap();
    assert_eq!(rows, 3);
}

/// The two databases as versions up to 2.7 made them.
fn write_earlier_files(folder: &Scratch) {
    let series = Connection::open(folder.path("history_tiers.sqlite3")).unwrap();
    let tables = "PRAGMA journal_mode = WAL;
        PRAGMA application_id = 0x44470002;
        PRAGMA user_version = 1;
        CREATE TABLE tier_series (series_id INTEGER PRIMARY KEY, host_id TEXT, entity_id TEXT,
            metric_id TEXT, scope TEXT);
        CREATE TABLE tier_buckets (series_id INTEGER, tier INTEGER, start_utc_ns INTEGER,
            covered_ns INTEGER, weighted_sum REAL, minimum REAL, maximum REAL,
            sample_count INTEGER, total TEXT);";
    series.execute_batch(tables).unwrap();
    let (minute, hour) = (START * NANOS, (START - 9_900) * NANOS);
    let rows = format!(
        "INSERT INTO tier_series VALUES (1, '{host}', 'gpu:0', '{metric}', 'gpu');
         INSERT INTO tier_series VALUES (2, 'another', 'gpu:0', '{metric}', 'gpu');
         INSERT INTO tier_buckets VALUES (1, 1, {minute}, 30000000000, 1.5e12, 40, 60, 0, NULL);
         INSERT INTO tier_buckets VALUES (1, 5, {hour}, 3600000000000, 3.6e13, 1, 20, 0, NULL);
         INSERT INTO tier_buckets VALUES (1, 13, {hour}, 1, 1, 1, 1, 0, NULL);
         INSERT INTO tier_buckets VALUES (2, 1, {minute}, 1000000000, 1, 1, 1, 0, NULL);",
        host = host().id.as_str(),
        metric = Metric::GpuPowerDraw.id(),
    );
    series.execute_batch(&rows).unwrap();

    let runs = Connection::open(folder.path("process_history.sqlite3")).unwrap();
    let tables = "PRAGMA application_id = 0x44470001;
        PRAGMA user_version = 3;
        CREATE TABLE process_buckets (run_id INTEGER, tier INTEGER, start_utc_ns INTEGER,
            aggregates BLOB);";
    runs.execute_batch(tables).unwrap();
    // The table of the runs has the columns of today's under other names.
    let columns = include_str!("schema.sql")
        .split_once("CREATE TABLE runs")
        .unwrap()
        .1;
    let (columns, _) = columns.split_once(") STRICT;").unwrap();
    let columns = columns
        .replace("number INTEGER", "run_id INTEGER")
        .replace("figures BLOB", "unused BLOB");
    runs.execute_batch(&format!("CREATE TABLE process_runs {columns});"))
        .unwrap();
    let key = test_process_key(5);
    runs.execute(
        "INSERT INTO process_runs VALUES (9, ?1, ?2, ?3, 5, ?4, 'train', 'python train.py',
             '/srv', 1000, 'GPU 0', 10, 20, 20, 'exit', 1, NULL, '', '', '', NULL, x'')",
        params![
            key.host_id.as_str(),
            key.boot_id.as_str(),
            key.pid_namespace.as_str(),
            i64::try_from(key.start_time_ticks).unwrap(),
        ],
    )
    .unwrap();
    let mut figures = Vec::new();
    for (count, mean, peak) in [(300_u32, 50.0_f32, 90.0_f32), (0, 0.0, 0.0), (60, 7.0, 7.5)] {
        figures.extend(count.to_le_bytes());
        figures.extend(mean.to_le_bytes());
        figures.extend(peak.to_le_bytes());
    }
    runs.execute(
        "INSERT INTO process_buckets VALUES (9, 1, ?1, ?2)",
        params![minute, figures],
    )
    .unwrap();
}

fn earlier_bar(start_s: i64, step_s: i64, part: u8, held: (f64, f64, f64)) -> EarlierBar {
    let mut bar = Bar::default();
    bar.hold(held.0, held.1, held.2);
    EarlierBar {
        start_s,
        step_s,
        part,
        bar,
    }
}

/// The files of versions up to 2.7 are read while this one is empty, and
/// again at the next start when it was not written. They are set aside once
/// it is.
#[test]
fn the_files_of_an_earlier_version_are_taken_over() {
    let folder = Scratch::new();
    write_earlier_files(&folder);
    std::fs::write(folder.path("process_recent.json"), "{}").unwrap();
    let first = open(&folder).0.load().unwrap();
    let (mut file, logger) = open(&folder);
    let recorded = file.load().unwrap();
    assert_eq!(recorded, first);
    let bars = vec![
        earlier_bar(START, 60, 0, (30.0, 50.0, 60.0)),
        earlier_bar(START - 9_900, 3_600, 0, (3_600.0, 10.0, 20.0)),
    ];
    assert_eq!(recorded.earlier.series, [(power(1, "gpu:0").series, bars)]);
    let [(info, bars)] = recorded.earlier.runs.as_slice() else {
        panic!("one run: {:?}", recorded.earlier.runs);
    };
    assert_eq!(
        (&info.key, info.name.as_str()),
        (&test_process_key(5), "train")
    );
    assert_eq!(info.end.unwrap().cause, EndCause::Exit(1));
    let expected = [
        earlier_bar(START, 60, 0, (60.0, 50.0, 90.0)),
        earlier_bar(START, 60, 2, (60.0, 7.0, 7.5)),
    ];
    assert_eq!(bars, &expected, "ten readings a second hold a minute");

    let changes = Changes {
        last_number: 2,
        ..Changes::default()
    };
    file.save(&changes).unwrap();
    assert_eq!(file.load().unwrap().earlier, Earlier::default());
    drop(file);
    let names = [
        "history_tiers.sqlite3.before-3",
        "process_history.sqlite3.before-3",
        "process_recent.json.before-3",
        "recorded.sqlite3",
    ];
    assert_eq!(folder.names(), names);
    let lines = logger.records();
    assert_eq!(lines.len(), 5, "{lines:?}");
}

/// One that is damaged or of an older version is noted and set aside; the
/// other counts.
#[test]
fn a_damaged_earlier_file_is_left_out() {
    let folder = Scratch::new();
    write_earlier_files(&folder);
    std::fs::write(folder.path("process_history.sqlite3"), [7; 9_000]).unwrap();
    let old = Connection::open(folder.path("history_tiers.sqlite3")).unwrap();
    let (mut file, logger) = open(&folder);
    let earlier = file.load().unwrap().earlier;
    assert_eq!((earlier.series.len(), earlier.runs.len()), (1, 0));
    old.execute_batch("PRAGMA user_version = 0").unwrap();
    assert_eq!(file.load().unwrap().earlier, Earlier::default());
    let lines: Vec<String> = logger
        .records()
        .into_iter()
        .map(|(.., line)| line)
        .collect();
    let left_out = lines.iter().filter(|line| line.contains("not taken over"));
    assert_eq!(left_out.count(), 3, "{lines:?}");
}
