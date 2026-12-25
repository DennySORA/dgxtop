//! What every mode starts with: where its files are and what is set.

use std::path::Path;

use dgxtop_core::config::{FileContents, Settings};
use dgxtop_core::quality::Namespace;
use dgxtop_manager::StartSettings;
use dgxtop_store::paths::{PathError, StatePaths};
use dgxtop_store::settings::{self, Previous, SettingsFile};
use thiserror::Error;

use crate::cli::{Cli, CliError};

/// Why nothing was started.
#[derive(Debug, Error)]
pub enum StartupError {
    #[error(transparent)]
    Cli(#[from] CliError),
    #[error("path error: {0}")]
    Path(#[from] PathError),
    #[error("configuration error: {0}")]
    Settings(String),
}

/// Namespace of this run: a replay's data is simulated.
#[must_use]
pub const fn namespace_of(cli: &Cli) -> Namespace {
    if cli.replay.is_some() {
        Namespace::Replay
    } else {
        Namespace::Live
    }
}

/// Where this run finds its settings and keeps its state (no I/O); a run
/// that keeps nothing has a `private` folder for the time it takes.
///
/// # Errors
///
/// Returns why a path cannot be told.
pub fn resolve_paths(cli: &Cli, private: Option<&Path>) -> Result<StatePaths, StartupError> {
    let environment = |name: &str| std::env::var(name).ok();
    let state = private.or(cli.state_dir.as_deref());
    Ok(StatePaths::resolve(
        &environment,
        cli.config.as_deref(),
        state,
    )?)
}

/// What the settings' file says; `None` without one.
///
/// # Errors
///
/// Returns why the file cannot be read, with its path.
pub fn read_settings(file: &Path) -> Result<Option<FileContents>, StartupError> {
    settings::read(file)
        .map_err(|error| StartupError::Settings(format!("{}: {error}", file.display())))
}

/// What the run starts with, and the file its changes go to: none in a run
/// that keeps nothing.
///
/// The monitor also starts with a file it cannot read, on the defaults.
///
/// # Errors
///
/// Returns an option that is out of its range and, for a snapshot, why the
/// file cannot be read.
pub fn load_settings(
    cli: &Cli,
    file: &Path,
) -> Result<(StartSettings, Option<SettingsFile>), StartupError> {
    let options = cli.overrides()?;
    // Simulated data is shown with the defaults.
    let found = if cli.replay.is_some() {
        Ok(None)
    } else {
        read_settings(file)
    };
    let (saved, previous, trouble) = match found {
        Ok(found) => {
            let found = found.unwrap_or_default();
            let previous = if found.older {
                Previous::Earlier
            } else {
                Previous::Replaceable
            };
            let trouble = (!found.ignored.is_empty()).then(|| found.ignored.join("; "));
            (found.settings, previous, trouble)
        }
        Err(error) if cli.snapshot_json => return Err(error),
        Err(error) => {
            let trouble = format!(
                "{error}; the defaults hold, and the first change you make \
                 sets this file aside as *.unusable"
            );
            (Settings::default(), Previous::Unusable, Some(trouble))
        }
    };
    let start = StartSettings {
        saved,
        options,
        trouble,
    };
    let kept = (!cli.keeps_private_state()).then(|| SettingsFile::new(file.to_owned(), previous));
    Ok((start, kept))
}
