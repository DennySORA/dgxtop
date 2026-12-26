//! `--diagnostics-json`: which dgxtop this is, where its files are, and
//! what each adapter finds to read here or misses. It reads no value.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, bounded};
use dgxtop_core::clock::{Grid, TimeProvider};
use dgxtop_core::ports::NullLogger;
use dgxtop_core::reading::{AdapterId, Catalog};
use dgxtop_core::schedule::{Delivery, Schedule, Wanted};
use dgxtop_core::view::{ReaderState, ReaderStatus};
use dgxtop_runtime::clock::BootClock;
use serde::Serialize;

use crate::cli::Cli;
use crate::failure::{Failure, print};
use crate::sources::Sources;
use crate::startup::{self, Start};
use crate::version::BuildInfo;

/// An adapter that found nothing by then is told as it stands.
const PATIENCE: Duration = Duration::from_secs(6);
const INBOX: usize = 64;

#[derive(Debug, Serialize)]
struct Diagnostics {
    version: &'static str,
    commit: &'static str,
    toolchain: &'static str,
    target: &'static str,
    profile: &'static str,
    sqlite: &'static str,
    host_id: String,
    host_name: String,
    kernel: Option<String>,
    config_file: String,
    state_dir: String,
    config_valid: bool,
    config_error: Option<String>,
    adapters: Vec<Found>,
}

/// What one adapter finds here.
#[derive(Debug, Serialize)]
struct Found {
    id: AdapterId,
    state: ReaderState,
    detail: Option<String>,
    entities: usize,
    sources: usize,
    /// What this host does not offer, and why.
    missing: Vec<String>,
}

pub fn print_document(cli: &Cli) -> Result<ExitCode, Failure> {
    let build = BuildInfo::current();
    let paths = startup::paths(cli)?;
    let settings = Start::of(cli)?.settings;
    let clock: Arc<dyn TimeProvider> = Arc::new(BootClock);
    let sources = Sources::here(&clock)?;
    let host = sources.host.clone();
    let gpus = settings.in_force().gpu_enabled;
    let document = Diagnostics {
        version: build.version,
        commit: build.commit,
        toolchain: build.rustc,
        target: build.target,
        profile: build.profile,
        sqlite: dgxtop_store::sqlite::version(),
        host_id: host.id.to_string(),
        host_name: host.name,
        kernel: host.kernel,
        config_file: paths.config_file.display().to_string(),
        state_dir: paths.state_dir.display().to_string(),
        config_valid: settings.trouble.is_none(),
        config_error: settings.trouble,
        adapters: find(sources, gpus, &clock)?,
    };
    let json = serde_json::to_string_pretty(&document)?;
    Ok(print(&format!("{json}\n")))
}

/// Has every adapter look around once.
fn find(
    sources: Sources,
    gpus: bool,
    clock: &Arc<dyn TimeProvider>,
) -> Result<Vec<Found>, Failure> {
    let wanted = Wanted {
        interval_ms: 1_000,
        gpus,
        gpu_details: false,
        system_details: false,
        processes: Vec::new(),
    };
    let schedule = Arc::new(Schedule::new(wanted, Grid::of(clock.as_ref())));
    let adapters = sources.adapters();
    let (deliveries, delivered) = bounded(INBOX);
    let logger = Arc::new(NullLogger) as _;
    let _readers = sources.read(&schedule, deliveries, clock, &logger)?;
    Ok(listen(&adapters, &delivered))
}

fn listen(adapters: &[AdapterId], delivered: &Receiver<Delivery>) -> Vec<Found> {
    let mut statuses: BTreeMap<AdapterId, ReaderStatus> = BTreeMap::new();
    let mut catalogs: BTreeMap<AdapterId, Catalog> = BTreeMap::new();
    let until = Instant::now() + PATIENCE;
    let is_told = |statuses: &BTreeMap<_, ReaderStatus>, catalogs: &BTreeMap<_, _>| {
        adapters.iter().all(|adapter| {
            let state = statuses.get(adapter).map(|status| status.state);
            state.is_some_and(ReaderState::is_unwell) || catalogs.contains_key(adapter)
        })
    };
    while !is_told(&statuses, &catalogs) {
        match delivered.recv_deadline(until) {
            Ok(Delivery::Catalog(adapter, catalog)) => {
                catalogs.insert(adapter, catalog);
            }
            Ok(Delivery::Status(status)) => {
                statuses.insert(status.adapter, status);
            }
            Ok(Delivery::Beat(_)) => {}
            Err(_) => break,
        }
    }
    let found = |adapter: &AdapterId| {
        let status = statuses.remove(adapter);
        let status = status.unwrap_or_else(|| ReaderStatus::starting(*adapter));
        let catalog = catalogs.remove(adapter);
        Found {
            id: *adapter,
            // One that found something answered.
            state: match status.state {
                ReaderState::Starting if catalog.is_some() => ReaderState::Healthy,
                state => state,
            },
            detail: status.detail,
            entities: catalog.as_ref().map_or(0, |found| found.entities.len()),
            sources: catalog.as_ref().map_or(0, |found| found.sources.len()),
            missing: catalog.map_or_else(Vec::new, |found| {
                let missing = found.absent.into_iter();
                missing
                    .map(|absence| format!("{}: {}", absence.what, absence.why))
                    .collect()
            }),
        }
    };
    adapters.iter().map(found).collect()
}
