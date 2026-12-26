//! The file of the events, `events.sqlite3` (D-177), apart from the
//! history's: it is small, and what is in it is kept for years.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::log::LogChanges;
use dgxtop_core::event::system::{EventStore, Progress, StoredEvents};
use dgxtop_core::event::{EventKind, Logged};
use dgxtop_core::ports::Logger;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::sqlite::{Database, Format, failure};

const FORMAT: Format = Format {
    tables: include_str!("schema.sql"),
    tables_version: 1,
    version: 1,
};
const READING: &str = "reading the events";

/// See the module documentation.
#[derive(Debug)]
pub struct EventFile {
    database: Database,
}

impl EventFile {
    #[must_use]
    pub const fn new(path: PathBuf, logger: Arc<dyn Logger>) -> Self {
        Self {
            database: Database::new(path, FORMAT, logger),
        }
    }

    /// Looks into the file at `path` beside the dgxtop that writes it.
    /// `None` where there is none yet.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when it cannot be read.
    pub fn look(path: &Path) -> Result<Option<StoredEvents>, InfraError> {
        if !path.exists() {
            return Ok(None);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(path, flags).map_err(failure(READING))?;
        let query_only = connection.pragma_update(None, "query_only", true);
        query_only.map_err(failure(READING))?;
        read(&connection).map(Some).map_err(failure(READING))
    }
}

impl EventStore for EventFile {
    fn load(&mut self) -> Result<StoredEvents, InfraError> {
        read(self.database.connection()?).map_err(failure(READING))
    }

    fn keep(&mut self, moment: &Moment, from_ms: i64) -> Result<(), InfraError> {
        let body = packed(moment)?;
        self.database
            .transaction("keeping the last minutes", |transaction| {
                transaction
                    .prepare_cached("DELETE FROM moments WHERE at_ms < ?1")?
                    .execute([from_ms])?;
                transaction
                    .prepare_cached("INSERT OR REPLACE INTO moments VALUES (?1, ?2)")?
                    .execute(params![moment.at_ms, body])?;
                Ok(())
            })
    }

    fn save(&mut self, changes: &LogChanges, progress: &Progress) -> Result<(), InfraError> {
        let progress = packed(progress)?;
        let bodies = changes.put.iter().map(|logged| packed(&logged.event));
        let bodies = bodies.collect::<Result<Vec<_>, _>>()?;
        self.database
            .transaction("saving the events", |transaction| {
                for number in &changes.gone {
                    transaction
                        .prepare_cached("DELETE FROM events WHERE number = ?1")?
                        .execute([number])?;
                }
                for (logged, body) in changes.put.iter().zip(&bodies) {
                    transaction
                        .prepare_cached("INSERT OR REPLACE INTO events VALUES (?1, ?2, ?3)")?
                        .execute(params![logged.number, logged.kind.id(), body])?;
                }
                transaction
                    .prepare_cached("INSERT OR REPLACE INTO progress VALUES (1, ?1)")?
                    .execute([progress])?;
                Ok(())
            })
    }
}

fn packed(value: &impl Serialize) -> Result<String, InfraError> {
    serde_json::to_string(value).map_err(|error| InfraError::Database(error.to_string()))
}

/// What the text holds; a build that wrote something else is read as far as
/// it is known.
fn unpacked<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

fn read(connection: &Connection) -> rusqlite::Result<StoredEvents> {
    let mut stored = StoredEvents::default();
    let mut statement = connection.prepare("SELECT number, kind, body FROM events")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (kind, body): (String, String) = (row.get(1)?, row.get(2)?);
        if let (Some(kind), Some(event)) = (EventKind::from_id(&kind), unpacked(&body)) {
            stored.events.push(Logged {
                number: row.get(0)?,
                kind,
                event,
            });
        }
    }
    let progress = "SELECT body FROM progress";
    let progress: Option<String> = connection
        .query_row(progress, [], |row| row.get(0))
        .optional()?;
    let progress = progress.and_then(|body| unpacked(&body));
    stored.progress = progress.unwrap_or_default();
    let mut statement = connection.prepare("SELECT body FROM moments ORDER BY at_ms")?;
    let moments = statement.query_map([], |row| row.get::<_, String>(0))?;
    for body in moments {
        stored.moments.extend(unpacked::<Moment>(&body?));
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::event::Event;
    use dgxtop_core::event::figures::{Column, Kept};
    use dgxtop_core::metric::Metric;
    use dgxtop_core::ports::NullLogger;

    use super::*;
    use crate::scratch::Scratch;

    fn moment(at_ms: i64) -> Moment {
        let column = Column {
            part: "+12 V".to_owned(),
            metric: Metric::BoardVoltage,
            kept: Kept::Lowest,
        };
        Moment {
            at_ms,
            boot: "b".to_owned(),
            figures: vec![(column, 12.1)],
            ..Moment::default()
        }
    }

    #[test]
    fn what_was_kept_is_there_after_a_sudden_end() {
        let folder = Scratch::new();
        let path = folder.path("events.sqlite3");
        assert!(EventFile::look(&path).unwrap().is_none());
        let mut file = EventFile::new(path.clone(), Arc::new(NullLogger));
        assert_eq!(file.load().unwrap().events, []);
        let logged = |number, kind| Logged {
            number,
            kind,
            event: Event::new(number, "sdb", "no answer"),
        };
        let progress = Progress {
            cursor: Some("s=1".to_owned()),
            ..Progress::default()
        };
        let changes = LogChanges {
            put: vec![
                logged(1, EventKind::DriveError),
                logged(2, EventKind::SuddenStop),
            ],
            gone: Vec::new(),
        };
        file.save(&changes, &progress).unwrap();
        let gone = LogChanges {
            put: Vec::new(),
            gone: vec![1],
        };
        file.save(&gone, &progress).unwrap();
        for at_ms in [10, 20, 30] {
            file.keep(&moment(at_ms), 15).unwrap();
        }
        // The writer still has it open, as when the machine stops.
        let stored = EventFile::look(&path).unwrap().unwrap();
        assert_eq!(stored.events, [logged(2, EventKind::SuddenStop)]);
        assert_eq!(stored.progress, progress);
        assert_eq!(stored.moments, [moment(20), moment(30)]);
    }
}
