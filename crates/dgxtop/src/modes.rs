//! One-shot command modes that read no hardware and write nothing:
//! `--version` and `--check-config`.

use std::fmt::Write as _;
use std::io::Write;
use std::process::ExitCode;

use dgxtop_core::config::FileContents;
use dgxtop_manager::StartSettings;

use crate::cli::Cli;
use crate::startup::{self, StartupError};
use crate::version::{self, BuildInfo};

/// Exit status for invalid input or configuration.
pub const EXIT_INVALID: u8 = 2;
/// Exit status for runtime failures.
pub const EXIT_FAILURE: u8 = 1;

/// `--version` / `--version --verbose`.
pub fn print_version(verbose: bool) -> ExitCode {
    let build = BuildInfo::current();
    let text = if verbose {
        version::verbose(&build, dgxtop_store::sqlite::version())
    } else {
        format!("{}\n", version::short(&build))
    };
    print_stdout(&text)
}

/// `--check-config`: what is set, and what in the file does not fit.
pub fn check_config(cli: &Cli) -> ExitCode {
    match describe_settings(cli) {
        Ok((text, every_value_fits)) => {
            let printed = print_stdout(&text);
            if every_value_fits {
                printed
            } else {
                ExitCode::from(EXIT_INVALID)
            }
        }
        Err(error) => fail(EXIT_INVALID, &error.to_string()),
    }
}

/// The settings by name, and whether every value in their file fits.
fn describe_settings(cli: &Cli) -> Result<(String, bool), StartupError> {
    let paths = startup::resolve_paths(cli, None)?;
    let options = cli.overrides()?;
    let found = startup::read_settings(&paths.config_file)?;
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
    Ok((text, ignored.is_empty()))
}

/// Writes `text` to the standard output. A closed stream ends nothing:
/// `dgxtop --version | head -0` must not panic.
pub(crate) fn print_stdout(text: &str) -> ExitCode {
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return ExitCode::from(EXIT_FAILURE);
    }
    ExitCode::SUCCESS
}

/// Prints a sanitized error to stderr and returns the exit status.
pub fn fail(code: u8, message: &str) -> ExitCode {
    writeln!(
        std::io::stderr(),
        "dgxtop: {}",
        dgxtop_core::text::sanitize_message(message)
    )
    .unwrap_or_default();
    ExitCode::from(code)
}
