//! `history.sqlite3`, the minutes versions up to 2.7 kept beside the bars.
//! The last minutes before such a version ended are nowhere else, and the
//! bars that were not full yet are made of them. They are taken over once;
//! then the file is set aside.

use std::path::Path;

use dgxtop_core::errors::InfraError;
use dgxtop_core::ports::LogLevel;
use rusqlite::{Connection, ErrorCode};

use crate::aside::retire;
use crate::sqlite::Database;

/// Adds the minutes the bars lack, of those that still are among the latest
/// 300 of the series the file knows. A minute's start was taken from two
/// clocks and lies some nanoseconds beside it.
const TAKE_OVER: &str = "
    INSERT OR IGNORE INTO main.tier_buckets
    SELECT series.series_id, 1,
           CAST(strftime('%s', minute.start_utc, '+1 second') AS INTEGER) / 60 * 60000000000
               AS start_utc_ns,
           sum(CAST(minute.covered_ns AS INTEGER)), sum(minute.weighted_sum),
           min(minute.minimum), max(minute.maximum), 0, NULL
    FROM archive.history_buckets AS minute
    JOIN archive.history_segments AS segment USING (segment_id)
    JOIN main.tier_series AS series USING (host_id, entity_id, metric_id, scope)
    WHERE minute.weighted_sum IS NOT NULL AND minute.start_utc > (
        SELECT strftime('%Y-%m-%dT%H:%M:%SZ', max(start_utc), '-300 minutes')
        FROM archive.history_buckets)
    GROUP BY series.series_id, start_utc_ns";

pub(super) fn take_over(database: &mut Database) -> Result<(), InfraError> {
    let archive = database.path().with_file_name("history.sqlite3");
    if !archive.exists() {
        return Ok(());
    }
    let (level, outcome) = match copy_minutes(database.connection()?, &archive) {
        Err(error) if !is_the_files_fault(&error) => {
            (LogLevel::Warn, format!("not taken over: {error}"))
        }
        copied => {
            let aside = retire(&archive)
                .map_err(|error| InfraError::from_io("setting history.sqlite3 aside", &error))?;
            let what = copied.map_or_else(
                |error| format!("cannot be read: {error}"),
                |minutes| format!("{minutes} minutes went into the history's bars"),
            );
            (
                LogLevel::Info,
                format!("is now {}, {what}", aside.display()),
            )
        }
    };
    database.log(level, &format!("{} {outcome}", archive.display()));
    Ok(())
}

/// A full disk or a held lock says nothing about the file: the next start
/// tries again.
fn is_the_files_fault(error: &rusqlite::Error) -> bool {
    !matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DiskFull | ErrorCode::DatabaseBusy | ErrorCode::SystemIoFailure)
    )
}

fn copy_minutes(connection: &Connection, archive: &Path) -> rusqlite::Result<usize> {
    connection.execute(
        "ATTACH DATABASE ?1 AS archive",
        [archive.to_string_lossy().as_ref()],
    )?;
    let copied = connection.execute(TAKE_OVER, []);
    connection.execute_batch("DETACH DATABASE archive")?;
    copied
}
