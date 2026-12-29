//! What the system writes down about its own trouble (D-177): the journal,
//! the counters of the drives and the dumps of a kernel that crashed.
//!
//! The journal has a format of its own, so its program reads it: once in
//! full, then only what is new. Nothing here changes anything.

mod drives;
mod journal;

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use dgxtop_core::errors::InfraError;
use dgxtop_core::event::system::{DriveCounters, SystemLines, SystemLog};
use dgxtop_core::event::timeline::Window;

const JOURNAL: &str = "journalctl";
/// Lines of a boot's end.
const LAST_LINES: &str = "16";
/// Where systemd puts what a crashed kernel left in the firmware's memory.
const DUMPS: &str = "/var/lib/systemd/pstore";
const DUMP_LINES: usize = 32;

/// Asks this machine.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostLog;

/// A program that is asked and says nothing else.
fn quiet(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

impl SystemLog for HostLog {
    fn after(&mut self, cursor: Option<&str>) -> Result<SystemLines, InfraError> {
        let mut command = quiet(JOURNAL);
        command.args(journal::ASK);
        read_lines(&mut command, cursor, journal::matches())
    }

    fn power_after(&mut self, cursor: Option<&str>) -> SystemLines {
        let mut command = quiet(JOURNAL);
        command.args(journal::ASK).arg(journal::POWER_LINES);
        read_lines(&mut command, cursor, journal::POWER_WRITERS).unwrap_or_default()
    }

    fn end_of(&mut self, boot: &str) -> Vec<(i64, String)> {
        let mut command = quiet(JOURNAL);
        command.args(journal::ASK_FOR_THE_END);
        let asked = command
            .args(["-n", LAST_LINES, &format!("_BOOT_ID={boot}")])
            .output();
        let output = asked.map_or_default(|asked| asked.stdout);
        let text = String::from_utf8_lossy(&output);
        text.lines().filter_map(journal::last_line).collect()
    }

    fn drives(&mut self) -> Vec<DriveCounters> {
        drives::counters()
    }

    fn crash_dump(&mut self, from_ms: i64) -> Vec<String> {
        crash_dump(Path::new(DUMPS), from_ms)
    }
}

fn read_lines(
    command: &mut Command,
    cursor: Option<&str>,
    matches: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Result<SystemLines, InfraError> {
    let failed = |error| InfraError::from_io("reading the journal", &error);
    if let Some(cursor) = cursor {
        command.arg(format!("--after-cursor={cursor}"));
    }
    command.args(matches);
    let mut child = command.stdout(Stdio::piped()).spawn().map_err(failed)?;
    let mut found = SystemLines {
        cursor: cursor.map(str::to_owned),
        ..SystemLines::default()
    };
    if let Some(output) = child.stdout.take() {
        for line in BufReader::new(output).lines() {
            journal::take(&line.map_err(failed)?, &mut found);
        }
    }
    // It says 1 where nothing was found.
    child.wait().map_err(failed)?;
    Ok(found)
}

/// Whose lines of the journal are wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinesOf {
    Kernel,
    Everyone,
}

/// Copies all that the journal has of the time in `window` to `output`, as
/// text and up to `most` bytes; whether that was all of it.
///
/// # Errors
///
/// Returns an `InfraError` when the journal cannot be read or `output` not
/// be written.
pub fn copy_journal(
    of: LinesOf,
    window: Window,
    most: u64,
    output: &mut impl Write,
) -> Result<bool, InfraError> {
    let failed = |error: io::Error| InfraError::from_io("copying the journal", &error);
    let mut command = quiet(JOURNAL);
    command
        .args(journal::ASK_FOR_TEXT)
        .arg(format!("--since=@{}", window.from_ms.div_euclid(1_000)))
        .arg(format!("--until=@{}", window.to_ms.div_euclid(1_000) + 1));
    if of == LinesOf::Kernel {
        command.arg("_TRANSPORT=kernel");
    }
    let mut child = command.stdout(Stdio::piped()).spawn().map_err(failed)?;
    let copied = child.stdout.take().map_or(Ok(0), |lines| {
        io::copy(&mut lines.take(most), output).map_err(failed)
    });
    // It may have more to say than anybody listens to.
    child.kill().unwrap_or_default();
    child.wait().map_err(failed)?;
    Ok(copied? < most)
}

/// The end of the newest dump below `folder` since `from_ms`.
fn crash_dump(folder: &Path, from_ms: i64) -> Vec<String> {
    let from = Duration::from_millis(u64::try_from(from_ms).unwrap_or(0));
    let mut found = Vec::new();
    dumps_below(folder, 3, &mut found);
    let changed = |path: &PathBuf| fs::metadata(path).and_then(|it| it.modified()).ok();
    let found = found.into_iter().filter_map(|path| {
        let at = changed(&path)?.duration_since(UNIX_EPOCH).ok()?;
        (at >= from).then_some((at, path))
    });
    let Some((_, newest)) = found.max() else {
        return Vec::new();
    };
    let bytes = fs::read(newest).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let skipped = lines.len().saturating_sub(DUMP_LINES);
    lines.into_iter().skip(skipped).map(str::to_owned).collect()
}

fn dumps_below(folder: &Path, depth: u8, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        if kind.is_dir() && depth > 0 {
            dumps_below(&entry.path(), depth - 1, found);
        } else if kind.is_file() && name.to_string_lossy().starts_with("dmesg") {
            found.push(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    #[test]
    fn the_newest_dump_of_a_crash_is_told_from_its_end() {
        let tree = Tree::new("pstore");
        let lines: Vec<String> = (0..40).map(|line| format!("line {line}")).collect();
        tree.write("/dumps/175/dmesg.txt", &lines.join("\n"));
        tree.write("/dumps/175/console.txt", "no dump");
        let folder = tree.root().place("/dumps");
        let told = crash_dump(&folder, 0);
        let none: [String; 0] = [];
        assert_eq!((told.len(), told[31].as_str()), (32, "line 39"));
        assert_eq!(crash_dump(&folder, i64::MAX), none, "an old one");
        assert_eq!(crash_dump(Path::new("/no/such"), 0), none);
    }
}
