//! The SQLite files of the state directory: one way to open them, to write
//! and to say what failed.
//!
//! dgxtop stamps every file it creates with its magic, the version of the
//! file's format and the version of its tables. A file with other stamps, or
//! one SQLite finds damaged, is not converted: it is deleted with its
//! journals and created afresh, once, with a line in the log (D-85). What is
//! not the file's fault, such as a full disk or a lock held by a program that
//! looks into it, leaves the file alone.

use std::fmt;
use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dgxtop_core::errors::InfraError;
use dgxtop_core::ports::{LogLevel, Logger};
use dgxtop_core::text::sanitize_message;
use dgxtop_core::tiers::TIER_BUCKETS;
use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};

use crate::fs::PRIVATE_FILE_MODE;

/// The oldest SQLite with the fix for a journal reset that lost data.
const _: () = assert!(rusqlite::ffi::SQLITE_VERSION_NUMBER >= 3_051_003);

/// "DG", the high half of the `application_id` of dgxtop's files; the low
/// half is the version of the file's format.
const FORMAT_MAGIC: i32 = 0x4447_0000;
/// The most room a database takes on the disk; past it writes fail.
const MAX_PAGES: i64 = 64 * 1024 * 1024 / 4096;
/// What the journal keeps after its pages went into the database.
const MAX_JOURNAL_BYTES: i64 = 4 * 1024 * 1024;
/// How long a write waits for a program that looks into the file.
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

/// The version of the SQLite built into dgxtop.
#[must_use]
pub fn version() -> &'static str {
    rusqlite::version()
}

/// What a database of dgxtop's holds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Format {
    /// Creates the tables in an empty file.
    pub tables: &'static str,
    /// `PRAGMA user_version`: the version of the tables.
    pub tables_version: i32,
    /// Raised when what the file holds changes its meaning. Files of any
    /// other version start over, empty.
    pub version: u16,
}

impl Format {
    const fn stamps(&self) -> (i32, i32) {
        (FORMAT_MAGIC | self.version as i32, self.tables_version)
    }
}

/// One database file, opened at its first use: off the start-up path, on the
/// thread that writes it.
pub(crate) struct Database {
    path: PathBuf,
    format: Format,
    logger: Arc<dyn Logger>,
    connection: Option<Connection>,
}

impl fmt::Debug for Database {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Database")
            .field("path", &self.path)
            .field("is_open", &self.connection.is_some())
            .finish_non_exhaustive()
    }
}

impl Database {
    pub(crate) const fn new(path: PathBuf, format: Format, logger: Arc<dyn Logger>) -> Self {
        Self {
            path,
            format,
            logger,
            connection: None,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// One line of the log about this file.
    pub(crate) fn log(&self, level: LogLevel, line: &str) {
        self.logger.log(level, "store", line);
    }

    pub(crate) fn connection(&mut self) -> Result<&mut Connection, InfraError> {
        match &mut self.connection {
            Some(connection) => Ok(connection),
            closed => {
                let opened = open(&self.path, &self.format, self.logger.as_ref())?;
                Ok(closed.insert(opened))
            }
        }
    }

    /// Runs `work` as one transaction: all of it is stored or nothing.
    pub(crate) fn transaction<T>(
        &mut self,
        operation: &'static str,
        work: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, InfraError> {
        let connection = self.connection()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failure(operation))?;
        let done = work(&transaction).map_err(failure(operation))?;
        transaction.commit().map_err(failure(operation))?;
        Ok(done)
    }
}

/// The error of a failed `operation`.
pub(crate) fn failure(operation: &'static str) -> impl Fn(rusqlite::Error) -> InfraError {
    move |error| match error.sqlite_error_code() {
        Some(ErrorCode::DiskFull) => InfraError::DiskFull { operation },
        _ => InfraError::Database(sanitize_message(&format!("{operation}: {error}"))),
    }
}

/// Cuts a table of bars to the latest [`TIER_BUCKETS`] of each `owner` and
/// size: the older ones are in the coarser sizes already.
pub(crate) fn keep_newest_bars(
    transaction: &Transaction<'_>,
    table: &str,
    owner: &str,
) -> rusqlite::Result<usize> {
    transaction.execute(
        &format!(
            "DELETE FROM {table} WHERE ({owner}, tier, start_utc_ns) IN (
                SELECT {owner}, tier, start_utc_ns FROM (
                    SELECT {owner}, tier, start_utc_ns, row_number() OVER (
                        PARTITION BY {owner}, tier ORDER BY start_utc_ns DESC) AS place
                    FROM {table})
                WHERE place > ?1)"
        ),
        [i64::try_from(TIER_BUCKETS).unwrap_or(i64::MAX)],
    )
}

/// Deletes a database and its journals; one that is not there is no error.
pub(crate) fn delete_database(path: &Path) -> io::Result<()> {
    for ending in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(ending);
        match std::fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Why a file cannot be used.
enum Unusable {
    /// What is wrong with the file itself: it starts over.
    File(String),
    Else(InfraError),
}

impl From<rusqlite::Error> for Unusable {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                Self::File(sanitize_message(&error.to_string()))
            }
            _ => Self::Else(failure("opening a database")(error)),
        }
    }
}

/// The database at `path`, created when it is missing. One that cannot be
/// used goes and a new one takes its place.
fn open(path: &Path, format: &Format, logger: &dyn Logger) -> Result<Connection, InfraError> {
    let problem = match open_as_found(path, format) {
        Ok(connection) => return Ok(connection),
        Err(Unusable::Else(error)) => return Err(error),
        Err(Unusable::File(problem)) => problem,
    };
    delete_database(path).map_err(|error| InfraError::from_io("deleting a database", &error))?;
    let line = format!("{} deleted and created afresh: {problem}", path.display());
    logger.log(LogLevel::Info, "store", &line);
    open_as_found(path, format).map_err(|again| match again {
        Unusable::File(problem) => InfraError::Database(problem),
        Unusable::Else(error) => error,
    })
}

fn open_as_found(path: &Path, format: &Format) -> Result<Connection, Unusable> {
    create_private(path)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut connection = Connection::open_with_flags(path, flags)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let empty = is_empty(&connection, format)?;
    // A commit is on the disk when it returns: what was kept last before
    // the machine hung is what is looked at first.
    connection.execute_batch(&format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA max_page_count = {MAX_PAGES};
         PRAGMA journal_size_limit = {MAX_JOURNAL_BYTES};"
    ))?;
    if empty {
        let (stamp, tables_version) = format.stamps();
        let transaction = connection.transaction()?;
        transaction.execute_batch(format.tables)?;
        transaction.pragma_update(None, "user_version", tables_version)?;
        transaction.pragma_update(None, "application_id", stamp)?;
        transaction.commit()?;
    }
    Ok(connection)
}

/// Creates the file, readable by nobody else, unless it exists; one that is
/// a link or another user's cannot be used.
fn create_private(path: &Path) -> Result<(), Unusable> {
    let io_error =
        |error: io::Error| Unusable::Else(InfraError::from_io("opening a database", &error));
    match std::fs::symlink_metadata(path) {
        Ok(found) if !found.is_file() => Err(Unusable::File("not a regular file".to_owned())),
        Ok(found) if found.uid() != nix::unistd::geteuid().as_raw() => {
            Err(Unusable::File("the file of another user".to_owned()))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(PRIVATE_FILE_MODE)
            .open(path)
            .map(|_| ())
            .map_err(io_error),
        Err(error) => Err(io_error(error)),
    }
}

/// Whether nothing was ever written to the file; an error unless it is this
/// build's and undamaged.
fn is_empty(connection: &Connection, format: &Format) -> Result<bool, Unusable> {
    let stamps: (i32, i32) = (
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?,
        connection.pragma_query_value(None, "user_version", |row| row.get(0))?,
    );
    let objects: i64 =
        connection.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if stamps == (0, 0) && objects == 0 {
        return Ok(true);
    }
    if stamps != format.stamps() {
        return Err(Unusable::File("written in another format".to_owned()));
    }
    let verdict: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if verdict == "ok" {
        Ok(false)
    } else {
        Err(Unusable::File(sanitize_message(&verdict)))
    }
}

#[cfg(test)]
mod tests;
