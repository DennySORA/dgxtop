//! The order everything is built in: the adapters' readers, the live state
//! and its history, the stores, the control workers, the process history
//! and the Manager on its own thread.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use dgxtop_collectors::registry::default_collectors;
use dgxtop_core::action::{Actor, acting_uid};
use dgxtop_core::budget::{ByteLedger, Partition, QueueGate};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::{ConfigRepository, Logger};
use dgxtop_core::quality::Namespace;
use dgxtop_core::users::UserNames;
use dgxtop_history::OverviewHistory;
use dgxtop_manager::presentation::HostFacts;
use dgxtop_manager::{Manager, ManagerChannels, ManagerPorts, ManagerSetup};
use dgxtop_runtime::clock::{
    current_euid, host_identity, host_name, kernel_release, pid_namespace_of, sudo_uid,
};
use dgxtop_runtime::logger::FileLogger;
use dgxtop_runtime::readers::Readers;
use dgxtop_runtime::timezone::local_utc_offset_s;
use dgxtop_runtime::users::local_user_names;
use dgxtop_state::LiveState;
use dgxtop_store::config::FileConfigRepository;
use dgxtop_store::lock::InstanceLock;
use dgxtop_store::paths::StatePaths;

use super::signals::SignalWatch;
use super::stops::Stops;
use super::workers::{Completions, Workers};
use super::{Application, LiveReaders, PrivateRoot, StartError};
use crate::cli::Cli;
use crate::fail_stop::FailStop;
use crate::sources;
use crate::startup::LoadedConfiguration;
use crate::version::BuildInfo;

/// What the start hands over to the assembly.
pub(super) struct AssembleInputs<'a> {
    pub(super) cli: &'a Cli,
    pub(super) paths: &'a StatePaths,
    pub(super) loaded: &'a LoadedConfiguration,
    pub(super) config_repository: FileConfigRepository,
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
        loaded: &LoadedConfiguration,
        (clock, logger): (Arc<dyn TimeProvider>, Arc<dyn Logger>),
        namespace: Namespace,
    ) -> Self {
        let effective = &loaded.effective;
        let ledger = ByteLedger::new(effective.partition_limits());
        let ingress = QueueGate::new(
            "ingress",
            usize::try_from(effective.queues.collection_batches).unwrap_or(32),
            u64::from(effective.queues.ingress_bytes),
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
            loaded,
            config_repository,
            lock,
            logger,
            private_root,
        } = inputs;
        let effective = &loaded.effective;
        let host_id = host_identity(Path::new("/"))?;
        let boot_id = self.clock.boot_id();
        let self_pid = i32::try_from(std::process::id())
            .map_err(|_cause| StartError::failure("pid out of range"))?;
        let pid_namespace = pid_namespace_of(self_pid)?;
        let channels = ManagerChannels::create();
        let inboxes = channels.inboxes();
        let completions = Completions {
            ingestion: inboxes.ingestion.clone(),
            control: inboxes.control.clone(),
            logger: Arc::clone(&self.logger),
        };
        // They start and find their devices while the rest is built.
        let sources = match &cli.replay {
            Some(fixture) => sources::replay(fixture.clone(), &self.clock, &host_id)
                .map(|source| vec![source])
                .map_err(|error| StartError::invalid(format!("replay fixture: {error}")))?,
            None => sources::live(effective.sampling.gpu_enabled, &self.clock, &host_id),
        };
        let manifests = sources
            .iter()
            .map(|(adapter_id, _)| sources::manifest(adapter_id))
            .collect();
        let adapters = Readers::start(sources, inboxes.ingestion, &self.clock, &self.logger)?;
        let mut workers = Workers::default();

        let (writer, snapshots) = LiveState::new(
            &effective.store,
            &effective.sampling,
            self.ledger.clone(),
            self.namespace,
        )
        .into_parts();
        // The state fills the trends at commit; the Manager only reads them
        // (D-99).
        let trends = Arc::new(writer.trends());
        let kept_on_disk = effective.store.archive_enabled;
        // Its bars follow the local clock (D-82).
        let overview =
            OverviewHistory::new(Arc::clone(&self.clock), local_utc_offset_s(), kept_on_disk);
        let state = self.spawn_state(
            writer,
            (snapshots.clone(), overview.clone()),
            completions.clone(),
            &mut workers,
        )?;
        if kept_on_disk {
            self.keep_overview(overview.clone(), paths, &mut workers)?;
        }
        let snapshots = Arc::new(snapshots);
        let collector_registry = default_collectors();
        let collectors = Self::spawn_collectors(
            effective,
            collector_registry.clone(),
            completions.clone(),
            &mut workers,
        )?;
        let config_file = config_repository.status();
        let config = Self::spawn_config(config_repository, completions.clone(), &mut workers)?;
        let (stops, unsent_signals) = Stops::new(completions.control);
        let facts = host_facts(self.namespace, cli.any_user);
        let process_history = self.spawn_process_history_parts(
            effective,
            paths,
            (boot_id.clone(), facts.utc_offset_s),
            &mut workers,
        )?;

        let setup = ManagerSetup {
            saved_config: loaded.saved.clone(),
            effective_config: effective.clone(),
            value_origins: loaded.origins.clone(),
            config_file,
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
            adapters: manifests,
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
            config: Box::new(config),
            stops: Box::new(stops),
            process_history: Some(process_history),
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
            interval_ms: effective.sampling.interval_ms,
            slow_period_ms: effective
                .sampling
                .capacity_interval_ms
                .max(effective.sampling.slow_health_interval_ms),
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

fn host_facts(namespace: Namespace, any_user: bool) -> HostFacts {
    HostFacts {
        host_name: host_name().unwrap_or_else(|_| "unknown host".to_owned()),
        kernel: kernel_release().ok(),
        cpu_model: None,
        version: BuildInfo::current().version.to_owned(),
        namespace_label: (namespace == Namespace::Replay)
            .then(|| "replay (simulated data)".to_owned()),
        utc_offset_s: local_utc_offset_s(),
        any_user,
        // A replay's owners are simulated: this host's names are not theirs.
        users: if namespace == Namespace::Replay {
            UserNames::default()
        } else {
            local_user_names()
        },
    }
}
