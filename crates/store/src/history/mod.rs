//! The history's file, `recorded.sqlite3` (D-171): the blocks, and which
//! series and runs the numbers in them stand for.
//!
//! What is written and what goes is the history's decision. The files of
//! versions up to 2.7 beside it are read once, while this one is empty, and
//! set aside when it holds what they held.

mod earlier;
mod runs;

use std::path::PathBuf;
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::{HostId, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::ports::{HistoryStore, LogLevel, Logger};
use dgxtop_core::recorded::{BlockId, Changes, Recorded, StoredBlock, StoredSeries};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::aside::retire;
use crate::sqlite::{Database, Format, failure};

const FORMAT: Format = Format {
    tables: include_str!("schema.sql"),
    tables_version: 1,
    version: 3,
    upgrade: None,
    archive_catalog: None,
};

/// See the module documentation.
#[derive(Debug)]
pub struct HistoryFile {
    database: Database,
    /// The host whose series are read and written: a file copied from
    /// another one holds that one's as well.
    host: HostId,
    /// The files of earlier versions found beside it.
    replaced: Vec<PathBuf>,
}

impl HistoryFile {
    /// The database at `path`, opened when it is read; `logger` hears what
    /// became of a file that cannot be used.
    #[must_use]
    pub const fn new(path: PathBuf, host: HostId, logger: Arc<dyn Logger>) -> Self {
        Self {
            database: Database::new(path, FORMAT, logger),
            host,
            replaced: Vec::new(),
        }
    }
}

impl HistoryStore for HistoryFile {
    fn load(&mut self) -> Result<Recorded, InfraError> {
        let connection = self.database.connection()?;
        let mut recorded = read(connection, &self.host).map_err(failure("reading the history"))?;
        self.replaced = earlier::files_beside(self.database.path());
        if recorded.last_number == 0 {
            recorded.earlier = earlier::read(&self.database, &self.host)?;
        }
        Ok(recorded)
    }

    fn read(&mut self, id: BlockId) -> Result<Option<Vec<u8>>, InfraError> {
        self.database
            .connection()?
            .prepare_cached("SELECT packed FROM blocks WHERE code = ?1")
            .and_then(|mut statement| {
                let packed = statement.query_row([id.code()], |row| row.get(0));
                packed.optional()
            })
            .map_err(failure("reading a block of the history"))
    }

    fn save(&mut self, changes: &Changes) -> Result<(), InfraError> {
        let host = &self.host;
        self.database
            .transaction("saving the history", |transaction| {
                delete(transaction, changes)?;
                write(transaction, host, changes)
            })?;
        for file in self.replaced.drain(..) {
            let (level, outcome) = match retire(&file) {
                Ok(aside) => (LogLevel::Info, format!("is now {}", aside.display())),
                Err(error) => (LogLevel::Warn, format!("cannot be set aside: {error}")),
            };
            let line = format!("{} {outcome}", file.display());
            self.database.log(level, &line);
        }
        Ok(())
    }
}

fn delete(transaction: &Transaction<'_>, changes: &Changes) -> rusqlite::Result<()> {
    for number in &changes.gone.series {
        transaction
            .prepare_cached("DELETE FROM series WHERE number = ?1")?
            .execute([number])?;
    }
    for key in &changes.gone.runs {
        runs::delete(transaction, key)?;
    }
    for id in &changes.gone.blocks {
        transaction
            .prepare_cached("DELETE FROM blocks WHERE code = ?1")?
            .execute([id.code()])?;
    }
    Ok(())
}

fn write(transaction: &Transaction<'_>, host: &HostId, changes: &Changes) -> rusqlite::Result<()> {
    for StoredSeries { number, series } in &changes.series {
        transaction
            .prepare_cached("INSERT OR REPLACE INTO series VALUES (?1, ?2, ?3, ?4, ?5)")?
            .execute(params![
                number,
                host.as_str(),
                series.entity.as_str(),
                series.metric.id(),
                series.scope.as_str(),
            ])?;
    }
    for run in &changes.runs {
        runs::write(transaction, run)?;
    }
    for block in &changes.blocks {
        transaction
            .prepare_cached("INSERT OR REPLACE INTO blocks VALUES (?1, ?2, ?3)")?
            .execute(params![block.id.code(), block.is_open, block.packed])?;
    }
    transaction
        .prepare_cached("INSERT OR REPLACE INTO last_number VALUES (1, ?1)")?
        .execute([changes.last_number])?;
    Ok(())
}

/// Everything but the bytes of the closed blocks. A row that names something
/// this build does not know is left out.
fn read(connection: &Connection, host: &HostId) -> rusqlite::Result<Recorded> {
    let last_number = "SELECT coalesce(max(number), 0) FROM last_number";
    let mut recorded = Recorded {
        series: read_series(connection, host)?,
        runs: runs::read(connection)?,
        last_number: connection.query_row(last_number, [], |row| row.get(0))?,
        ..Recorded::default()
    };
    let mut statement = connection
        .prepare("SELECT code, length(packed), CASE is_open WHEN 1 THEN packed END FROM blocks")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let Some(id) = BlockId::from_code(row.get(0)?) else {
            continue;
        };
        match row.get(2)? {
            None => {
                let size = usize::try_from(row.get::<_, i64>(1)?);
                recorded.closed.push((id, size.unwrap_or(usize::MAX)));
            }
            Some(packed) => recorded.open.push(StoredBlock {
                id,
                is_open: true,
                packed,
            }),
        }
    }
    Ok(recorded)
}

fn read_series(connection: &Connection, host: &HostId) -> rusqlite::Result<Vec<StoredSeries>> {
    let mut statement = connection
        .prepare("SELECT number, metric_id, entity_id, scope FROM series WHERE host_id = ?1")?;
    let mut rows = statement.query([host.as_str()])?;
    let mut stored = Vec::new();
    while let Some(row) = rows.next()? {
        let (metric, entity, scope): (String, String, String) =
            (row.get(1)?, row.get(2)?, row.get(3)?);
        if let Some(metric) = Metric::from_id(&metric) {
            stored.push(StoredSeries {
                number: row.get(0)?,
                series: Series::new(metric, entity, scope),
            });
        }
    }
    Ok(stored)
}

#[cfg(test)]
mod tests;
