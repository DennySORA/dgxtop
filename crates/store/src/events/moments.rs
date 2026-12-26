//! Full-resolution black box samples. The chart needs only a shared set of
//! column names and a vector of doubles. The much larger, occasional full
//! readings are compressed separately so wide views never inflate them.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io;

use dgxtop_core::event::figures::{Column, Moment};
use dgxtop_core::event::timeline::Window;
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use rusqlite::types::Type;
use rusqlite::{Connection, Error, OptionalExtension, Result, Row, Transaction, params};

/// Bound how much a damaged compressed row can allocate.
const MAX_DETAILS: usize = 16 * 1024 * 1024;
/// Finish each read before sending a batch to a potentially blocked pipe.
const BATCH: u16 = 64;
/// Enough for the short diagnostic window at full load and, after a gap,
/// the last samples of the previous boot even if startup was interrupted.
const STARTUP: u16 = 512;
const RECENT_MS: i64 = 15 * 60_000;

fn malformed(problem: impl Into<String>) -> Error {
    let error = io::Error::new(io::ErrorKind::InvalidData, problem.into());
    Error::FromSqlConversionFailure(0, Type::Blob, Box::new(error))
}

pub(super) fn write(transaction: &Transaction<'_>, moment: &Moment) -> Result<()> {
    let columns: Vec<_> = moment.figures.iter().map(|(column, _)| column).collect();
    let names =
        serde_json::to_string(&columns).map_err(|e| Error::ToSqlConversionFailure(e.into()))?;
    let known: Option<i64> = transaction
        .prepare_cached("SELECT number FROM layouts WHERE columns = ?1")?
        .query_row([&names], |row| row.get(0))
        .optional()?;
    let layout = match known {
        Some(number) => number,
        None => transaction
            .prepare_cached("INSERT INTO layouts(columns) VALUES (?1)")?
            .insert([names])?,
    };
    let levels: Vec<_> = moment
        .figures
        .iter()
        .flat_map(|(_, value)| value.to_le_bytes())
        .collect();
    let details = compress(moment)?;
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO moments(at_ms,body,layout,levels,details)
             VALUES (?1,?2,?3,?4,?5)",
        )?
        .execute(params![moment.at_ms, moment.boot, layout, levels, details])?;
    Ok(())
}

fn compress(moment: &Moment) -> Result<Option<Vec<u8>>> {
    if moment.everything.is_empty() && moment.programs.is_empty() {
        return Ok(None);
    }
    // Preserve the original double, including low bits of large counters.
    let other: Vec<_> = moment
        .everything
        .iter()
        .map(|(name, number)| (name, number.to_bits()))
        .collect();
    let text = serde_json::to_vec(&(other, &moment.programs))
        .map_err(|e| Error::ToSqlConversionFailure(e.into()))?;
    if text.len() > MAX_DETAILS {
        return Err(malformed("the full black box sample is too large"));
    }
    Ok(Some(compress_to_vec_zlib(&text, 1)))
}

fn expand(moment: &mut Moment, details: &[u8]) -> Result<()> {
    let text = decompress_to_vec_zlib_with_limit(details, MAX_DETAILS).map_err(|error| {
        malformed(format!(
            "damaged black box sample at {}: {error}",
            moment.at_ms
        ))
    })?;
    let (other, programs): (Vec<(String, u64)>, Vec<String>) =
        serde_json::from_slice(&text).map_err(|e| malformed(e.to_string()))?;
    moment.everything = other
        .into_iter()
        .map(|(name, bits)| (name, f64::from_bits(bits)))
        .collect();
    moment.programs = programs;
    Ok(())
}

#[derive(Default)]
struct Layouts(BTreeMap<i64, Vec<Column>>);

impl Layouts {
    fn read(&mut self, connection: &Connection, row: &Row<'_>) -> Result<Moment> {
        let Some(layout) = row.get::<_, Option<i64>>(2)? else {
            let body: String = row.get(1)?;
            return serde_json::from_str(&body).map_err(|e| malformed(e.to_string()));
        };
        if self.0.len() >= 128 {
            self.0.clear();
        }
        let columns = match self.0.entry(layout) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(missing) => {
                let names: String = connection
                    .prepare_cached("SELECT columns FROM layouts WHERE number = ?1")?
                    .query_row([layout], |row| row.get(0))?;
                let columns = serde_json::from_str(&names).map_err(|e| malformed(e.to_string()))?;
                missing.insert(columns)
            }
        };
        let levels: Vec<u8> = row.get(3)?;
        if levels.len() != columns.len() * size_of::<f64>() {
            return Err(malformed("wrong number of black box readings"));
        }
        let (bytes, _) = levels.as_chunks::<8>();
        let values = bytes.iter().copied().map(f64::from_le_bytes);
        let mut moment = Moment {
            at_ms: row.get(0)?,
            boot: row.get(1)?,
            figures: columns.iter().cloned().zip(values).collect(),
            ..Moment::default()
        };
        if let Some(details) = row.get::<_, Option<Vec<u8>>>(4)? {
            expand(&mut moment, &details)?;
        }
        Ok(moment)
    }
}

fn fields(connection: &Connection, full: bool) -> Result<&'static str> {
    let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(if version == 1 {
        "at_ms,body,NULL,NULL,NULL"
    } else if full {
        "at_ms,body,layout,levels,details"
    } else {
        "at_ms,body,layout,levels,NULL"
    })
}

/// During startup count unreadable payloads for a warning: a damaged
/// sample must not prevent the next one from being recorded. Readers and
/// exports instead surface the failure, leaving the affected row intact.
pub(super) fn recent(
    connection: &Connection,
    mut skipped: Option<&mut usize>,
) -> Result<Vec<Moment>> {
    let mut layouts = Layouts::default();
    let fields = fields(connection, true)?;
    let sql = format!("SELECT {fields} FROM moments ORDER BY at_ms DESC LIMIT ?1");
    let mut statement = connection.prepare(&sql)?;
    let mut rows = statement.query([STARTUP])?;
    let mut moments = Vec::new();
    let mut cutoff = None;
    while let Some(row) = rows.next()? {
        let at_ms: i64 = row.get(0)?;
        if skipped.is_none()
            && at_ms < *cutoff.get_or_insert_with(|| at_ms.saturating_sub(RECENT_MS))
        {
            break;
        }
        match (layouts.read(connection, row), skipped.as_deref_mut()) {
            (Ok(moment), _) => moments.push(moment),
            (
                Err(Error::FromSqlConversionFailure(..) | Error::QueryReturnedNoRows),
                Some(count),
            ) => {
                *count += 1;
            }
            (Err(error), _) => return Err(error),
        }
    }
    moments.reverse();
    Ok(moments)
}

pub(super) fn visit(
    connection: &Connection,
    window: Window,
    full: bool,
    mut visit: impl FnMut(Moment) -> bool,
) -> Result<()> {
    let fields = fields(connection, full)?;
    let sql = format!(
        "SELECT {fields} FROM moments WHERE at_ms BETWEEN ?1 AND ?2 ORDER BY at_ms LIMIT ?3"
    );
    let mut statement = connection.prepare(&sql)?;
    let mut layouts = Layouts::default();
    let mut from = window.from_ms;
    while from <= window.to_ms {
        let batch = statement.query_map(params![from, window.to_ms, BATCH], |row| {
            layouts.read(connection, row)
        })?;
        let batch = batch.collect::<Result<Vec<_>>>()?;
        let more = batch.len() == usize::from(BATCH);
        for moment in batch {
            let at_ms = moment.at_ms;
            if !visit(moment) || at_ms >= window.to_ms {
                return Ok(());
            }
            from = at_ms + 1;
        }
        if !more {
            break;
        }
    }
    Ok(())
}
