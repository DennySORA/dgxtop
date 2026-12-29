//! The events and their shared timeline in `events.sqlite3`.

mod moments;
mod retention;
mod usage;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::event::comparison::History;
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::log::LogChanges;
use dgxtop_core::event::system::{EventStore, Progress, StoredEvents};
use dgxtop_core::event::timeline::Window;
use dgxtop_core::event::{EventKind, Logged};
use dgxtop_core::ports::{LogLevel, Logger};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use self::retention::Retention;
use crate::sqlite::{Database, Format, failure};

const FORMAT: Format = Format {
    tables: concat!(include_str!("schema.sql"), include_str!("timeline.sql")),
    tables_version: 2,
    version: 1,
    upgrade: Some(upgrade),
    archive_catalog: Some("events"),
};
const READING: &str = "reading the events";

/// See the module documentation.
#[derive(Debug)]
pub struct EventFile {
    database: Database,
    retention: Retention,
}

impl EventFile {
    #[must_use]
    pub const fn new(path: PathBuf, logger: Arc<dyn Logger>) -> Self {
        Self {
            database: Database::new(path, FORMAT, logger),
            retention: Retention::new(),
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
        read(&reader(path)?, None)
            .map(Some)
            .map_err(failure(READING))
    }

    /// Reads one event without loading the journal or the timeline.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` if the file cannot be read.
    pub fn find(path: &Path, number: i64) -> Result<Option<Logged>, InfraError> {
        reader(path)?
            .query_row(
                "SELECT number,kind,body FROM events WHERE number = ?1",
                [number],
                logged,
            )
            .optional()
            .map(Option::flatten)
            .map_err(failure(READING))
    }

    /// Build the same comparison as the screen without materializing other
    /// incidents' raw traces, logs or readings together in memory.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` if reading the events fails.
    pub fn stop_comparison(path: &Path) -> Result<History, InfraError> {
        let connection = reader(path)?;
        let mut statement = connection
            .prepare("SELECT number,kind,body FROM events WHERE kind IN (?1, ?2, ?3)")
            .map_err(failure(READING))?;
        let kinds = [
            EventKind::SuddenStop,
            EventKind::Restart,
            EventKind::PowerLimit,
        ];
        let rows = statement
            .query_map(kinds.map(EventKind::id), logged)
            .map_err(failure(READING))?;
        let mut history = History::default();
        let mut markers = Vec::new();
        for result in rows {
            if let Some(mut item) = result.map_err(failure(READING))? {
                history.take(&item);
                item.event.power = None;
                item.event.record = None;
                item.event.lines.clear();
                markers.push(item);
            }
        }
        Ok(history.with_limits(&markers))
    }

    /// Visits the complete samples in chronological order, both ends
    /// inclusive. Return false to stop. No read lock spans a callback.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` if the file or a sample cannot be read.
    pub fn visit(
        path: &Path,
        window: Window,
        visit: impl FnMut(Moment) -> bool,
    ) -> Result<(), InfraError> {
        moments::visit(&reader(path)?, window, true, visit).map_err(failure(READING))
    }

    /// Like [`Self::visit`], without inflating the occasional full readings.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` if the file or a sample cannot be read.
    pub fn overview(
        path: &Path,
        window: Window,
        visit: impl FnMut(Moment) -> bool,
    ) -> Result<(), InfraError> {
        moments::visit(&reader(path)?, window, false, visit).map_err(failure(READING))
    }
}

fn reader(path: &Path) -> Result<Connection, InfraError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(path, flags).map_err(failure(READING))
}

impl EventStore for EventFile {
    fn load(&mut self) -> Result<StoredEvents, InfraError> {
        let mut skipped = 0;
        let stored =
            read(self.database.connection()?, Some(&mut skipped)).map_err(failure(READING))?;
        if skipped > 0 {
            self.database.log(
                LogLevel::Warn,
                &format!("skipped {skipped} unreadable black box samples on startup"),
            );
        }
        Ok(stored)
    }

    fn keep(&mut self, moment: &Moment, from_ms: i64) -> Result<(), InfraError> {
        let retention = &mut self.retention;
        let checked = self.database.transaction("keeping the black box", |tx| {
            moments::write(tx, moment)?;
            retention.prune(tx, from_ms)
        })?;
        retention.committed(checked, moment.at_ms);
        Ok(())
    }

    fn moments(&mut self, window: Window, is_full: bool) -> Result<Vec<Moment>, InfraError> {
        let mut found = Vec::new();
        moments::visit(self.database.connection()?, window, is_full, |moment| {
            found.push(moment);
            true
        })
        .map_err(failure(READING))?;
        Ok(found)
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
                    let window = Window::of(logged);
                    transaction
                        .prepare_cached(
                            "INSERT OR REPLACE INTO events(number,kind,body,from_ms,to_ms)
                            VALUES (?1, ?2, ?3, ?4, ?5)",
                        )?
                        .execute(params![
                            logged.number,
                            logged.kind.id(),
                            body,
                            window.map(|span| span.from_ms),
                            window.map(|span| span.to_ms)
                        ])?;
                }
                transaction
                    .prepare_cached("INSERT OR REPLACE INTO progress VALUES (1, ?1)")?
                    .execute([progress])?;
                Ok(())
            })?;
        if !changes.put.is_empty() || !changes.gone.is_empty() {
            self.retention.changed(!changes.gone.is_empty());
        }
        Ok(())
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

fn logged(row: &Row<'_>) -> rusqlite::Result<Option<Logged>> {
    let number = row.get(0)?;
    let (kind, body): (String, String) = (row.get(1)?, row.get(2)?);
    Ok(EventKind::from_id(&kind)
        .zip(unpacked(&body))
        .map(|(kind, event)| Logged {
            number,
            kind,
            event,
        }))
}

fn events(connection: &Connection) -> rusqlite::Result<Vec<Logged>> {
    let mut statement = connection.prepare("SELECT number,kind,body FROM events")?;
    let rows = statement.query_map([], logged)?;
    let mut events = Vec::new();
    for row in rows {
        events.extend(row?);
    }
    Ok(events)
}

fn upgrade(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(include_str!("timeline.sql"))?;
    let mut pin =
        transaction.prepare("UPDATE events SET from_ms = ?1, to_ms = ?2 WHERE number = ?3")?;
    for logged in events(transaction)? {
        if let Some(window) = Window::of(&logged) {
            pin.execute(params![window.from_ms, window.to_ms, logged.number])?;
        }
    }
    Ok(())
}

fn read(connection: &Connection, skipped: Option<&mut usize>) -> rusqlite::Result<StoredEvents> {
    let progress: Option<String> = connection
        .query_row("SELECT body FROM progress", [], |row| row.get(0))
        .optional()?;
    Ok(StoredEvents {
        events: events(connection)?,
        progress: progress
            .and_then(|body| unpacked(&body))
            .unwrap_or_default(),
        moments: moments::recent(connection, skipped)?,
    })
}

#[cfg(test)]
mod tests;
