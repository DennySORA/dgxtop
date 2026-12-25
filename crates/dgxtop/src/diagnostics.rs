//! `--diagnostics-json`: version, dependency, SQLite, capability and bounded
//! health summary.
//!
//! Capabilities come from a real catalog discovery through the adapters'
//! readers; output contains no secrets (host identity is already a hash, no
//! command lines).

use std::collections::BTreeMap;
use std::io;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, bounded};
use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::identity::{AdapterId, HostId};
use dgxtop_core::observation::{CatalogDelta, DiscoverRequest};
use dgxtop_core::ports::{AdapterJob, Dispatch, IngestionCompletion, Logger, NullLogger};
use dgxtop_core::view::HostStatus;
use dgxtop_runtime::clock::{BootClock, host_identity, host_name, kernel_release};
use dgxtop_runtime::readers::Readers;
use serde::Serialize;
use uuid::Uuid;

use crate::cli::Cli;
use crate::modes::{EXIT_FAILURE, fail};
use crate::sources;
use crate::startup;
use crate::version::BuildInfo;

/// Upper bound for the whole discovery pass.
const DISCOVERY_BUDGET: Duration = Duration::from_secs(6);

#[derive(Debug, Serialize)]
struct DiagnosticsReport {
    version: String,
    commit: String,
    toolchain: String,
    target: String,
    profile: String,
    sqlite: String,
    sqlite_gate_ok: bool,
    host_id: String,
    host_name: Option<String>,
    kernel: Option<String>,
    config_file: String,
    state_dir: String,
    config_valid: bool,
    config_error: Option<String>,
    adapters: Vec<AdapterReport>,
    managed_budget_mib: u32,
}

#[derive(Debug, Serialize)]
struct AdapterReport {
    adapter_id: String,
    host_state: String,
    host_detail: Option<String>,
    availability: Option<String>,
    entities: usize,
    sources: usize,
    capabilities: BTreeMap<String, usize>,
    capability_issues: Vec<String>,
    error_code: Option<String>,
}

/// Runs the diagnostics pass and prints one JSON document.
pub fn run(cli: &Cli) -> ExitCode {
    match collect(cli) {
        Ok(report) => match serde_json::to_string_pretty(&report) {
            Ok(text) => {
                crate::output::line(&text);
                ExitCode::SUCCESS
            }
            Err(error) => fail(EXIT_FAILURE, &error.to_string()),
        },
        Err(message) => fail(EXIT_FAILURE, &message),
    }
}

fn collect(cli: &Cli) -> Result<DiagnosticsReport, String> {
    let build = BuildInfo::current();
    let paths = startup::resolve_paths(cli).map_err(|error| error.to_string())?;
    let loaded = startup::load_configuration(cli, &paths, startup::real_filesystem());
    let (effective, config_error) = match &loaded {
        Ok((loaded, _)) => (loaded.effective.clone(), None),
        Err(error) => (
            dgxtop_core::config::Config::defaults().map_err(|defaults| defaults.to_string())?,
            Some(error.to_string()),
        ),
    };
    let clock: Arc<dyn TimeProvider> =
        Arc::new(BootClock::new().map_err(|error| error.to_string())?);
    let host_id = host_identity(std::path::Path::new("/")).map_err(|error| error.to_string())?;
    let reports = discover_adapters(effective.sampling.gpu_enabled, &clock, &host_id)
        .map_err(|error| error.to_string())?;
    Ok(DiagnosticsReport {
        version: build.version.to_owned(),
        commit: build.commit.to_owned(),
        toolchain: build.rustc.to_owned(),
        target: build.target.to_owned(),
        profile: build.profile.to_owned(),
        sqlite: dgxtop_store::sqlite::version().to_owned(),
        // The store does not compile with an older SQLite.
        sqlite_gate_ok: true,
        host_id: host_id.to_string(),
        host_name: host_name().ok(),
        kernel: kernel_release().ok(),
        config_file: paths.config_file.display().to_string(),
        state_dir: paths.state_dir.display().to_string(),
        config_valid: config_error.is_none(),
        config_error,
        adapters: reports,
        managed_budget_mib: effective.store.memory_limit_mib,
    })
}

fn discover_adapters(
    gpu_enabled: bool,
    clock: &Arc<dyn TimeProvider>,
    host_id: &HostId,
) -> io::Result<Vec<AdapterReport>> {
    let sources = sources::live(gpu_enabled, clock, host_id);
    let adapters: Vec<AdapterId> = sources.iter().map(|(id, _)| id.clone()).collect();
    let (sender, completions) = bounded(1024);
    let logger: Arc<dyn Logger> = Arc::new(NullLogger);
    let readers = Readers::start(sources, sender, clock, &logger)?;
    let deadline = Instant::now() + DISCOVERY_BUDGET;
    let catalogs: Vec<_> = adapters
        .iter()
        .map(|adapter| discover_pages(&readers, &completions, adapter, clock.as_ref(), deadline))
        .collect();
    let reports = readers
        .statuses()
        .iter()
        .zip(&catalogs)
        .map(|(status, catalog)| adapter_report(status, catalog))
        .collect();
    readers.stop();
    Ok(reports)
}

fn discover_pages(
    readers: &Readers,
    completions: &Receiver<IngestionCompletion>,
    adapter_id: &AdapterId,
    clock: &dyn TimeProvider,
    deadline: Instant,
) -> Vec<CatalogDelta> {
    let mut pages = Vec::new();
    let mut next_page = Some(0);
    while let Some(page) = next_page.take() {
        let request = DiscoverRequest {
            request_id: Uuid::new_v4(),
            adapter_id: adapter_id.clone(),
            host_generation: 1,
            catalog_revision: 1,
            config_revision: 1,
            deadline_boot_ns: clock.now_boot_ns() + 2 * NANOS_PER_SECOND,
            previous_generation: 0,
            page,
        };
        let request_id = request.request_id;
        let asked = readers.try_dispatch(AdapterJob::Discover(request)).is_ok();
        if asked && let Some(delta) = await_catalog(completions, request_id, deadline) {
            next_page = delta.next_page.filter(|_| !delta.complete);
            pages.push(delta);
        }
    }
    pages
}

fn await_catalog(
    completions: &Receiver<IngestionCompletion>,
    request_id: Uuid,
    deadline: Instant,
) -> Option<CatalogDelta> {
    while Instant::now() < deadline {
        if let Ok(IngestionCompletion::Catalog {
            request_id: id,
            result,
            ..
        }) = completions.recv_timeout(Duration::from_millis(100))
            && id == request_id
        {
            return result.ok();
        }
    }
    None
}

fn adapter_report(status: &HostStatus, catalog: &[CatalogDelta]) -> AdapterReport {
    let mut capabilities: BTreeMap<String, usize> = BTreeMap::new();
    let mut issues = Vec::new();
    for capability in catalog.iter().flat_map(|page| &page.capabilities) {
        let support = format!("{:?}", capability.support).to_lowercase();
        *capabilities.entry(support).or_insert(0) += 1;
        if let Some(reason) = &capability.reason
            && issues.len() < 32
        {
            issues.push(format!("{}: {reason}", capability.capability_id));
        }
    }
    AdapterReport {
        adapter_id: status.adapter_id.clone(),
        host_state: status.state.label().to_owned(),
        host_detail: status.detail.clone(),
        availability: catalog
            .iter()
            .find_map(|page| page.availability)
            .map(|availability| format!("{availability:?}").to_lowercase()),
        entities: catalog.iter().map(|page| page.entities.len()).sum(),
        sources: catalog.iter().map(|page| page.sources.len()).sum(),
        capabilities,
        capability_issues: issues,
        error_code: catalog
            .iter()
            .rev()
            .find_map(|page| page.error_code.clone()),
    }
}
