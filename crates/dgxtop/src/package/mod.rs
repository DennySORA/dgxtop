//! The package about the machine's errors (D-184), as the Settings, the
//! System view and `--export-report` have it written.
//!
//! dgxtop may run as root, and the package is for the user in front of it.
//! So it is put together where dgxtop keeps its state, and a program that
//! runs as that user unpacks it in their home: nothing there can lead root
//! to a file of another place.

mod contents;
mod delivery;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use dgxtop_core::event::report::iso_time;
use dgxtop_runtime::clock::local_utc_offset_s;
use dgxtop_runtime::host::recipient;
use dgxtop_store::paths::{StatePaths, ensure_private_dir};

use crate::cli::Cli;
use crate::events::now_ms;
use crate::failure::{Failure, print};
use crate::startup;

/// Where they are put together, beside the state.
const WORKPLACE: &str = "report-in-progress";

pub fn print_path(cli: &Cli) -> Result<ExitCode, Failure> {
    let folder = write(&startup::paths(cli)?)?;
    Ok(print(&format!("{}\n", folder.display())))
}

/// Writes a package; its folder, which has the same as an archive beside it.
pub fn write(paths: &StatePaths) -> Result<PathBuf, Failure> {
    let recipient = recipient().ok_or("nobody knows whose home it goes to: HOME is not set")?;
    let at_ms = now_ms();
    let name = name(at_ms, local_utc_offset_s());
    ensure_private_dir(&paths.state_dir)?;
    let workplace = Workplace::new(paths.state_dir.join(WORKPLACE))?;
    let folder = workplace.0.join(&name);
    fs::create_dir(&folder)?;
    contents::write(&folder, paths, at_ms)?;
    delivery::deliver(&folder, &recipient)
}

/// `20261226-204512`, by local time.
fn name(at_ms: i64, offset_s: i32) -> String {
    let time = iso_time(at_ms, offset_s);
    let (day, clock) = time.split_once('T').unwrap_or((&time, ""));
    let digits = |text: &str, most: usize| -> String {
        text.chars()
            .filter(char::is_ascii_digit)
            .take(most)
            .collect()
    };
    format!("{}-{}", digits(day, 8), digits(clock, 6))
}

/// A private folder that is gone afterwards.
struct Workplace(PathBuf);

impl Workplace {
    /// What an earlier one left there goes first: it was stopped while it
    /// wrote.
    fn new(path: PathBuf) -> Result<Self, Failure> {
        remove(&path)?;
        ensure_private_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Workplace {
    fn drop(&mut self) {
        remove(&self.0).unwrap_or_default();
    }
}

fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_is_named_by_its_time() {
        assert_eq!(name(0, 8 * 3_600), "19700101-080000");
    }
}
