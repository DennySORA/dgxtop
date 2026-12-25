use dgxtop_core::action::Signal;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{Pid, PidNamespace};
use dgxtop_core::process_history::{
    EndCause, KeepLatest, MAX_LISTED_RUNS, ProcessHistoryJournal, RUN_METRICS, RecentHistory,
    RecentRun, RunBucket, RunBucketRow, RunDetails, RunEnd, RunInfo, RunMetric,
};
use dgxtop_core::testing::{FakeClock, MemoryLogger, boot_id, host_id};
use dgxtop_core::tiers::Tier;

use super::*;
use crate::scratch::Scratch;

const MINUTE: i64 = 60 * 1_000_000_000;

fn open(folder: &Scratch) -> ProcessHistoryFiles {
    let path = folder.path("process_history.sqlite3");
    ProcessHistoryFiles::new(path, Arc::new(MemoryLogger::default()))
}

fn clock() -> Arc<FakeClock> {
    FakeClock::new(1_000_000_000)
}

/// Of every stored size, coarsest first, as many as a size keeps.
fn every_size() -> BucketRequest {
    BucketRequest {
        latest: Tier::ALL
            .into_iter()
            .skip(1)
            .rev()
            .map(|tier| (tier, tier.capacity()))
            .collect(),
    }
}

/// What the history asks for at startup.
fn startup() -> ProcessHistoryLoadRequest {
    ProcessHistoryLoadRequest {
        runs: MAX_LISTED_RUNS,
        ended_runs_with_buckets: 32,
        buckets: every_size(),
    }
}

fn now_utc(clock: &FakeClock) -> i64 {
    i64::try_from(clock.now_utc_ns()).unwrap()
}

fn key(pid: i64) -> ProcessKey {
    ProcessKey {
        host_id: host_id("host-a"),
        boot_id: boot_id("boot-a"),
        pid_namespace: PidNamespace::new("pid:[4026531836]").unwrap(),
        pid: Pid::new(pid).unwrap(),
        start_time_ticks: 700,
    }
}

fn run(pid: i64, last_seen_utc_ns: i64, end: Option<RunEnd>) -> RunInfo {
    RunInfo {
        key: key(pid),
        name: "acme_llm.train".to_owned(),
        command: "python -m acme_llm.train --epochs 3".to_owned(),
        cwd: "/home/u/code/acme-llm".to_owned(),
        uid: Some(1000),
        gpus: vec!["GPU 0".to_owned(), "GPU 1".to_owned()],
        started_utc_ns: last_seen_utc_ns - 30 * MINUTE,
        last_seen_utc_ns,
        end,
        details: RunDetails {
            parent_pid: Some(7),
            parent_name: "torchrun".to_owned(),
            executable: "/venv/bin/python3.12".to_owned(),
            cgroup: "/user.slice/user-1000.slice/session-3.scope".to_owned(),
            nice: Some(-5),
        },
    }
}

fn bucket(start_utc_ns: i64, cpu: f64) -> RunBucket {
    let mut bucket = RunBucket::new(start_utc_ns);
    bucket.add(RunMetric::Cpu, Some(cpu));
    bucket.add(RunMetric::Cpu, Some(cpu * 3.0));
    bucket.add(RunMetric::GpuMemory, Some(64.0 * 1024.0 * 1024.0 * 1024.0));
    bucket
}

fn row(pid: i64, tier: Tier, bucket: &RunBucket) -> RunBucketRow {
    RunBucketRow {
        key: key(pid),
        tier,
        bucket: *bucket,
    }
}

/// Runs and buckets written come back at the next start, ends with their
/// causes, and a run written again is updated in place.
#[test]
fn runs_and_buckets_survive_a_restart() {
    let scratch = Scratch::new();
    let clock = clock();
    let now = now_utc(&clock);
    let mut store = open(&scratch);
    let killed = RunEnd {
        utc_ns: now - MINUTE,
        cause: EndCause::SignaledByDgxtop(Signal::Sigkill),
    };
    store
        .append(&ProcessHistoryJournal {
            runs: vec![run(1, now - 2 * MINUTE, None), run(2, now - MINUTE, None)],
            buckets: vec![
                row(1, Tier::OneMinute, &bucket(now - 3 * MINUTE, 10.0)),
                row(1, Tier::OneMinute, &bucket(now - 2 * MINUTE, 20.0)),
                row(1, Tier::TenMinutes, &bucket(now - 10 * MINUTE, 15.0)),
                row(9, Tier::OneMinute, &bucket(now, 1.0)),
            ],
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    store
        .append(&ProcessHistoryJournal {
            runs: vec![run(2, now - MINUTE, Some(killed))],
            buckets: Vec::new(),
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    drop(store);
    let mut store = open(&scratch);
    let load = store.load(&startup()).unwrap();
    assert_eq!(load.runs.len(), 2);
    assert_eq!(load.runs[0].key, key(2), "the last seen first");
    assert_eq!(load.runs[0].end, Some(killed));
    let first = &load.runs[1];
    assert_eq!(first.gpus, vec!["GPU 0".to_owned(), "GPU 1".to_owned()]);
    assert_eq!(first.command, "python -m acme_llm.train --epochs 3");
    assert_eq!(first.cwd, "/home/u/code/acme-llm");
    assert_eq!(first.uid, Some(1000));
    assert_eq!(first.details, run(1, 0, None).details);
    let tiers: Vec<(Tier, i64)> = load
        .buckets
        .iter()
        .map(|row| (row.tier, (row.bucket.start_utc_ns - now) / MINUTE))
        .collect();
    assert_eq!(
        tiers,
        vec![
            (Tier::TenMinutes, -10),
            (Tier::OneMinute, -3),
            (Tier::OneMinute, -2)
        ],
        "ten minutes, then minutes oldest first; no unknown run"
    );
    let cpu = load.buckets[1].bucket.value(RunMetric::Cpu);
    assert_eq!(
        (cpu.count, cpu.mean(), cpu.peak()),
        (2, Some(20.0), Some(30.0))
    );
    assert_eq!(store.read_run(&key(1), &every_size()).unwrap().len(), 3);
    assert_eq!(
        store.read_run(&key(8), &every_size()).unwrap(),
        [] as [dgxtop_core::process_history::RunBucketRow; 0]
    );
}

/// Every end cause round-trips through its columns.
#[test]
fn every_end_cause_is_stored() {
    let scratch = Scratch::new();
    let clock = clock();
    let now = now_utc(&clock);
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
    let mut store = open(&scratch);
    let runs: Vec<RunInfo> = causes
        .iter()
        .zip(1..)
        .map(|(cause, pid)| {
            run(
                pid,
                now - pid * MINUTE,
                Some(RunEnd {
                    utc_ns: now,
                    cause: *cause,
                }),
            )
        })
        .collect();
    store
        .append(&ProcessHistoryJournal {
            runs,
            buckets: Vec::new(),
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    let loaded: Vec<EndCause> = store
        .load(&startup())
        .unwrap()
        .runs
        .iter()
        .filter_map(|run| run.end.map(|end| end.cause))
        .collect();
    assert_eq!(loaded, causes);
}

/// The store deletes nothing on its own (D-94): runs of any age and every
/// bucket written stay until a journal names them.
#[test]
fn nothing_is_deleted_unless_a_journal_says_so() {
    let scratch = Scratch::new();
    let clock = clock();
    let now = now_utc(&clock);
    let day = 24 * 60 * MINUTE;
    let mut store = open(&scratch);
    let minutes = i64::try_from(Tier::OneMinute.capacity()).unwrap() + 5;
    let buckets: Vec<RunBucketRow> = (0..minutes)
        .map(|minute| {
            row(
                1,
                Tier::OneMinute,
                &bucket(now - (minutes - minute) * MINUTE, 1.0),
            )
        })
        .collect();
    let ended = |pid: i64| {
        run(
            pid,
            now - 400 * day + pid * MINUTE,
            Some(RunEnd {
                utc_ns: now - 400 * day,
                cause: EndCause::Exit(0),
            }),
        )
    };
    let mut runs = vec![run(1, now, None)];
    runs.extend((2..=60).map(ended));
    let usage = store
        .append(&ProcessHistoryJournal {
            runs,
            buckets,
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    assert_eq!(usage.runs, 60);
    assert!(usage.used_bytes > 0);
    let everything = BucketRequest {
        latest: vec![(Tier::OneMinute, usize::MAX)],
    };
    let held = store.read_run(&key(1), &everything).unwrap();
    assert_eq!(held.len(), usize::try_from(minutes).unwrap(), "all kept");
    drop(store);
    let mut store = open(&scratch);
    assert_eq!(store.load(&startup()).unwrap().runs.len(), 60);
}

/// A journal's deletions apply after its writes: each size it names keeps
/// its latest buckets, the runs it forgets go with their buckets, and past
/// the runs it keeps the ones last seen longest ago go. The usage it
/// returns counts what is left.
#[test]
fn a_journal_deletes_what_it_names() {
    let scratch = Scratch::new();
    let clock = clock();
    let now = now_utc(&clock);
    let mut store = open(&scratch);
    let runs: Vec<RunInfo> = (1..=5)
        .map(|pid| run(pid, now - pid * MINUTE, None))
        .collect();
    let buckets: Vec<RunBucketRow> = (0..10)
        .map(|minute| {
            row(
                1,
                Tier::OneMinute,
                &bucket(now - (10 - minute) * MINUTE, 1.0),
            )
        })
        .chain([row(2, Tier::OneMinute, &bucket(now - MINUTE, 2.0))])
        .collect();
    let before = store
        .append(&ProcessHistoryJournal {
            runs,
            buckets,
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    assert_eq!(before.runs, 5);
    let after = store
        .append(&ProcessHistoryJournal {
            keep_latest: vec![KeepLatest {
                key: key(1),
                tier: Tier::OneMinute,
                buckets: 3,
            }],
            forget: vec![key(2), key(77)],
            keep_runs: Some(2),
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    assert_eq!(
        after.runs, 2,
        "run 2 forgotten, then the two last seen kept"
    );
    let load = store.load(&startup()).unwrap();
    let kept: Vec<i32> = load.runs.iter().map(|run| run.key.pid.get()).collect();
    assert_eq!(kept, vec![1, 3]);
    let minutes: Vec<i64> = load
        .buckets
        .iter()
        .map(|row| (row.bucket.start_utc_ns - now) / MINUTE)
        .collect();
    assert_eq!(minutes, vec![-3, -2, -1], "run 1 keeps its latest three");
    assert_eq!(
        store.read_run(&key(2), &every_size()).unwrap(),
        [] as [dgxtop_core::process_history::RunBucketRow; 0]
    );
}

/// The load reads what its request asks: the runs last seen up to its
/// count, buckets of the unfinished runs and of the ended ones it asks
/// for, of the sizes it names and as many of each.
#[test]
fn the_load_reads_what_its_request_asks() {
    let scratch = Scratch::new();
    let clock = clock();
    let now = now_utc(&clock);
    let mut store = open(&scratch);
    let ended = |pid: i64| {
        run(
            pid,
            now - pid * MINUTE,
            Some(RunEnd {
                utc_ns: now - pid * MINUTE,
                cause: EndCause::Exit(0),
            }),
        )
    };
    let mut buckets = Vec::new();
    for pid in 1..=4 {
        for minute in 1..=3 {
            buckets.push(row(
                pid,
                Tier::OneMinute,
                &bucket(now - minute * MINUTE, 1.0),
            ));
        }
        buckets.push(row(pid, Tier::OneHour, &bucket(now - 60 * MINUTE, 1.0)));
    }
    store
        .append(&ProcessHistoryJournal {
            runs: vec![run(4, now - 4 * MINUTE, None), ended(1), ended(2), ended(3)],
            buckets,
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    let load = store
        .load(&ProcessHistoryLoadRequest {
            runs: 3,
            ended_runs_with_buckets: 1,
            buckets: BucketRequest {
                latest: vec![(Tier::OneMinute, 2)],
            },
        })
        .unwrap();
    let listed: Vec<i32> = load.runs.iter().map(|run| run.key.pid.get()).collect();
    assert_eq!(listed, vec![1, 2, 3], "the three last seen");
    let with_buckets: Vec<(i32, Tier)> = load
        .buckets
        .iter()
        .map(|row| (row.key.pid.get(), row.tier))
        .collect();
    assert_eq!(
        with_buckets,
        vec![(1, Tier::OneMinute), (1, Tier::OneMinute)],
        "only the latest ended run, two minutes, no hour"
    );
}

/// The short-term file round-trips, is private, and a missing or broken
/// one is no load failure.
#[test]
fn the_short_term_file_is_replaced_atomically_and_read_back() {
    let scratch = Scratch::new();
    let clock = clock();
    let mut store = open(&scratch);
    assert!(
        store.load(&startup()).unwrap().recent.is_none(),
        "no file yet"
    );
    let recent = RecentHistory {
        boot_id: boot_id("boot-a"),
        saved_utc_ns: now_utc(&clock),
        runs: vec![RecentRun {
            key: key(1),
            recent: vec![bucket(0, 5.0)],
            filling: vec![(Tier::OneMinute, bucket(0, 5.0))],
        }],
    };
    store.save_recent(&recent).unwrap();
    store.save_recent(&recent).unwrap();
    let path = scratch.path("process_recent.json");
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
    let leftovers = std::fs::read_dir(&scratch)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with('.'))
        .count();
    assert_eq!(leftovers, 0, "no temporary file stays behind");
    assert_eq!(store.load(&startup()).unwrap().recent, Some(recent));
    std::fs::write(&path, b"{not json").unwrap();
    assert!(store.load(&startup()).unwrap().recent.is_none());
}

/// A bucket packs 12 bytes a metric, through its last metric with a
/// sample, so a run on one GPU leaves the other GPUs' figures out (D-120).
/// A bucket packed before metrics were added reads with them empty; one of
/// more metrics than this version knows does not read (its load fails, and
/// nothing is deleted).
#[test]
fn buckets_pack_twelve_bytes_a_metric_and_back() {
    let mut full = bucket(MINUTE, 10.0);
    full.add(RunMetric::OpenFiles, Some(12.0));
    let packed = database::pack(&full);
    assert_eq!(packed.len(), 12 * (RunMetric::OpenFiles.index() + 1));
    let back = database::unpack(MINUTE, &packed).unwrap();
    assert_eq!(back.value(RunMetric::Cpu).mean(), Some(20.0));
    assert_eq!(back.value(RunMetric::Cpu).peak(), Some(30.0));
    assert_eq!(back.value(RunMetric::Memory).count, 0);
    assert_eq!(back.value(RunMetric::OpenFiles).peak(), Some(12.0));
    assert_eq!(back.value(RunMetric::Gpu0Memory).count, 0, "read empty");
    full.add(RunMetric::Gpu1Device, Some(40.0));
    let with_gpus = database::pack(&full);
    assert_eq!(with_gpus.len(), 12 * (RunMetric::Gpu1Device.index() + 1));
    let back = database::unpack(MINUTE, &with_gpus).unwrap();
    assert_eq!(back.value(RunMetric::Gpu1Device).mean(), Some(40.0));
    assert!(database::unpack(0, &packed[..95]).is_none());
    assert!(database::unpack(0, &[]).is_none());
    let mut longer = with_gpus;
    longer.resize(12 * (RUN_METRICS + 1), 0);
    assert!(database::unpack(MINUTE, &longer).is_none());
}

/// A short-term file of another format is ignored at load and simply
/// replaced by the next save (D-85): no migration, nothing kept aside.
#[test]
fn a_short_term_file_of_another_format_is_replaced() {
    let scratch = Scratch::new();
    let clock = clock();
    let path = scratch.path("process_recent.json");
    std::fs::write(&path, br#"{"version":1,"runs":[["an","older","layout"]]}"#).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let mut store = open(&scratch);
    assert!(store.load(&startup()).unwrap().recent.is_none());
    let recent = RecentHistory {
        boot_id: boot_id("boot-a"),
        saved_utc_ns: now_utc(&clock),
        runs: Vec::new(),
    };
    store.save_recent(&recent).unwrap();
    assert_eq!(store.load(&startup()).unwrap().recent, Some(recent));
    let names: Vec<String> = std::fs::read_dir(&scratch)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("process_recent"))
        .collect();
    assert_eq!(
        names,
        vec!["process_recent.json".to_owned()],
        "nothing kept aside"
    );
}

/// A stored bucket this format never writes is reported, not dropped: the
/// load fails with what is wrong, and the database keeps working.
#[test]
fn an_undecodable_bucket_fails_the_load() {
    let scratch = Scratch::new();
    let clock = clock();
    let now = now_utc(&clock);
    let mut store = open(&scratch);
    store
        .append(&ProcessHistoryJournal {
            runs: vec![run(1, now, None)],
            buckets: vec![row(1, Tier::OneMinute, &bucket(now - MINUTE, 10.0))],
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    // One metric more than this version knows: a newer version's bucket.
    let newer = 12 * (RUN_METRICS + 1);
    store
        .database
        .connection()
        .unwrap()
        .execute(
            &format!("UPDATE process_buckets SET aggregates = zeroblob({newer})"),
            [],
        )
        .unwrap();
    let error = store.load(&startup()).unwrap_err();
    assert!(matches!(error, InfraError::Database(_)), "{error:?}");
    assert!(
        error.to_string().contains(&format!("{newer} bytes")),
        "{error}"
    );
    let error = store.read_run(&key(1), &every_size()).unwrap_err();
    assert!(
        error.to_string().contains(&format!("{newer} bytes")),
        "{error}"
    );
    store
        .append(&ProcessHistoryJournal {
            runs: vec![run(1, now, None)],
            buckets: vec![row(1, Tier::OneMinute, &bucket(now - MINUTE, 10.0))],
            ..ProcessHistoryJournal::default()
        })
        .unwrap();
    assert_eq!(
        store.load(&startup()).unwrap().buckets.len(),
        1,
        "rewritten, read again"
    );
}
