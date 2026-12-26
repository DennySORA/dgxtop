//! The histories of versions up to 2.7: `history_tiers.sqlite3` with the
//! bars of the machine's series, `process_history.sqlite3` with the runs and
//! theirs, the latest 300 bars of each of twelve sizes.

use std::path::{Path, PathBuf};

use dgxtop_core::bars::Bar;
use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::{HostId, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::ports::LogLevel;
use dgxtop_core::process_history::{RUN_METRICS, RunInfo};
use dgxtop_core::recorded::{Earlier, EarlierBar};
use rusqlite::{Connection, OpenFlags, params};

use super::runs::run_of;
use crate::sqlite::{Database, Unusable};

const SERIES: &str = "history_tiers.sqlite3";
const RUNS: &str = "process_history.sqlite3";
/// Their `application_id` and `user_version`.
const SERIES_STAMPS: (i32, i32) = (0x4447_0002, 1);
const RUNS_STAMPS: (i32, i32) = (0x4447_0001, 3);
/// All of theirs. The last two only have the minute or two before the end
/// that the others lack.
const FILES: [&str; 4] = [SERIES, RUNS, "history.sqlite3", "process_recent.json"];

/// The seconds a bar covers, by the code of its size less one.
const STEPS_S: [i64; 12] = [
    60, 600, 300, 1_800, 3_600, 7_200, 14_400, 21_600, 28_800, 43_200, 64_800, 86_400,
];
/// What a run's bar holds of one metric: how many readings there were, their
/// mean and their peak, four bytes each.
const METRIC_BYTES: usize = 12;

/// Those that lie beside the file at `path`.
pub(super) fn files_beside(path: &Path) -> Vec<PathBuf> {
    let files = FILES.map(|name| path.with_file_name(name));
    files.into_iter().filter(|file| file.is_file()).collect()
}

/// What they hold beside `database`: of the series those of `host`. One that
/// is damaged or no file of theirs is left out, with a line in the log; any
/// other trouble is an error, and the next start tries again.
pub(super) fn read(database: &Database, host: &HostId) -> Result<Earlier, InfraError> {
    let path = |name| database.path().with_file_name(name);
    let series = open(&path(SERIES), SERIES_STAMPS).and_then(|found| {
        found.map_or_else(|| Ok(Vec::new()), |file| Ok(read_series(&file, host)?))
    });
    let runs = open(&path(RUNS), RUNS_STAMPS)
        .and_then(|found| found.map_or_else(|| Ok(Vec::new()), |file| Ok(read_runs(&file)?)));
    Ok(Earlier {
        series: usable(database, SERIES, series)?,
        runs: usable(database, RUNS, runs)?,
    })
}

fn usable<T>(
    database: &Database,
    name: &str,
    found: Result<Vec<T>, Unusable>,
) -> Result<Vec<T>, InfraError> {
    match found {
        Ok(found) => {
            if !found.is_empty() {
                let line = format!("{name}: what it holds goes into the new file");
                database.log(LogLevel::Info, &line);
            }
            Ok(found)
        }
        Err(Unusable::File(problem)) => {
            database.log(
                LogLevel::Warn,
                &format!("{name} is not taken over: {problem}"),
            );
            Ok(Vec::new())
        }
        Err(Unusable::Else(error)) => Err(error),
    }
}

/// `None` when there is no such file.
fn open(path: &Path, stamps: (i32, i32)) -> Result<Option<Connection>, Unusable> {
    if !path.is_file() {
        return Ok(None);
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)?;
    let stamp = |name| connection.pragma_query_value(None, name, |row| row.get(0));
    if (stamp("application_id")?, stamp("user_version")?) != stamps {
        return Err(Unusable::File("written in another format".to_owned()));
    }
    Ok(Some(connection))
}

fn read_series(
    file: &Connection,
    host: &HostId,
) -> rusqlite::Result<Vec<(Series, Vec<EarlierBar>)>> {
    let mut statement = file.prepare(
        "SELECT series_id, metric_id, entity_id, scope FROM tier_series WHERE host_id = ?1",
    )?;
    let mut rows = statement.query([host.as_str()])?;
    let mut series = Vec::new();
    while let Some(row) = rows.next()? {
        let (metric, entity, scope): (String, String, String) =
            (row.get(1)?, row.get(2)?, row.get(3)?);
        if let Some(metric) = Metric::from_id(&metric) {
            let bars = read_series_bars(file, row.get(0)?)?;
            series.push((Series::new(metric, entity, scope), bars));
        }
    }
    Ok(series)
}

fn read_series_bars(file: &Connection, series: i64) -> rusqlite::Result<Vec<EarlierBar>> {
    let mut statement = file.prepare_cached(
        "SELECT tier, start_utc_ns, covered_ns, weighted_sum, coalesce(maximum, 0)
         FROM tier_buckets WHERE series_id = ?1",
    )?;
    let mut rows = statement.query([series])?;
    let mut bars = Vec::new();
    while let Some(row) = rows.next()? {
        let (covered_ns, sum, peak): (i64, f64, f64) = (row.get(2)?, row.get(3)?, row.get(4)?);
        let covered_ns = covered_ns.to_f64_lossy();
        let held_s = covered_ns / NANOS_PER_SECOND.to_f64_lossy();
        let held = (held_s, sum / covered_ns, peak);
        bars.extend(bar_of(row.get(0)?, row.get(1)?, 0, held));
    }
    Ok(bars)
}

fn read_runs(file: &Connection) -> rusqlite::Result<Vec<(RunInfo, Vec<EarlierBar>)>> {
    let mut statement = file.prepare("SELECT * FROM process_runs")?;
    let mut rows = statement.query([])?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(info) = run_of(row)? {
            runs.push((info, read_run_bars(file, row.get("run_id")?)?));
        }
    }
    Ok(runs)
}

/// A reading stood for a second, as the interval was unless it was changed.
fn read_run_bars(file: &Connection, run: i64) -> rusqlite::Result<Vec<EarlierBar>> {
    let mut statement = file.prepare_cached(
        "SELECT tier, start_utc_ns, aggregates FROM process_buckets WHERE run_id = ?1",
    )?;
    let mut rows = statement.query(params![run])?;
    let mut bars = Vec::new();
    while let Some(row) = rows.next()? {
        let (size, start): (i64, i64) = (row.get(0)?, row.get(1)?);
        let (metrics, _) = row.get_ref(2)?.as_blob()?.as_chunks::<METRIC_BYTES>();
        for (part, metric) in (0..).zip(metrics.iter().take(RUN_METRICS)) {
            if let ([count, mean, peak], _) = metric.as_chunks::<4>() {
                let number = |bytes: &[u8; 4]| f64::from(f32::from_le_bytes(*bytes));
                let held_s = f64::from(u32::from_le_bytes(*count));
                bars.extend(bar_of(
                    size,
                    start,
                    part,
                    (held_s, number(mean), number(peak)),
                ));
            }
        }
    }
    Ok(bars)
}

/// `None` for one that holds nothing, or of a size nobody knows.
fn bar_of(
    size: i64,
    start_utc_ns: i64,
    part: u8,
    (held_s, mean, peak): (f64, f64, f64),
) -> Option<EarlierBar> {
    let step_s = *STEPS_S.get(usize::try_from(size - 1).ok()?)?;
    let held_s = held_s.min(step_s.to_f64_lossy());
    let mut bar = Bar::default();
    if held_s > 0.0 && mean.is_finite() {
        bar.hold(held_s, mean, peak.max(mean));
    }
    (!bar.is_empty()).then_some(EarlierBar {
        start_s: start_utc_ns.div_euclid(NANOS_PER_SECOND.cast_signed()),
        step_s,
        part,
        bar,
    })
}
