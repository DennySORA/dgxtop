//! The log file. A thread of its own writes it, so nobody who logs waits
//! for the disk.
//!
//! It tells what changed or went wrong, never what is read on each beat.
//! A full file becomes the earlier one (`dgxtop.log.1`), and there is only
//! one of those.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use dgxtop_core::clock::{TimeProvider, civil_from_days};
use dgxtop_core::errors::InfraError;
use dgxtop_core::ports::{LogLevel, Logger};
use dgxtop_core::text::sanitize_message;

/// Lines that wait for the disk at most; one is a kilobyte at most.
const QUEUE: usize = 256;
/// A file this large is full.
const FULL_BYTES: u64 = 4 << 20;

/// Takes what is told and leaves the writing to its thread. Dropped, it
/// still has everything written that waits.
pub struct FileLogger {
    entries: Sender<Entry>,
    /// Lines that found no room, or that the disk did not take.
    lost: Arc<AtomicU64>,
    clock: Arc<dyn TimeProvider>,
}

enum Entry {
    Line(String),
    /// Answered when everything before it is written.
    Flush(Sender<()>),
}

impl std::fmt::Debug for FileLogger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("FileLogger").finish_non_exhaustive()
    }
}

impl FileLogger {
    /// Goes on with the log at `path`, or starts it. The folder must be
    /// there and belong to this user alone.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the file cannot be opened or its thread
    /// does not start.
    pub fn start(path: &Path, clock: Arc<dyn TimeProvider>) -> Result<Self, InfraError> {
        let failed = |error: io::Error| InfraError::from_io("log", &error);
        let file = LogFile::open(path, FULL_BYTES).map_err(failed)?;
        let (logger, entries) = Self::with_room_for(QUEUE, clock);
        let writer = Writer {
            file,
            lost: Arc::clone(&logger.lost),
            clock: Arc::clone(&logger.clock),
        };
        std::thread::Builder::new()
            .name("log".to_owned())
            .spawn(move || writer.run(&entries))
            .map_err(failed)?;
        Ok(logger)
    }

    fn with_room_for(lines: usize, clock: Arc<dyn TimeProvider>) -> (Self, Receiver<Entry>) {
        let (entries, taken) = bounded(lines);
        let logger = Self {
            entries,
            lost: Arc::default(),
            clock,
        };
        (logger, taken)
    }

    /// Waits until everything told so far is written, at most `patience`.
    pub fn flush(&self, patience: Duration) {
        let until = Instant::now() + patience;
        let (written, is_written) = bounded(1);
        let flush = Entry::Flush(written);
        if self.entries.send_deadline(flush, until).is_ok() {
            is_written.recv_deadline(until).unwrap_or_default();
        }
    }
}

impl Logger for FileLogger {
    fn log(&self, level: LogLevel, target: &'static str, message: &str) {
        let line = line(self.clock.now_utc_ns(), level, target, message);
        if self.entries.try_send(Entry::Line(line)).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// `2026-09-21T14:13:20.123Z WARN readers: …`, whatever the message holds.
fn line(utc_ns: i128, level: LogLevel, target: &str, message: &str) -> String {
    const DAY_MS: i64 = 86_400_000;
    let now_ms = i64::try_from(utc_ns.div_euclid(1_000_000)).unwrap_or(0);
    let (year, month, day) = civil_from_days(now_ms.div_euclid(DAY_MS));
    let ms = now_ms.rem_euclid(DAY_MS);
    let (hours, minutes) = (ms / 3_600_000, ms / 60_000 % 60);
    let (seconds, ms) = (ms / 1_000 % 60, ms % 1_000);
    let level = match level {
        LogLevel::Error => "ERROR",
        LogLevel::Warn => "WARN",
        LogLevel::Info => "INFO",
        LogLevel::Debug => "DEBUG",
    };
    let message = sanitize_message(message);
    format!(
        "{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}.{ms:03}Z \
         {level} {target}: {message}\n"
    )
}

/// The thread's side.
struct Writer {
    file: LogFile,
    lost: Arc<AtomicU64>,
    clock: Arc<dyn TimeProvider>,
}

impl Writer {
    fn run(mut self, entries: &Receiver<Entry>) {
        for entry in entries {
            self.tell_what_was_lost();
            match entry {
                Entry::Line(line) => self.write(&line, 1),
                Entry::Flush(written) => written.send(()).unwrap_or_default(),
            }
        }
    }

    fn tell_what_was_lost(&mut self) {
        let lost = self.lost.swap(0, Ordering::Relaxed);
        if lost > 0 {
            let told = format!("{lost} lines were lost");
            let line = line(self.clock.now_utc_ns(), LogLevel::Warn, "log", &told);
            self.write(&line, lost);
        }
    }

    /// Without it, as many lines are missing as it `stands_for`.
    fn write(&mut self, line: &str, stands_for: u64) {
        if self.file.append(line).is_err() {
            self.lost.fetch_add(stands_for, Ordering::Relaxed);
        }
    }
}

struct LogFile {
    path: PathBuf,
    full_bytes: u64,
    file: File,
    bytes: u64,
}

impl LogFile {
    fn open(path: &Path, full_bytes: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            full_bytes,
            bytes: file.metadata()?.len(),
            file,
        })
    }

    fn append(&mut self, line: &str) -> io::Result<()> {
        let bytes = u64::try_from(line.len()).unwrap_or(u64::MAX);
        if self.bytes > 0 && self.bytes.saturating_add(bytes) > self.full_bytes {
            self.begin_anew()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.bytes += bytes;
        Ok(())
    }

    /// What is full takes the place of the earlier file.
    fn begin_anew(&mut self) -> io::Result<()> {
        match fs::rename(&self.path, self.path.with_added_extension("1")) {
            // Somebody took it away: it needs no other place.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        *self = Self::open(&self.path, self.full_bytes)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, symlink};

    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::scratch::Scratch;

    const LONG: Duration = Duration::from_secs(5);

    fn names(folder: &Scratch) -> Vec<String> {
        let files = fs::read_dir(folder.path()).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<String> = names.collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_line_says_when_how_bad_and_who() {
        let told = |utc_ns, message| line(utc_ns, LogLevel::Warn, "readers", message);
        assert_eq!(
            told(1_790_000_000_123_456_789, "late\u{1b}[31m\nagain"),
            "2026-09-21T14:13:20.123Z WARN readers: late again\n"
        );
        assert_eq!(told(-1, "x"), "1969-12-31T23:59:59.999Z WARN readers: x\n");
        assert_eq!(
            told(i128::MAX, "x"),
            "1970-01-01T00:00:00.000Z WARN readers: x\n"
        );
    }

    #[test]
    fn the_log_goes_on_where_it_ended_and_is_for_this_user_alone() {
        let folder = Scratch::new("log");
        let path = folder.path().join("dgxtop.log");
        for message in ["first", "second"] {
            let logger = FileLogger::start(&path, FakeClock::new(0)).unwrap();
            logger.log(LogLevel::Info, "test", message);
            logger.flush(LONG);
        }
        let log = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert!(lines[0].ends_with("Z INFO test: first"), "{log}");
        assert!(lines[1].ends_with("Z INFO test: second"), "{log}");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_full_file_becomes_the_only_earlier_one() {
        let folder = Scratch::new("full");
        let path = folder.path().join("dgxtop.log");
        let mut file = LogFile::open(&path, 30).unwrap();
        for number in 0..10 {
            file.append(&format!("line {number} of it\n")).unwrap();
        }
        assert_eq!(names(&folder), ["dgxtop.log", "dgxtop.log.1"]);
        let read = |name: &str| fs::read_to_string(folder.path().join(name)).unwrap();
        assert_eq!(read("dgxtop.log.1"), "line 6 of it\nline 7 of it\n");
        assert_eq!(read("dgxtop.log"), "line 8 of it\nline 9 of it\n");
        // A file somebody took away is started again; a line larger than a
        // file has one of its own.
        fs::remove_file(&path).unwrap();
        let large = "x".repeat(50);
        file.append(&large).unwrap();
        file.append("next\n").unwrap();
        assert_eq!(read("dgxtop.log.1"), large);
        assert_eq!(read("dgxtop.log"), "next\n");
    }

    #[test]
    fn whoever_logs_never_waits_and_what_is_lost_is_told() {
        let folder = Scratch::new("lost");
        let path = folder.path().join("dgxtop.log");
        let clock = FakeClock::new(0);
        // Nobody writes yet, as on a disk that hangs.
        let (logger, entries) = FileLogger::with_room_for(2, clock.clone());
        for message in ["a", "b", "c", "d"] {
            logger.log(LogLevel::Error, "test", message);
        }
        logger.flush(Duration::from_millis(10));
        // The disk takes nothing: a file opened to read only.
        let mut file = LogFile::open(&path, FULL_BYTES).unwrap();
        file.file = File::open(&path).unwrap();
        let mut writer = Writer {
            file,
            lost: Arc::clone(&logger.lost),
            clock,
        };
        writer.tell_what_was_lost();
        writer.write("e\n", 1);
        writer.file = LogFile::open(&path, FULL_BYTES).unwrap();
        drop(logger);
        writer.run(&entries);
        let log = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 3, "{log}");
        assert!(lines[0].ends_with("WARN log: 3 lines were lost"), "{log}");
        assert!(lines[2].ends_with("ERROR test: b"), "{log}");
    }

    #[test]
    fn a_log_that_cannot_be_written_is_an_error() {
        let folder = Scratch::new("refused");
        let start = |name: &str| FileLogger::start(&folder.path().join(name), FakeClock::new(0));
        assert!(start("no/such/folder.log").is_err());
        folder.write("target", "");
        symlink("target", folder.path().join("link.log")).unwrap();
        assert!(start("link.log").is_err(), "a link leads anywhere");
        assert!(start("own.log").is_ok());
    }
}
