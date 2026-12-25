//! The file across restarts, its bounds, and the archive it takes over.

use dgxtop_core::entity;
use dgxtop_core::testing::{MemoryLogger, host};
use dgxtop_core::tiers::TIER_BUCKETS;

use super::*;
use crate::scratch::Scratch;

const MINUTE: i64 = 60 * 1_000_000_000;
/// 2026-11-07T11:50:00Z.
const START: i64 = 1_794_052_200 * 1_000_000_000;

fn open(folder: &Scratch) -> (OverviewDatabase, Arc<MemoryLogger>) {
    open_on(folder, host().id)
}

fn open_on(folder: &Scratch, host: HostId) -> (OverviewDatabase, Arc<MemoryLogger>) {
    let logger = Arc::new(MemoryLogger::default());
    let path = folder.path("history_tiers.sqlite3");
    (OverviewDatabase::new(path, host, logger.clone()), logger)
}

fn power(entity: &str) -> Series {
    Series::new(Metric::GpuPowerDraw, entity, entity::SCOPE_GPU)
}

fn bar(start: i64, value: f64) -> OverviewBucket {
    let mut bar = OverviewBucket::new(start);
    bar.hold(value, 30_000_000_000);
    bar.hold(value / 3.0, 11);
    bar
}

fn stored(entity: &str, buckets: Vec<(Tier, OverviewBucket)>) -> StoredSeries {
    StoredSeries {
        series: power(entity),
        buckets,
    }
}

/// Bars come back at the next start bit for bit, each size oldest first; one
/// written again replaces the earlier and one that holds nothing is left out.
#[test]
fn bars_survive_a_restart_exactly() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    assert_eq!(database.load().unwrap(), vec![]);
    let minutes = [bar(START + MINUTE, 40.0), bar(START, 30.0)];
    let first = stored(
        "gpu:0",
        vec![
            (Tier::OneMinute, minutes[0]),
            (Tier::OneMinute, minutes[1]),
            (Tier::OneHour, bar(START, 35.0)),
            (Tier::OneDay, OverviewBucket::new(START)),
        ],
    );
    let other = stored("gpu:1", vec![(Tier::FiveMinutes, bar(START, 1.0))]);
    database.save(&[first, other.clone()]).unwrap();
    let again = stored("gpu:0", vec![(Tier::OneMinute, bar(START + MINUTE, 50.0))]);
    database.save(&[again]).unwrap();
    drop(database);
    let expected = stored(
        "gpu:0",
        vec![
            (Tier::OneMinute, minutes[1]),
            (Tier::OneMinute, bar(START + MINUTE, 50.0)),
            (Tier::OneHour, bar(START, 35.0)),
        ],
    );
    assert_eq!(open(&folder).0.load().unwrap(), vec![expected, other]);
}

/// The file of another host, copied along with the folder, shows nothing of
/// that host here, and nothing in it is lost.
#[test]
fn the_series_of_another_host_stay_its_own() {
    let folder = Scratch::new();
    let bars = |value| vec![stored("gpu:0", vec![(Tier::OneMinute, bar(START, value))])];
    for (host, value) in [("host-a", 30.0), ("host-b", 70.0)] {
        let (mut database, _) = open_on(&folder, host.into());
        assert_eq!(database.load().unwrap(), []);
        database.save(&bars(value)).unwrap();
    }
    let (mut first, _) = open_on(&folder, "host-a".into());
    assert_eq!(first.load().unwrap(), bars(30.0));
}

/// A metric a later version names is left out, and its bars stay.
#[test]
fn an_unknown_metric_is_left_out() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    let known = stored("gpu:0", vec![(Tier::OneMinute, bar(START, 1.0))]);
    let other = stored("gpu:1", vec![(Tier::OneMinute, bar(START, 2.0))]);
    database.save(&[known.clone(), other]).unwrap();
    let connection = database.database.connection().unwrap();
    connection
        .execute(
            "UPDATE tier_series SET metric_id = 'gpu.later' WHERE entity_id = 'gpu:1'",
            [],
        )
        .unwrap();
    assert_eq!(database.load().unwrap(), [known]);
    let connection = database.database.connection().unwrap();
    let series: i64 = connection
        .query_row("SELECT count(*) FROM tier_series", [], |row| row.get(0))
        .unwrap();
    assert_eq!(series, 2);
}

/// The file keeps the latest bars of each size and the series read last.
#[test]
fn the_file_keeps_as_much_as_the_charts_show() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    database.load().unwrap();
    let kept = i64::try_from(TIER_BUCKETS).unwrap();
    let minutes = (0..kept + 60)
        .map(|minute| (Tier::OneMinute, bar(START + minute * MINUTE, 1.0)))
        .collect();
    let mut all = vec![stored("gpu:0", minutes)];
    for container in 0..MAX_OVERVIEW_SERIES {
        let seen = i64::try_from(container).unwrap() * MINUTE;
        let name = format!("netif:{container}");
        all.push(stored(
            &name,
            vec![(Tier::OneMinute, bar(START + seen, 1.0))],
        ));
    }
    database.save(&all).unwrap();
    database.prune().unwrap();
    let left = read(database.database.connection().unwrap(), &host().id).unwrap();
    assert_eq!(left.len(), MAX_OVERVIEW_SERIES);
    assert_eq!(left[0].buckets.len(), TIER_BUCKETS);
    assert_eq!(left[0].buckets[0].1.start_utc_ns, START + 60 * MINUTE);
    assert_eq!(
        left[1].series,
        power("netif:1"),
        "the first to end gives way"
    );
}

/// What versions up to 2.7 wrote beside the bars. Their minutes began some
/// nanoseconds beside the full minute.
fn write_archive(folder: &Scratch) {
    let archive = Connection::open(folder.path("history.sqlite3")).unwrap();
    archive
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE history_segments (segment_id TEXT PRIMARY KEY, host_id TEXT,
                 entity_id TEXT, metric_id TEXT, scope TEXT);
             CREATE TABLE history_buckets (segment_id TEXT, start_utc TEXT, covered_ns TEXT,
                 weighted_sum REAL, minimum REAL, maximum REAL);",
        )
        .unwrap();
    let series = power("gpu:0");
    for (segment, entity) in [("a", "gpu:0"), ("b", "gpu:0"), ("c", "never:charted")] {
        archive
            .execute(
                "INSERT INTO history_segments VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    segment,
                    host().id.as_str(),
                    entity,
                    series.metric.id(),
                    series.scope.as_str()
                ],
            )
            .unwrap();
    }
    let rows: [(&str, &str, i64, Option<f64>); 6] = [
        ("a", "2026-11-07T11:49:59.999999969Z", 30, Some(9e10)),
        ("a", "2026-11-07T11:51:00.000000031Z", 40, Some(8e10)),
        ("b", "2026-11-07T11:51:40.000000000Z", 20, Some(1e10)),
        ("a", "2026-11-07T11:52:00.000000000Z", 60, None),
        ("c", "2026-11-07T11:51:00.000000000Z", 60, Some(6e10)),
        ("a", "2026-11-07T06:00:00.000000000Z", 60, Some(6e10)),
    ];
    for (segment, start, seconds, sum) in rows {
        let covered = format!("{:020}", seconds * 1_000_000_000);
        archive
            .execute(
                "INSERT INTO history_buckets VALUES (?1, ?2, ?3, ?4, 1.0, 2.0)",
                params![segment, start, covered, sum],
            )
            .unwrap();
    }
}

/// The minutes only the archive of an earlier version holds become bars, one
/// the file has stays as it is, and the archive is set aside as it was.
#[test]
fn the_archive_of_an_earlier_version_is_taken_over_once() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder);
    database.load().unwrap();
    let kept = bar(START, 3.0);
    database
        .save(&[stored("gpu:0", vec![(Tier::OneMinute, kept)])])
        .unwrap();
    drop(database);
    write_archive(&folder);
    let (mut database, logger) = open(&folder);
    let loaded = database.load().unwrap();
    assert_eq!(loaded.len(), 1);
    let taken = OverviewBucket {
        start_utc_ns: START + MINUTE,
        covered_ns: 60_000_000_000,
        weighted_sum: 9e10,
        minimum: 1.0,
        maximum: 2.0,
    };
    assert_eq!(
        loaded[0].buckets,
        vec![(Tier::OneMinute, kept), (Tier::OneMinute, taken)]
    );
    let lines = logger.records();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].2.contains("history.sqlite3.before-3, "),
        "{lines:?}"
    );
    drop(database);
    let names = ["history.sqlite3.before-3", "history_tiers.sqlite3"];
    assert_eq!(folder.names(), names);
    let minutes: i64 = Connection::open(folder.path(names[0]))
        .unwrap()
        .query_row("SELECT count(*) FROM history_buckets", [], |row| row.get(0))
        .unwrap();
    assert_eq!(minutes, 6);
}

/// An archive nobody can read is set aside too, and the bars stay.
#[test]
fn an_unreadable_archive_is_out_of_the_way() {
    let folder = Scratch::new();
    std::fs::write(folder.path("history.sqlite3"), [7; 9_000]).unwrap();
    let (mut database, logger) = open(&folder);
    assert_eq!(database.load().unwrap(), vec![]);
    assert!(logger.records()[0].2.contains("cannot be read"));
    drop(database);
    assert_eq!(
        folder.names(),
        ["history.sqlite3.before-3", "history_tiers.sqlite3"]
    );
}
