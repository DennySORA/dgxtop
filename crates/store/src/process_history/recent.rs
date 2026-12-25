//! The short-term file (D-76): the live runs' recent buckets as JSON.

use std::path::Path;

use dgxtop_core::errors::InfraError;
use dgxtop_core::process_history::{MAX_LIVE_RUNS, RecentHistory};
use dgxtop_core::tiers::Tier;

use crate::whole_file;

pub(super) fn write(path: &Path, recent: &RecentHistory) -> Result<(), InfraError> {
    let json = serde_json::to_vec(recent).map_err(|error| InfraError::Io {
        operation: "process_recent.encode",
        message: error.to_string(),
    })?;
    whole_file::replace(path, &json)
        .map_err(|error| InfraError::from_io("process_recent.write", &error))
}

/// What the file holds; `None` without one this dgxtop reads, which loses no
/// more than the last minutes.
pub(super) fn read(path: &Path) -> Option<RecentHistory> {
    let json = std::fs::read(path).ok()?;
    let mut recent: RecentHistory = serde_json::from_slice(&json).ok()?;
    bound(&mut recent);
    Some(recent)
}

/// Whatever the file says, no more than the history keeps.
fn bound(recent: &mut RecentHistory) {
    recent.runs.truncate(MAX_LIVE_RUNS);
    for run in &mut recent.runs {
        let excess = run.recent.len().saturating_sub(Tier::Recent.capacity());
        run.recent.drain(..excess);
        run.filling.truncate(Tier::ALL.len());
    }
}
