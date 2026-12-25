//! The file across restarts, its bounds, and the short-term file it takes
//! over.

use dgxtop_core::action::Signal;
use dgxtop_core::process_history::{
    EndCause, RUN_METRICS, RunBucket, RunDetails, RunEnd, RunInfo, RunMetric,
};
use dgxtop_core::testing::{MemoryLogger, test_process_key};
use dgxtop_core::tiers::{TIER_BUCKETS, Tier};

use super::*;
use crate::scratch::Scratch;

const MINUTE: i64 = 60 * 1_000_000_000;
/// 2026-11-07T11:50:00Z.
const START: i64 = 1_794_052_200 * 1_000_000_000;

fn open(folder: &Scratch) -> (ProcessDatabase, Arc<MemoryLogger>) {
    let logger = Arc::new(MemoryLogger::default());
    let path = folder.path("process_history.sqlite3");
    (ProcessDatabase::new(path, logger.clone()), logger)
}

fn run(pid: i64, buckets: Vec<(Tier, RunBucket)>) -> StoredRun {
    StoredRun {
        info: RunInfo {
            key: test_process_key(pid),
            name: "acme_llm.train".to_owned(),
            command: "python -m acme_llm.train --epochs 3".to_owned(),
            cwd: "/home/u/code/acme-llm".to_owned(),
            uid: Some(1000),
            gpus: vec!["GPU 0".to_owned(), "GPU 1".to_owned()],
            started_utc_ns: START - 30 * MINUTE,
            last_seen_utc_ns: START,
            end: None,
            details: RunDetails {
                parent_pid: Some(7),
                parent_name: "torchrun".to_owned(),
                executable: "/venv/bin/python3.12".to_owned(),
                cgroup: "/user.slice/user-1000.slice/session-3.scope".to_owned(),
                nice: Some(-5),
            },
        },
        buckets,
    }
}

fn ended(pid: i64, cause: EndCause) -> StoredRun {
    let mut run = run(pid, Vec::new());
    run.info.end = Some(RunEnd {
        utc_ns: START + 1,
        cause,
    });
    run
}

fn bar(start: i64, cpu: f64) -> RunBucket {
    let mut bar = RunBucket::new(start);
    bar.add(RunMetric::Cpu, Some(cpu));
    bar.add(RunMetric::Cpu, Some(cpu * 3.0));
    bar.add(RunMetric::GpuMemory, Some(64.0 * 1024.0 * 1024.0 * 1024.0));
    bar
}

/// Runs and their bars come back at the next start, each size oldest first;
/// a run or a bar written again replaces the earlier one.
#[test]
fn runs_survive_a_restart() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    assert_eq!(database.load().unwrap(), vec![]);
    let minutes = [bar(START, 10.0), bar(START + MINUTE, 20.0)];
    let first = run(
        1,
        vec![
            (Tier::OneMinute, minutes[1]),
            (Tier::OneMinute, bar(START, 1.0)),
            (Tier::OneDay, bar(START, 15.0)),
        ],
    );
    database.save(&[first, run(2, Vec::new())], &[]).unwrap();
    let mut again = run(1, vec![(Tier::OneMinute, minutes[0])]);
    again.info.command = "python -m acme_llm.train".to_owned();
    let killed = ended(2, EndCause::SignaledByDgxtop(Signal::Sigkill));
    database
        .save(&[again.clone(), killed.clone()], &[])
        .unwrap();
    drop(database);
    again.buckets = vec![
        (Tier::OneMinute, minutes[0]),
        (Tier::OneMinute, minutes[1]),
        (Tier::OneDay, bar(START, 15.0)),
    ];
    assert_eq!(open(&folder).0.load().unwrap(), vec![again, killed]);
}

#[test]
fn every_end_cause_is_kept() {
    let folder = Scratch::new();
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
    let runs: Vec<StoredRun> = causes
        .into_iter()
        .zip(1..)
        .map(|(cause, pid)| ended(pid, cause))
        .collect();
    let (mut database, _) = open(&folder);
    database.save(&runs, &[]).unwrap();
    assert_eq!(database.load().unwrap(), runs);
}

/// A run that goes takes its bars along; of the others the latest 300 bars
/// of each size stay.
#[test]
fn deleted_runs_and_old_bars_leave_the_file() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    let bars = i64::try_from(TIER_BUCKETS).unwrap() + 5;
    let minute = |index| (Tier::OneMinute, bar(START + index * MINUTE, 1.0));
    let mut buckets: Vec<(Tier, RunBucket)> = (0..bars).map(minute).collect();
    buckets.push((Tier::OneHour, bar(START, 1.0)));
    let others = run(2, vec![minute(0)]);
    database.save(&[run(1, buckets), others], &[]).unwrap();
    let unknown = test_process_key(77);
    database.save(&[], &[test_process_key(2), unknown]).unwrap();
    database.prune().unwrap();
    let count: i64 = database
        .0
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM process_buckets", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 300 + 1);
    let runs = database.load().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].buckets[0], minute(5));
}

/// A bar is 12 bytes a metric through the last one with a sample, and those
/// left out read empty. One of a version that knows more metrics fails the
/// load with its size, and nothing is deleted (D-120).
#[test]
fn a_bar_this_build_cannot_read_fails_the_load() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    let stored = run(1, vec![(Tier::OneMinute, bar(START, 10.0))]);
    database.save(std::slice::from_ref(&stored), &[]).unwrap();
    let query = |database: &mut ProcessDatabase, sql: &str| -> i64 {
        let connection = database.0.connection().unwrap();
        connection.query_row(sql, [], |row| row.get(0)).unwrap()
    };
    let size = query(
        &mut database,
        "SELECT length(aggregates) FROM process_buckets",
    );
    let used = RunMetric::GpuMemory.index() + 1;
    assert_eq!(size, i64::try_from(12 * used).unwrap());
    let newer = 12 * (RUN_METRICS + 1);
    let update =
        format!("UPDATE process_buckets SET aggregates = zeroblob({newer}) RETURNING tier");
    query(&mut database, &update);
    let error = database.load().unwrap_err().to_string();
    assert!(error.contains(&format!("{newer} bytes")), "{error}");
    assert_eq!(
        query(&mut database, "SELECT count(*) FROM process_buckets"),
        1
    );
    database.save(std::slice::from_ref(&stored), &[]).unwrap();
    assert_eq!(database.load().unwrap(), vec![stored]);
}

/// Dgxtop 2.7 kept the minute a run was in beside the database, in a file:
/// that minute, of a run the database holds and unless it holds the minute
/// itself, goes into the bars and the file is set aside, once.
#[test]
fn the_unfinished_minutes_are_taken_over() {
    let folder = Scratch::new();
    let (mut database, logger) = open(&folder);
    let held = run(1, vec![(Tier::OneMinute, bar(START, 1.0))]);
    database.save(std::slice::from_ref(&held), &[]).unwrap();
    let figures = |count: u32, sum: f64, max: f64| serde_json::json!([{ "count": count, "sum": sum, "max": max }]);
    let filling = serde_json::json!([
        ["Recent", { "start_utc_ns": START + 85_000_000_000_i64, "values": figures(2, 30.0, 20.0) }],
        ["OneMinute", { "start_utc_ns": START + MINUTE, "values": figures(8, 120.0, 40.0) }],
        ["FiveMinutes", { "start_utc_ns": START, "values": figures(68, 900.0, 40.0) }],
    ]);
    let complete = serde_json::json!([
        ["OneMinute", { "start_utc_ns": START, "values": figures(1, 5.0, 5.0) }],
    ]);
    let of = |pid: i64, filling: &serde_json::Value| serde_json::json!({ "key": test_process_key(pid), "recent": [], "filling": filling });
    let recent = serde_json::json!({
        "boot_id": "boot-test",
        "saved_utc_ns": START + 90_000_000_000_i64,
        "runs": [of(1, &filling), of(1, &complete), of(3, &filling)],
    });
    std::fs::write(folder.path("process_recent.json"), recent.to_string()).unwrap();

    let runs = database.load().unwrap();
    let mut taken = RunBucket::new(START + MINUTE);
    taken.values[0] = dgxtop_core::process_history::Aggregate {
        count: 10,
        max: 40.0,
        sum: 150.0,
    };
    let expected = StoredRun {
        buckets: vec![(Tier::OneMinute, bar(START, 1.0)), (Tier::OneMinute, taken)],
        ..held
    };
    assert_eq!(runs, vec![expected.clone()]);
    assert!(!folder.path("process_recent.json").exists());
    let aside = std::fs::read_to_string(folder.path("process_recent.json.before-3")).unwrap();
    assert_eq!(aside, recent.to_string());
    let records = logger.records();
    assert!(records[0].2.contains("1 minutes went"), "{records:?}");
    assert_eq!(database.load().unwrap(), vec![expected]);
    assert_eq!(logger.records().len(), records.len(), "once");
}

#[test]
fn a_broken_short_term_file_is_set_aside() {
    let folder = Scratch::new();
    let (mut database, logger) = open(&folder);
    std::fs::write(folder.path("process_recent.json"), b"{not json").unwrap();
    assert_eq!(database.load().unwrap(), vec![]);
    assert!(folder.path("process_recent.json.before-3").exists());
    let records = logger.records();
    assert!(records[0].2.contains("cannot be read"), "{records:?}");
}
