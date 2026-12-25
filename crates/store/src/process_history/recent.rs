//! `process_recent.json`, in which versions up to 2.7 kept what the running
//! runs used last, every 30 seconds. The minute each was in is nowhere else.
//! It is taken over once; then the file is set aside.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::ports::LogLevel;
use dgxtop_core::process_history::{Aggregate, RunBucket};
use dgxtop_core::tiers::Tier;
use serde::Deserialize;

use super::rows;
use crate::aside::retire;
use crate::sqlite::Database;

#[derive(Deserialize)]
struct Recent {
    runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    key: ProcessKey,
    /// The bars it was filling, by the name of their size.
    filling: Vec<(String, Bar)>,
}

#[derive(Deserialize)]
struct Bar {
    start_utc_ns: i64,
    values: Vec<Figures>,
}

#[derive(Deserialize)]
struct Figures {
    count: u32,
    sum: f64,
    max: f32,
}

pub(super) fn take_over(database: &mut Database) -> Result<(), InfraError> {
    let path = database.path().with_file_name("process_recent.json");
    let outcome = match read(&path) {
        Ok(None) => return Ok(()),
        Ok(Some(recent)) => {
            let copied =
                database.transaction("taking process_recent.json over", |transaction| {
                    let mut copied = 0;
                    for run in &recent.runs {
                        for minute in last_minutes(run) {
                            copied += rows::write_lacking_minute(transaction, &run.key, &minute)?;
                        }
                    }
                    Ok(copied)
                })?;
            format!("{copied} minutes went into the runs' bars")
        }
        Err(problem) => format!("cannot be read: {problem}"),
    };
    let aside = retire(&path)
        .map_err(|error| InfraError::from_io("setting process_recent.json aside", &error))?;
    let line = format!("{} is now {}, {outcome}", path.display(), aside.display());
    database.log(LogLevel::Info, &line);
    Ok(())
}

/// `None` when there is no such file.
fn read(path: &Path) -> Result<Option<Recent>, String> {
    match std::fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| error.to_string()),
    }
}

/// The minute a run was filling, with the five seconds before the file was
/// written, which may have begun the next one.
fn last_minutes(run: &Run) -> impl Iterator<Item = RunBucket> {
    let mut minutes = BTreeMap::new();
    let fine = |size: &str| size == "OneMinute" || size == "Recent";
    for (_, bar) in run.filling.iter().filter(|(size, _)| fine(size)) {
        let start = Tier::OneMinute.align(bar.start_utc_ns, 0);
        let minute = minutes
            .entry(start)
            .or_insert_with(|| RunBucket::new(start));
        for (value, held) in minute.values.iter_mut().zip(&bar.values) {
            value.merge(&Aggregate {
                count: held.count,
                max: held.max,
                sum: held.sum,
            });
        }
    }
    minutes.into_values()
}
