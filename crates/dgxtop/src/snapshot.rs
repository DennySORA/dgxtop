//! `--snapshot-json`: one look at everything, as a document (D-140).
//!
//! The readers run until every rate had its second reading, which follows
//! a quarter of a second after the first. Nothing else of the monitor is
//! there: no screen, no history, no file of its own, so it runs beside a
//! running dgxtop.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, bounded};
use dgxtop_core::clock::{Grid, NANOS_PER_MILLI, TimeProvider, until};
use dgxtop_core::ports::NullLogger;
use dgxtop_core::schedule::{Delivery, Schedule, Wanted};
use dgxtop_core::snapshot_report::{ReportContext, SnapshotReport};
use dgxtop_manager::Telemetry;
use dgxtop_runtime::clock::BootClock;

use crate::cli::Cli;
use crate::failure::{Failure, print, warn};
use crate::sources::Sources;
use crate::startup::Start;

/// The document is taken after this at the latest: what a slow reader did
/// not tell by then says so in it.
const PATIENCE: Duration = Duration::from_secs(10);
/// Deliveries that wait at most.
const INBOX: usize = 64;

/// Prints the document, without what names the host, its hardware and its
/// users where `--redact` asks so (D-145).
pub fn print_document(cli: &Cli) -> Result<ExitCode, Failure> {
    let mut document = take(cli)?;
    if cli.redact {
        document = document.redacted();
    }
    let json = serde_json::to_string_pretty(&document)?;
    Ok(print(&format!("{json}\n")))
}

fn take(cli: &Cli) -> Result<SnapshotReport, Failure> {
    let settings = Start::of(cli)?.settings;
    if let Some(trouble) = &settings.trouble {
        warn(trouble);
    }
    let settings = settings.in_force();
    let clock: Arc<dyn TimeProvider> = Arc::new(BootClock);
    let sources = Sources::of(cli, &clock)?;
    let users = sources.users.clone();
    let wanted = Wanted {
        interval_ms: settings.interval_ms,
        gpus: settings.gpu_enabled,
        gpu_details: true,
        system_details: true,
        processes: Vec::new(),
    };
    let schedule = Arc::new(Schedule::new(wanted, Grid::of(clock.as_ref())));
    let host = sources.host.clone();
    let mut telemetry = Telemetry::new(host, &sources.adapters(), Arc::clone(&schedule));
    let (deliveries, delivered) = bounded(INBOX);
    let readers = sources.read(&schedule, deliveries, &clock, &(Arc::new(NullLogger) as _))?;
    look(&mut telemetry, &delivered, &*clock);
    drop(readers);
    let snapshot = telemetry.state().snapshot();
    if snapshot.revision == 0 {
        return Err("snapshot: nothing could be read within 10 s".into());
    }
    let now_unix_ms = clock.now_utc_ns() / i128::from(NANOS_PER_MILLI);
    let context = ReportContext {
        now_boot_ns: clock.now_boot_ns(),
        now_unix_ms: u64::try_from(now_unix_ms).unwrap_or(0),
        users: &users,
        readers: telemetry.readers(),
    };
    Ok(SnapshotReport::of(snapshot, &context))
}

/// Takes in what is read until there is nothing more to wait for.
fn look(telemetry: &mut Telemetry, delivered: &Receiver<Delivery>, clock: &dyn TimeProvider) {
    let patience_ns = u64::try_from(PATIENCE.as_nanos()).unwrap_or(u64::MAX);
    let give_up_ns = clock.now_boot_ns().saturating_add(patience_ns);
    loop {
        let now_ns = clock.now_boot_ns();
        if telemetry.settles_at().is_some_and(|at_ns| at_ns <= now_ns) {
            telemetry.settle(now_ns);
        }
        if telemetry.is_complete() || now_ns >= give_up_ns {
            return;
        }
        let next_ns = telemetry.settles_at().unwrap_or(give_up_ns);
        let next = delivered.recv_timeout(until(now_ns, next_ns.min(give_up_ns)));
        if let Ok(delivery) = next {
            telemetry.take(delivery, clock.now_boot_ns());
        }
    }
}
