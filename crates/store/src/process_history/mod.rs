//! The process history's stores (D-76, D-77).
//!
//! A long-term SQLite database of runs with the latest buckets of each
//! size, 1 minute to 24 hours ([`database`]), and a short-term JSON file
//! of the live runs' 5 s buckets and the buckets being filled, replaced
//! atomically every 30 s ([`recent`]).
//!
//! The database is opened like the other partitions (0600, no symlinks,
//! format, schema and integrity checked before any write, a file of
//! another format recreated (D-85), `max_page_count`); one still unusable
//! makes every call fail with its reason, and the history stays in memory.
//! A bucket packs 12 bytes a metric.
//!
//! Nothing here decides what is kept (D-94): the history's journal says
//! which buckets and runs go and its requests what to read. The one bound
//! of the store's own is the small database's page cap (`max_page_count`):
//! a write past it fails with `DiskFull` and deletes nothing. No
//! `CapacityPolicy::admit` runs before a write: the database is best
//! effort and reserves room for no outcome, so admission would protect
//! nothing the page cap does not refuse already, and the history's byte
//! budget gives runs way below it.

mod database;
mod recent;

use std::path::PathBuf;
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::ports::{Logger, ProcessHistoryStore};
use dgxtop_core::process_history::{
    BucketRequest, ProcessHistoryJournal, ProcessHistoryLoad, ProcessHistoryLoadRequest,
    RecentHistory, RunBucketRow, StoreUsage,
};

use crate::fs::{FileSystemOps, RealFileSystem};
use crate::sqlite::{Database, Format};

const FORMAT: Format = Format {
    tables: include_str!("schema.sql"),
    tables_version: 3,
    version: 1,
};

/// The process history's stores in dgxtop's state directory.
pub struct ProcessHistoryFiles {
    database: Database,
    /// The short-term file.
    recent_path: PathBuf,
    fs: Box<dyn FileSystemOps>,
}

impl std::fmt::Debug for ProcessHistoryFiles {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProcessHistoryFiles")
            .field("database", &self.database)
            .field("recent_path", &self.recent_path)
            .finish_non_exhaustive()
    }
}

impl ProcessHistoryFiles {
    /// The database at `path`, opened when it is read, and the short-term
    /// file beside it.
    #[must_use]
    pub fn new(path: PathBuf, logger: Arc<dyn Logger>) -> Self {
        Self {
            recent_path: path.with_file_name("process_recent.json"),
            database: Database::new(path, FORMAT, logger),
            fs: Box::new(RealFileSystem),
        }
    }
}

impl ProcessHistoryStore for ProcessHistoryFiles {
    fn load(
        &mut self,
        request: &ProcessHistoryLoadRequest,
    ) -> Result<ProcessHistoryLoad, InfraError> {
        let (runs, buckets) = database::load(self.database.connection()?, request)?;
        // A short-term file that cannot be read only loses the last minutes.
        let recent = recent::read(self.fs.as_ref(), &self.recent_path).ok();
        Ok(ProcessHistoryLoad {
            runs,
            buckets,
            recent,
        })
    }

    fn append(&mut self, journal: &ProcessHistoryJournal) -> Result<StoreUsage, InfraError> {
        database::append(&mut self.database, journal)
    }

    fn save_recent(&mut self, recent: &RecentHistory) -> Result<(), InfraError> {
        recent::write(self.fs.as_ref(), &self.recent_path, recent)
    }

    fn read_run(
        &mut self,
        key: &ProcessKey,
        buckets: &BucketRequest,
    ) -> Result<Vec<RunBucketRow>, InfraError> {
        database::read_run(self.database.connection()?, key, buckets)
    }
}

#[cfg(test)]
mod tests;
