//! The way of a reading through the program: readers, the Manager with its
//! scheduler and ingestion, the real collectors and the live state. The
//! sources are replay adapters over parts of the shipped demo.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dgxtop::sources;
use dgxtop_adapters::replay::{FaultKind, FixtureFault, ReplayAdapter, ReplayFixture};
use dgxtop_collectors::registry::default_collectors;
use dgxtop_core::budget::ByteLedger;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::config::Config;
use dgxtop_core::identity::{AdapterId, CollectorId};
use dgxtop_core::ports::{Logger, SnapshotReader, TelemetryPort};
use dgxtop_core::quality::Namespace;
use dgxtop_core::testing::MemoryLogger;
use dgxtop_core::view::HostStatus;
use dgxtop_manager::{ManagerChannels, ManagerPorts};
use dgxtop_runtime::clock::{BootClock, host_identity};
use dgxtop_runtime::readers::{Readers, Source};
use dgxtop_state::{LiveState, SharedSnapshot};

use super::manager_rig::{Identity, RunningManager, inert_ports, ingress_gate, manager_setup};
use super::workers::{Completions, WorkerSet, spawn_collector_pool, spawn_state_worker};

/// Short, so that a fault shows within a few seconds.
pub const SAMPLING_MS: u32 = 200;
pub const READ_DEADLINE_MS: u32 = 300;

/// The sources of the demo whose read groups start with `prefix`, or all
/// but the GPUs' for an empty one. From the read cycle `hang.0` on, every
/// read hangs for `hang.1`.
pub fn demo_of(prefix: &str, hang: Option<(u32, Duration)>) -> ReplayFixture {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../adapters/fixtures/replay/demo.json");
    let mut demo = ReplayFixture::load(&path).expect("the shipped demo is valid");
    let gpus = !prefix.is_empty();
    demo.sources
        .retain(|source| source.read_group.starts_with("nvml.") == gpus);
    demo.entities
        .retain(|entity| entity.entity_id.as_str().starts_with("gpu:") == gpus);
    for cycle in &mut demo.cycles {
        cycle.retain(|sample| {
            let mut sources = demo.sources.iter();
            sources.any(|source| source.source_id == sample.source_id)
        });
    }
    demo.faults.clear();
    if let Some((first, length)) = hang {
        let ms = u32::try_from(length.as_millis()).expect("a hang in u32 ms");
        let cycles = u32::try_from(demo.cycles.len()).expect("a cycle count in u32");
        demo.faults = (first..cycles)
            .map(|cycle| FixtureFault {
                cycle,
                read_group: None,
                kind: FaultKind::Hang { ms },
            })
            .collect();
    }
    demo
}

pub struct TelemetryRig {
    // Field order is drop order: the control thread, then the workers.
    pub manager: RunningManager,
    workers: WorkerSet,
    readers: Readers,
    snapshots: SharedSnapshot,
}

impl TelemetryRig {
    pub fn start(fixtures: Vec<(&str, ReplayFixture)>) -> Self {
        let mut config = Config::defaults().expect("embedded defaults");
        config.sampling.interval_ms = SAMPLING_MS;
        config.sampling.read_deadline_ms = READ_DEADLINE_MS;
        let clock: Arc<dyn TimeProvider> = Arc::new(BootClock::new().expect("boot clock"));
        let host_id = host_identity(Path::new("/")).expect("host identity");
        let ledger = ByteLedger::for_memory_limit_mib(u64::from(config.store.memory_limit_mib));
        let logger: Arc<dyn Logger> = Arc::new(MemoryLogger::default());
        let channels = ManagerChannels::create();
        let inboxes = channels.inboxes();
        let completions = Completions::from_inboxes(&inboxes);

        let sources: Vec<(AdapterId, Source)> = fixtures
            .into_iter()
            .map(|(name, fixture)| {
                let id = AdapterId::new(name).expect("adapter id");
                let (adapter_id, clock, host_id) =
                    (id.clone(), Arc::clone(&clock), host_id.clone());
                let build = move || {
                    let (id, clock) = (adapter_id.clone(), Arc::clone(&clock));
                    ReplayAdapter::from_fixture(&fixture, id, clock, &host_id)
                        .map(|adapter| Box::new(adapter) as Box<dyn TelemetryPort>)
                        .map_err(|error| error.to_string())
                };
                (id, Source::Thread(Box::new(build)))
            })
            .collect();
        let manifests = sources
            .iter()
            .map(|(id, _)| sources::manifest(id))
            .collect();
        let readers =
            Readers::start(sources, inboxes.ingestion, &clock, &logger).expect("start the readers");

        let (writer, snapshots) = LiveState::new(
            &config.store,
            &config.sampling,
            ledger.clone(),
            Namespace::Replay,
        )
        .into_parts();
        let trends = Arc::new(writer.trends());
        let mut workers = WorkerSet::default();
        let state = spawn_state_worker(writer, Arc::clone(&clock), completions.clone());
        workers.track(&state);
        let registry = default_collectors();
        let collectors = spawn_collector_pool(&config, registry.clone(), completions);
        workers.track(&collectors);

        let identity = Identity::new(host_id, clock.as_ref());
        let setup = manager_setup(&config, &identity, manifests, Namespace::Replay);
        let ports = ManagerPorts {
            adapters: Box::new(readers.clone()),
            collectors: Box::new(collectors),
            collector_registry: registry,
            state: Box::new(state),
            logger,
            trends,
            ..inert_ports(
                Arc::clone(&clock),
                Arc::new(snapshots.clone()),
                &ledger,
                ingress_gate(&config, &ledger),
            )
        };
        Self {
            manager: RunningManager::start(setup, ports, channels),
            workers,
            readers,
            snapshots,
        }
    }

    pub fn status(&self, adapter: &str) -> HostStatus {
        self.readers
            .statuses()
            .into_iter()
            .find(|status| status.adapter_id == adapter)
            .unwrap_or_else(|| panic!("no reader of {adapter}"))
    }

    /// When the values of a collector were last committed.
    pub fn committed_ns(&self, collector: &str) -> Option<u64> {
        let collector = CollectorId::new(collector).expect("collector id");
        self.snapshots
            .latest()
            .domains
            .get(&collector)
            .map(|domain| domain.committed_boot_ns)
    }

    /// Ends everything in the order of the program; the workers that did
    /// not end in time.
    pub fn tear_down(&mut self) -> Vec<String> {
        let bound = Duration::from_millis(3_500);
        let _ = self.manager.shut_down("fault test teardown", bound);
        self.readers.stop();
        self.workers.stop_all(Duration::from_millis(500))
    }
}
