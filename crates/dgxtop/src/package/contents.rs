//! What goes into the package. A part that cannot be had is left out with a
//! word in its place: the rest is worth having.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use dgxtop_adapters::system_log::{LinesOf, copy_journal};
use dgxtop_core::event::EventsView;
use dgxtop_core::event::comparison::History;
use dgxtop_core::event::package::{
    self, EVENTS, INCIDENTS, Incident, KERNEL_LOG, LOG, MACHINE, NOW, POWER, READINGS, README,
    SOURCES, SYSTEM_LOG, Sheet,
};
use dgxtop_core::event::report::{Told, document};
use dgxtop_core::event::timeline::Window;
use dgxtop_runtime::clock::local_utc_offset_s;
use dgxtop_runtime::host::this_host;
use dgxtop_store::events::EventFile;
use dgxtop_store::paths::StatePaths;

use crate::events::stored;
use crate::failure::Failure;

/// Of the journal around one incident, and of dgxtop's own log.
const MOST_OF_THE_JOURNAL: u64 = 8 << 20;
const MOST_OF_THE_LOG: u64 = 4 << 20;
/// Another dgxtop that looks at the machine has this long: a driver that
/// hangs keeps it from ending.
const LOOK_WITHIN: Duration = Duration::from_secs(20);
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// What tells the machine and its driver. Reading them asks no device.
const TOLD_BY: [&str; 6] = [
    "/etc/os-release",
    "/proc/version",
    "/proc/cmdline",
    "/proc/driver/nvidia/version",
    "/proc/meminfo",
    "/proc/modules",
];

pub fn write(folder: &Path, paths: &StatePaths, at_ms: i64) -> Result<(), Failure> {
    let (kept, trouble) = stored(paths, at_ms)?;
    let offset_s = local_utc_offset_s();
    let told = Told {
        now_ms: at_ms,
        utc_offset_s: offset_s,
        events: &kept.events,
        survived: kept.progress.survived,
        moments: &kept.moments,
        trouble: trouble.as_deref(),
    };
    let latest_first = kept.events.iter().rev().cloned().collect();
    let view = EventsView::new(latest_first, trouble.clone(), true);
    let host = this_host().map_or_else(|_| "this machine".to_owned(), |host| host.name);
    fs::write(folder.join(README), package::readme(&told, &view, &host))?;
    let events = serde_json::to_string_pretty(&document(&told))?;
    fs::write(folder.join(EVENTS), events)?;
    fs::write(folder.join(MACHINE), machine())?;
    or_why(&folder.join(LOG), |file| end_of(&paths.log_file, file))?;
    let looks = [
        (POWER, "--power-json"),
        (NOW, "--snapshot-json"),
        (SOURCES, "--diagnostics-json"),
    ];
    let looks = looks.map(|(name, question)| Look::start(folder.join(name), question, paths));
    for incident in package::incidents(&view) {
        let folder = folder.join(INCIDENTS).join(incident.folder(offset_s));
        fs::create_dir_all(&folder)?;
        write_incident(&folder, &incident, paths, offset_s, &view.comparison)?;
    }
    for look in looks {
        look?.finish()?;
    }
    Ok(())
}

fn write_incident(
    folder: &Path,
    incident: &Incident<'_>,
    paths: &StatePaths,
    offset_s: i32,
    history: &History,
) -> Result<(), Failure> {
    let events = serde_json::to_string_pretty(&incident.events(offset_s, history))?;
    fs::write(folder.join(EVENTS), events)?;
    for (name, of) in [
        (KERNEL_LOG, LinesOf::Kernel),
        (SYSTEM_LOG, LinesOf::Everyone),
    ] {
        or_why(&folder.join(name), |file| {
            let is_all = copy_journal(of, incident.window, MOST_OF_THE_JOURNAL, file)
                .map_err(io::Error::other)?;
            if !is_all {
                write!(file, "\n[dgxtop: cut here, there is more in the journal]\n")?;
            }
            Ok(())
        })?;
    }
    or_why(&folder.join(READINGS), |file| {
        readings(&paths.events_file, incident.window, offset_s, file)
    })?;
    Ok(())
}

/// Fills a new file, or says in it why it holds no more.
fn or_why(
    path: &Path,
    write_in: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    if let Err(why) = write_in(&mut file) {
        writeln!(file, "[dgxtop: not to be had: {why}]")?;
    }
    file.flush()
}

/// Every reading of the time in `window`: one look for its columns, one for
/// the values, so that nothing is held in memory.
fn readings(
    events_file: &Path,
    window: Window,
    offset_s: i32,
    file: &mut impl Write,
) -> io::Result<()> {
    let mut columns = BTreeSet::new();
    if events_file.exists() {
        let found = EventFile::overview(events_file, window, |moment| {
            columns.extend(moment.figures.into_iter().map(|(column, _)| column));
            true
        });
        found.map_err(io::Error::other)?;
    }
    let Some(sheet) = Sheet::new(columns) else {
        return writeln!(file, "[dgxtop: nothing was recorded at that time]");
    };
    file.write_all(sheet.head().as_bytes())?;
    let mut written = Ok(());
    let found = EventFile::overview(events_file, window, |moment| {
        written = file.write_all(sheet.row(&moment, offset_s).as_bytes());
        written.is_ok()
    });
    written?;
    found.map_err(io::Error::other)
}

/// The last part of a log, from a whole line on.
fn end_of(log: &Path, file: &mut impl Write) -> io::Result<()> {
    let mut log = File::open(log)?;
    let length = log.metadata()?.len();
    let skipped = length.saturating_sub(MOST_OF_THE_LOG);
    log.seek(SeekFrom::Start(skipped))?;
    let mut text = Vec::new();
    log.take(MOST_OF_THE_LOG).read_to_end(&mut text)?;
    let whole = text.iter().position(|byte| *byte == b'\n' && skipped > 0);
    file.write_all(
        text.get(whole.map_or(0, |end| end + 1)..)
            .unwrap_or_default(),
    )
}

fn machine() -> String {
    let told = TOLD_BY.into_iter().filter_map(|path| {
        let bytes = fs::read(path).ok()?;
        Some(format!("== {path}\n{}\n", String::from_utf8_lossy(&bytes)))
    });
    told.collect()
}

/// Another dgxtop that prints one of its documents into a file.
struct Look {
    program: std::process::Child,
    until: Instant,
}

impl Look {
    fn start(file: std::path::PathBuf, question: &str, paths: &StatePaths) -> io::Result<Self> {
        // The one that runs, also once the file was replaced by a newer one.
        let mut program = Command::new("/proc/self/exe");
        program
            .arg(question)
            .arg("--config")
            .arg(&paths.config_file);
        if question == "--power-json" {
            program.arg("--state-dir").arg(&paths.state_dir);
        }
        program
            .stdin(Stdio::null())
            .stdout(File::create(file)?)
            .stderr(Stdio::null());
        Ok(Self {
            program: program.spawn()?,
            until: Instant::now() + LOOK_WITHIN,
        })
    }

    /// Waits for it only so long.
    fn finish(mut self) -> io::Result<()> {
        while self.program.try_wait()?.is_none() {
            if Instant::now() >= self.until {
                // In the kernel's hands it may not even end now.
                return self.program.kill();
            }
            thread::sleep(LOOK_AGAIN);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_is_told_from_a_whole_line_on() {
        let folder = std::env::temp_dir().join(format!("dgxtop-log-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let log = folder.join("log");
        let line = "a line of the log\n";
        let most = usize::try_from(MOST_OF_THE_LOG).unwrap();
        let of = |lines: usize| {
            fs::write(&log, line.repeat(lines)).unwrap();
            let mut told = Vec::new();
            end_of(&log, &mut told).unwrap();
            told
        };
        assert_eq!(of(3), line.repeat(3).as_bytes());
        let cut = of(most / line.len() + 100);
        assert!(cut.len() <= most && cut.starts_with(line.as_bytes()));
        assert_eq!(cut.len() % line.len(), 0);
        let path = folder.join("missing");
        or_why(&path, |file| end_of(&folder.join("no-log"), file)).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("not to be had"));
        fs::remove_dir_all(&folder).unwrap();
    }
}
