//! `--events-json`: what went wrong with this machine, as one document that
//! explains itself (D-177), for a person or a program that looks for the
//! cause. `--incident-json` streams the complete trace for a single problem.
//! Both read beside a running dgxtop and change nothing.

use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

use dgxtop_adapters::system_log::HostLog;
use dgxtop_core::clock::{NANOS_PER_MILLI, TimeProvider as _};
use dgxtop_core::event::EventKind;
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::report::{Told, document, event_text, event_text_with_history};
use dgxtop_core::event::system::StoredEvents;
use dgxtop_core::event::timeline::{GAP_MS, Window};
use dgxtop_history::events::Recorder;
use dgxtop_runtime::clock::{BootClock, local_utc_offset_s};
use dgxtop_runtime::host::this_host;
use dgxtop_store::events::EventFile;
use dgxtop_store::paths::StatePaths;
use serde::Serialize;

use crate::cli::Cli;
use crate::failure::{Failure, print};
use crate::startup;

pub fn now_ms() -> i64 {
    let utc_ms = BootClock.now_utc_ns() / i128::from(NANOS_PER_MILLI);
    i64::try_from(utc_ms).unwrap_or(0)
}

pub fn print_document(cli: &Cli) -> Result<ExitCode, Failure> {
    let utc_ms = now_ms();
    let (stored, trouble) = stored(&startup::paths(cli)?, utc_ms)?;
    let told = document(&Told {
        now_ms: utc_ms,
        utc_offset_s: local_utc_offset_s(),
        events: &stored.events,
        survived: stored.progress.survived,
        moments: &stored.moments,
        trouble: trouble.as_deref(),
    });
    let json = serde_json::to_string_pretty(&told)?;
    Ok(print(&format!("{json}\n")))
}

pub fn print_incident(cli: &Cli, number: i64) -> Result<ExitCode, Failure> {
    let path = startup::paths(cli)?.events_file;
    let logged = EventFile::find(&path, number)?.ok_or_else(|| {
        Failure::invalid(format!("no stored event {number} in {}", path.display()))
    })?;
    let window = Window::of(&logged).ok_or_else(|| {
        Failure::invalid(format!(
            "event {number} was an orderly restart and has no incident"
        ))
    })?;
    let offset = local_utc_offset_s();
    let event = if logged.kind == EventKind::SuddenStop {
        event_text_with_history(&logged, offset, &EventFile::stop_comparison(&path)?)
    } else {
        event_text(&logged, offset)
    };
    let mut output = BufWriter::new(io::stdout().lock());
    match stream(&path, window, &event, &mut output) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(ExitCode::FAILURE),
        Err(error) => Err(error.into()),
    }
}

/// A long-running problem can span many hours. Bound the output buffer and
/// stop the reader immediately if the other end of the pipe closes.
fn stream(path: &Path, window: Window, event: &str, output: &mut impl Write) -> io::Result<()> {
    let at_ms = now_ms();
    write!(
        output,
        "{{\"format\":\"dgxtop-incident/1\",\"written_at_ms\":{at_ms},"
    )?;
    write!(output, "\"event\":{event},\"moments\":[")?;
    let mut coverage = Coverage::default();
    let mut written = Ok(());
    let read = EventFile::visit(path, window, |moment| {
        written = coverage.write(output, moment);
        written.is_ok()
    });
    written?;
    let summary = serde_json::to_string(&coverage).map_err(io::Error::other)?;
    write!(output, "],\"coverage\":{summary}")?;
    if let Err(why) = &read {
        let error = serde_json::to_string(&why.to_string()).map_err(io::Error::other)?;
        write!(output, ",\"read_error\":{error}")?;
    }
    writeln!(output, "}}")?;
    output.flush()?;
    read.map_err(io::Error::other)
}

/// Only measured samples count. Gaps are intervals between observations
/// across boots or longer than the timeline's normal cadence.
#[derive(Default, Serialize)]
struct Coverage {
    samples: u64,
    first_ms: Option<i64>,
    last_ms: Option<i64>,
    gaps: u64,
    #[serde(skip)]
    boot: String,
}

impl Coverage {
    fn write(&mut self, output: &mut impl Write, moment: Moment) -> io::Result<()> {
        if let Some(last) = self.last_ms {
            output.write_all(b",")?;
            if self.boot != moment.boot || moment.at_ms.saturating_sub(last) > GAP_MS {
                self.gaps += 1;
            }
        }
        let bytes = serde_json::to_vec(&moment).map_err(io::Error::other)?;
        output.write_all(&bytes)?;
        self.samples += 1;
        self.first_ms.get_or_insert(moment.at_ms);
        self.last_ms = Some(moment.at_ms);
        self.boot = moment.boot;
        Ok(())
    }
}

/// What dgxtop kept, or where it kept nothing yet what the system's journal
/// tells now; and why that could not be read.
pub fn stored(paths: &StatePaths, at_ms: i64) -> Result<(StoredEvents, Option<String>), Failure> {
    EventFile::look(&paths.events_file)?
        .map_or_else(|| from_the_journal(at_ms), |stored| Ok((stored, None)))
}

fn from_the_journal(at_ms: i64) -> Result<(StoredEvents, Option<String>), Failure> {
    let boot = this_host()?.boot.as_str().to_owned();
    let mut recorder = Recorder::open(&boot, Box::new(HostLog), None)?;
    recorder.take(Moment {
        at_ms,
        boot,
        ..Moment::default()
    })?;
    let view = recorder.news().unwrap_or_default();
    let mut events = view.events.clone();
    events.reverse();
    let stored = StoredEvents {
        events,
        ..StoredEvents::default()
    };
    Ok((stored, view.trouble.clone()))
}
