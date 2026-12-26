//! `--events-json`: what went wrong with this machine, as one document that
//! explains itself (D-177), for a person or a program that looks for the
//! cause. It reads beside a running dgxtop and changes nothing.

use std::process::ExitCode;

use dgxtop_adapters::system_log::HostLog;
use dgxtop_core::clock::{NANOS_PER_MILLI, TimeProvider as _};
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::report::{Told, document};
use dgxtop_core::event::system::StoredEvents;
use dgxtop_history::events::Recorder;
use dgxtop_runtime::clock::{BootClock, local_utc_offset_s};
use dgxtop_runtime::host::this_host;
use dgxtop_store::events::EventFile;

use crate::cli::Cli;
use crate::failure::{Failure, print};
use crate::startup;

pub fn print_document(cli: &Cli) -> Result<ExitCode, Failure> {
    let utc_ms = BootClock.now_utc_ns() / i128::from(NANOS_PER_MILLI);
    let utc_ms = i64::try_from(utc_ms).unwrap_or(0);
    let kept = EventFile::look(&startup::paths(cli)?.events_file)?;
    let (stored, trouble) = match kept {
        Some(stored) => (stored, None),
        None => from_the_journal(utc_ms)?,
    };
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

/// Where dgxtop kept nothing yet, the system's journal alone.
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
