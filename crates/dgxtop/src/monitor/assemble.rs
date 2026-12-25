//! The order everything is built in: the adapters' readers, the live state
//! and its history, the stores, the control workers, the process history
//! and the Manager on its own thread.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use dgxtop_collectors::registry::default_collectors;
use dgxtop_core::action::{Actor, acting_uid};
use dgxtop_core::budget::{ByteLedger, MEMORY_LIMIT_MIB, Partition, QueueGate};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::Logger;
use dgxtop_core::quality::Namespace;
use dgxtop_core::sampling::SLOW_INTERVAL_MS;
use dgxtop_core::users::UserNames;
use dgxtop_history::{OverviewHistory, ProcessHistory};
use dgxtop_manager::presentation::HostFacts;
use dgxtop_manager::{Manager, ManagerChannels, ManagerPorts, ManagerSetup, StartSettings};
use dgxtop_runtime::clock::{
    current_euid, host_identity, host_name, kernel_release, pid_namespace_of, sudo_uid,
};
use dgxtop_runtime::logger::FileLogger;
use dgxtop_runtime::readers::Readers;
use dgxtop_runtime::timezone::local_utc_offset_s;
use dgxtop_runtime::users::local_user_names;
use dgxtop_state::LiveState;
use dgxtop_store::lock::InstanceLock;
use dgxtop_store::paths::StatePaths;
use dgxtop_store::settings::SettingsFile;

use super::signals::SignalWatch;
use super::snapshot::SLOW_PERIOD_MS;
use super::stops::Stops;
use super::workers::{Completions, Workers};
use super::{Application, LiveReaders, PrivateRoot, StartError};
use crate::cli::Cli;
use crate::fail_stop::FailStop;
use crate::sources;
use crate::version::BuildInfo;
use crate::worker_queues::{INGRESS_BATCHES, INGRESS_BYTES};

/// What the start hands over to the assembly.
pub(super) struct AssembleInputs<'a> {
    pub(super) cli: &'a Cli,
    pub(super) paths: &'a StatePaths,
    pub(super) settings: StartSettings,
    /// Where changed settings go; `None` in a run that saves none.
    pub(super) settings_file: Option<SettingsFile>,
    pub(super) lock: InstanceLock,
    pub(super) logger: Arc<FileLogger>,
    /// The state root of this run alone (a replay's or a snapshot's).
    pub(super) private_root: PrivateRoot,
}

/// Shared pieces built before the workers.
pub(super) struct Wiring {
    pub(super) clock: Arc<dyn TimeProvider>,
    pub(super) logger: Arc<dyn Logger>,
    pub(super) ledger: ByteLedger,
    pub(super) ingress: QueueGate,
    pub(super) namespace: Namespace,
    pub(super) fail_stop: FailStop,
}

impl Wiring {
    pub(super) fn new(
        clock: Arc<dyn TimeProvider>,
        logger: Arc<dyn Logger>,
        namespace: Namespace,
    ) -> Self {
        let ledger = ByteLedger::for_memory_limit_mib(MEMORY_LIMIT_MIB);
        let ingress = QueueGate::new(
            "ingress",
            INGRESS_BATCHES,
            INGRESS_BYTES,
            ledger.clone(),
            Partition::Ingress,
        );
        Self {
            clock,
            fail_stop: FailStop::new(Arc::clone(&logger)),
            logger,
            ledger,
            ingress,
            namespace,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the composition root: each step builds one part from the ones before it, in order"
    )]
    pub(super) fn assemble(self, inputs: AssembleInputs<'_>) -> Result<Application, StartError> {
        let AssembleInputs {
            cli,
            paths,
            settings,
            settings_file,
            lock,
            logger,
            private_root,
        } = inputs;
        let in_force = settings.in_force();
        let host_id = host_identity(Path::new("/"))?;
        let boot_id = self.clock.boot_id();
        let self_pid = i32::try_from(std::process::id())
            .map_err(|_cause| StartError::failure("pid out of range"))?;
        let pid_namespace = pid_namespace_of(self_pid)?;
        let channels = ManagerChannels::create();
        let inboxes = channels.inboxes();
        let completions = Completions {
            ingestion: inboxes.ingestion.clone(),
            logger: Arc::clone(&self.logger),
        };
        // They start and find their devices while the rest is built.
        let sources = match &cli.replay {
            Some(fixture) => sources::replay(fixture.clone(), &self.clock, &host_id)
                .map(|source| vec![source])
                .map_err(|error| StartError::invalid(format!("replay fixture: {error}")))?,
            None => sources::live(in_force.gpu_enabled, &self.clock, &host_id),
        };
        let adapter_ids = sources.iter().map(|(id, _)| id.clone()).collect();
        let adapters = Readers::start(sources, inboxes.ingestion, &self.clock, &self.logger)?;
        let mut workers = Workers::default();

        let (writer, snapshots) =
            LiveState::new(in_force.interval_ms, self.ledger.clone(), self.namespace).into_parts();
        // The state fills the trends at commit; the Manager only reads them
        // (D-99).
        let trends = Arc::new(writer.trends());
        // Both histories keep themselves on disk, or neither does.
        let disk = in_force.archive_enabled.then_some(paths);
        // Its bars follow the local clock (D-82).
        let overview = OverviewHistory::new(
            Arc::clone(&self.clock),
            local_utc_offset_s(),
            disk.is_some(),
        );
        let state = self.spawn_state(
            writer,
            (snapshots.clone(), overview.clone()),
            completions.clone(),
            &mut workers,
        )?;
        if let Some(paths) = disk {
            self.keep_overview(overview.clone(), paths, &mut workers)?;
        }
        let snapshots = Arc::new(snapshots);
        let collector_registry = default_collectors();
        let collectors =
            Self::spawn_collectors(collector_registry.clone(), completions, &mut workers)?;
        let changed_settings = settings_file
            .map(|file| self.save_settings(file, inboxes.control.clone(), &mut workers))
            .transpose()?;
        let (stops, unsent_signals) = Stops::new(inboxes.control);
        let facts = host_facts(self.namespace);
        let processes =
            ProcessHistory::new(Arc::clone(&self.clock), facts.utc_offset_s, disk.is_some());
        let process_probe = self.spawn_process_probe(processes.clone(), &mut workers)?;
        if let Some(paths) = disk {
            self.keep_processes(processes.clone(), paths, &mut workers)?;
        }

        let setup = ManagerSetup {
            settings,
            slow_interval_ms: if cli.snapshot_json {
                SLOW_PERIOD_MS
            } else {
                SLOW_INTERVAL_MS
            },
            host_id: host_id.clone(),
            boot_id: boot_id.clone(),
            actor: Actor {
                host_id,
                boot_id,
                pid_namespace,
                pid: self_pid,
                uid: acting_uid(current_euid(), sudo_uid()),
                any_user: cli.any_user,
            },
            adapters: adapter_ids,
            facts: facts.clone(),
            namespace: self.namespace,
        };
        let ports = ManagerPorts {
            clock: Arc::clone(&self.clock),
            adapters: Box::new(adapters.clone()),
            collectors: Box::new(collectors),
            collector_registry,
            state: Box::new(state),
            snapshots: snapshots.clone(),
            trends,
            overview: Arc::new(overview),
            settings: changed_settings,
            stops: Box::new(stops),
            process_history: Arc::new(processes),
            process_probe,
            logger: Arc::clone(&self.logger),
            ledger: self.ledger.clone(),
            ingress: self.ingress.clone(),
        };
        let manager = Manager::with_channels(setup, ports, channels)?;
        let session = manager.session();
        let readers = LiveReaders {
            snapshots,
            catalog: manager.catalog_reader(),
            clock: Arc::clone(&self.clock),
            facts,
            namespace: self.namespace,
            interval_ms: in_force.interval_ms,
        };
        let trigger = manager.shutdown_trigger();
        let shutdown = trigger.clone();
        self.fail_stop
            .connect(move |reason| shutdown.trigger(reason));
        let frontend_finished = Arc::new(AtomicBool::new(false));
        SignalWatch {
            trigger: trigger.clone(),
            session: session.clone(),
            frontend_finished: Arc::clone(&frontend_finished),
            logger: Arc::clone(&logger),
        }
        .spawn()?;
        let guard = self.fail_stop.clone();
        let manager_thread = std::thread::Builder::new()
            .name("dgxtop-manager".to_owned())
            .spawn(move || guard.guard("manager", move || manager.run()))?;
        Ok(Application {
            session,
            trigger,
            frontend_finished,
            fail_stop: self.fail_stop,
            manager_thread: Some(manager_thread),
            adapters,
            workers,
            unsent_signals,
            logger,
            readers,
            private_root,
            _lock: lock,
        })
    }
}

fn host_facts(namespace: Namespace) -> HostFacts {
    HostFacts {
        host_name: host_name().unwrap_or_else(|_| "unknown host".to_owned()),
        kernel: kernel_release().ok(),
        cpu_model: None,
        version: BuildInfo::current().version.to_owned(),
        namespace_label: (namespace == Namespace::Replay)
            .then(|| "replay (simulated data)".to_owned()),
        utc_offset_s: local_utc_offset_s(),
        // A replay's owners are simulated: this host's names are not theirs.
        users: if namespace == Namespace::Replay {
            UserNames::default()
        } else {
            local_user_names()
        },
    }
}
