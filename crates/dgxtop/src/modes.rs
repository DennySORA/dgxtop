//! The short answers, which read nothing of the host: `--version` and
//! `--check-config`.

use std::fmt::Write as _;
use std::process::ExitCode;

use dgxtop_core::config::FileContents;
use dgxtop_manager::StartSettings;

use crate::cli::Cli;
use crate::failure::{Failure, INVALID, print};
use crate::startup;
use crate::version::{self, BuildInfo};

/// `--version`, with everything about the build for `--verbose`.
pub fn print_version(is_verbose: bool) -> ExitCode {
    let build = BuildInfo::current();
    print(&if is_verbose {
        version::verbose(&build, dgxtop_store::sqlite::version())
    } else {
        format!("{}\n", version::short(&build))
    })
}

/// `--check-config`: what is set, and what in the file does not fit.
pub fn check_config(cli: &Cli) -> Result<ExitCode, Failure> {
    let paths = startup::paths(cli)?;
    let options = cli.overrides().map_err(Failure::invalid)?;
    let found = startup::read_settings(&paths.config_file).map_err(Failure::invalid)?;
    let mut text = format!("config file: {}", paths.config_file.display());
    if found.is_none() {
        text.push_str(" (none yet: the defaults hold)");
    }
    writeln!(text, "\nstate dir: {}", paths.state_dir.display()).unwrap_or_default();
    for note in &paths.notes {
        writeln!(text, "note: {note}").unwrap_or_default();
    }
    text.push('\n');
    let FileContents {
        settings: saved,
        ignored,
        ..
    } = found.unwrap_or_default();
    let run = StartSettings {
        saved,
        options,
        trouble: None,
    };
    for ((name, value), (_, saved)) in run.in_force().entries().zip(run.saved.entries()) {
        write!(text, "{name:<28}{value}").unwrap_or_default();
        if value != saved {
            write!(text, " (for this run; saved: {saved})").unwrap_or_default();
        }
        text.push('\n');
    }
    if !ignored.is_empty() {
        text.push_str("\nignored:\n");
    }
    for value in &ignored {
        writeln!(text, "  {value}").unwrap_or_default();
    }
    let printed = print(&text);
    Ok(if ignored.is_empty() {
        printed
    } else {
        ExitCode::from(INVALID)
    })
}
