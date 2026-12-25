//! What a run starts with: where its files are and what is set.

use std::path::Path;

use dgxtop_core::config::{FileContents, Settings};
use dgxtop_manager::StartSettings;
use dgxtop_store::paths::StatePaths;
use dgxtop_store::settings::{self, Previous, SettingsFile};

use crate::cli::Cli;
use crate::failure::Failure;

/// What a run starts with.
#[derive(Debug)]
pub struct Start {
    pub settings: StartSettings,
    /// What it leaves behind; `None` for a run that keeps nothing.
    pub kept: Option<Kept>,
}

/// Where a run keeps what outlives it.
#[derive(Debug)]
pub struct Kept {
    pub paths: StatePaths,
    pub settings: SettingsFile,
}

impl Start {
    /// The monitor also starts with a settings' file it cannot read, on the
    /// defaults: the screen tells of it.
    pub fn of(cli: &Cli) -> Result<Self, Failure> {
        let options = cli.overrides().map_err(Failure::invalid)?;
        if cli.replay.is_some() {
            // Simulated data is shown with the defaults.
            let settings = StartSettings {
                options,
                ..StartSettings::default()
            };
            return Ok(Self {
                settings,
                kept: None,
            });
        }
        let paths = paths(cli)?;
        let (saved, previous, trouble) = match read_settings(&paths.config_file) {
            Ok(found) => told_by(found.unwrap_or_default()),
            Err(failure) if cli.keeps_nothing() => return Err(Failure::invalid(failure)),
            Err(why) => {
                let trouble = format!(
                    "{why}; the defaults hold, and the first change you make \
                     sets this file aside as *.unusable"
                );
                (Settings::default(), Previous::Unusable, Some(trouble))
            }
        };
        let kept = (!cli.keeps_nothing()).then(|| Kept {
            settings: SettingsFile::new(paths.config_file.clone(), previous),
            paths,
        });
        let settings = StartSettings {
            saved,
            options,
            trouble,
        };
        Ok(Self { settings, kept })
    }
}

/// What the file sets, what becomes of it with the first change, and what
/// in it does not fit.
fn told_by(file: FileContents) -> (Settings, Previous, Option<String>) {
    let previous = if file.older {
        Previous::Earlier
    } else {
        Previous::Replaceable
    };
    let trouble = (!file.ignored.is_empty()).then(|| file.ignored.join("; "));
    (file.settings, previous, trouble)
}

/// Where this run finds its settings and keeps its state; nothing is
/// opened.
pub fn paths(cli: &Cli) -> Result<StatePaths, Failure> {
    let environment = |name: &str| std::env::var(name).ok();
    let (config, state) = (cli.config.as_deref(), cli.state_dir.as_deref());
    StatePaths::resolve(&environment, config, state)
        .map_err(|error| Failure::invalid(format!("path error: {error}")))
}

/// What the settings' file says, `None` without one, or why it cannot be
/// read.
pub fn read_settings(file: &Path) -> Result<Option<FileContents>, String> {
    let read = settings::read(file);
    read.map_err(|error| format!("configuration error: {}: {error}", file.display()))
}
