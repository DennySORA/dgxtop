//! The Process History's file, `process_history.sqlite3`: the runs with
//! their bars of every size (D-76, D-77).
//!
//! The history says what is written, which runs go and when the file is
//! pruned; 300 bars of each size of a run stay.

mod recent;
mod rows;

use std::path::PathBuf;
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::ports::{Logger, ProcessHistoryStore};
use dgxtop_core::process_history::StoredRun;

use crate::sqlite::{Database, Format, failure, keep_newest_bars};

const FORMAT: Format = Format {
    tables: include_str!("schema.sql"),
    tables_version: 3,
    version: 1,
};

/// See the module documentation.
#[derive(Debug)]
pub struct ProcessDatabase(Database);

impl ProcessDatabase {
    /// The database at `path`, opened when it is read; `logger` hears what
    /// became of a file that cannot be used.
    #[must_use]
    pub const fn new(path: PathBuf, logger: Arc<dyn Logger>) -> Self {
        Self(Database::new(path, FORMAT, logger))
    }
}

impl ProcessHistoryStore for ProcessDatabase {
    /// A file that holds something this build cannot read fails the load
    /// before anything is pruned (D-120).
    fn load(&mut self) -> Result<Vec<StoredRun>, InfraError> {
        recent::take_over(&mut self.0)?;
        let runs =
            rows::read(self.0.connection()?).map_err(failure("reading the process history"))?;
        self.prune()?;
        Ok(runs)
    }

    fn save(&mut self, runs: &[StoredRun], gone: &[ProcessKey]) -> Result<(), InfraError> {
        if runs.is_empty() && gone.is_empty() {
            return Ok(());
        }
        self.0
            .transaction("saving the process history", |transaction| {
                for key in gone {
                    rows::delete(transaction, key)?;
                }
                for run in runs {
                    let run_id = rows::write_run(transaction, &run.info)?;
                    for (tier, bar) in &run.buckets {
                        rows::write_bar(transaction, (run_id, *tier), bar)?;
                    }
                }
                Ok(())
            })
    }

    fn prune(&mut self) -> Result<(), InfraError> {
        self.0
            .transaction("pruning the process history", |transaction| {
                keep_newest_bars(transaction, "process_buckets", "run_id").map(|_| ())
            })
    }
}

#[cfg(test)]
mod tests;
