//! Where each adapter runs.
//!
//! Most read /proc and /sys and run in the thread of their reader. A driver
//! can hang or crash whoever calls it and a dead network mount never
//! returns, so NVML and the file systems run in a child process: this
//! program with `--adapter-host NAME`.

use std::io::{stdin, stdout};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;

use dgxtop_adapters::registry::{AdapterOptions, build_live_adapter, live_manifest};
use dgxtop_adapters::replay::{ReplayAdapter, manifest as replay_manifest};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{AdapterId, HostId};
use dgxtop_core::naming::adapters;
use dgxtop_core::observation::AdapterManifest;
use dgxtop_core::ports::TelemetryPort;
use dgxtop_runtime::clock::{BootClock, host_identity};
use dgxtop_runtime::readers::{Source, become_child, serve, start_child};

use crate::modes::{EXIT_INVALID, fail};

const IN_A_CHILD: [&str; 2] = [adapters::NVML, adapters::FILESYSTEM];

/// An adapter and where it runs.
pub type AdapterSource = (AdapterId, Source);

/// The adapters of this host; NVML only where the GPUs are read.
#[must_use]
pub fn live(
    gpu_enabled: bool,
    clock: &Arc<dyn TimeProvider>,
    host_id: &HostId,
) -> Vec<AdapterSource> {
    adapters::LIVE
        .into_iter()
        .filter(|name| gpu_enabled || *name != adapters::NVML)
        .filter_map(|name| {
            let source = if IN_A_CHILD.contains(&name) {
                Source::Child(Box::new(move || start_child(this_program(name))))
            } else {
                let (clock, host_id) = (Arc::clone(clock), host_id.clone());
                Source::Thread(Box::new(move || build(name, &clock, &host_id)))
            };
            Some((AdapterId::new(name).ok()?, source))
        })
        .collect()
}

/// The program that is running, even where its file has been replaced since:
/// both ends of the wire are then the same.
fn this_program(adapter: &str) -> Command {
    let mut program = Command::new("/proc/self/exe");
    program.arg0("dgxtop").args(["--adapter-host", adapter]);
    program
}

/// The adapter of a fixture file.
///
/// # Errors
///
/// Returns what is wrong with the fixture.
pub fn replay(
    fixture: PathBuf,
    clock: &Arc<dyn TimeProvider>,
    host_id: &HostId,
) -> Result<AdapterSource, String> {
    let adapter_id = AdapterId::new(adapters::REPLAY).map_err(|error| error.to_string())?;
    let (clock, host_id) = (Arc::clone(clock), host_id.clone());
    let build = {
        let adapter_id = adapter_id.clone();
        move || {
            ReplayAdapter::from_path(&fixture, adapter_id.clone(), Arc::clone(&clock), &host_id)
                .map(|adapter| Box::new(adapter) as Box<dyn TelemetryPort>)
                .map_err(|error| error.to_string())
        }
    };
    // A bad file is reported before anything starts.
    build()?;
    Ok((adapter_id, Source::Thread(Box::new(build))))
}

/// What the Manager needs to know of an adapter.
#[must_use]
pub fn manifest(adapter_id: &AdapterId) -> AdapterManifest {
    live_manifest(adapter_id.as_str()).unwrap_or_else(|| replay_manifest(adapter_id))
}

fn build(
    name: &str,
    clock: &Arc<dyn TimeProvider>,
    host_id: &HostId,
) -> Result<Box<dyn TelemetryPort>, String> {
    build_live_adapter(
        name,
        Arc::clone(clock),
        host_id.clone(),
        AdapterOptions::default(),
    )
    .map_err(|error| error.to_string())
}

/// `--adapter-host NAME`: the child process of one adapter.
pub fn run_child(name: &str) -> ExitCode {
    if !IN_A_CHILD.contains(&name) {
        return fail(
            EXIT_INVALID,
            "--adapter-host is how dgxtop starts its own child processes",
        );
    }
    let build_here = || {
        let clock: Arc<dyn TimeProvider> =
            Arc::new(BootClock::new().map_err(|error| error.to_string())?);
        let host_id = host_identity(Path::new("/")).map_err(|error| error.to_string())?;
        build(name, &clock, &host_id)
    };
    become_child();
    serve(build_here, stdin().lock(), stdout().lock());
    ExitCode::SUCCESS
}
