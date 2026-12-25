//! Public-API tests with a real control thread (`Manager::run`): bounded
//! shutdown in real time and a control thread that panics (AT39).
//! Every port is a fake from `dgxtop_core::testing`; no real I/O happens.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dgxtop_core::action::{Actor, PersistenceKind, PersistenceStatus, Signal, StopRequest};
use dgxtop_core::budget::{ByteLedger, Partition, QueueGate};
use dgxtop_core::canonical::{CollectionBatch, CollectionPlan, ImmutableSnapshot};
use dgxtop_core::commands::{Command, Setting};
use dgxtop_core::config::Config;
use dgxtop_core::identity::{AdapterId, CollectorId, PidNamespace};
use dgxtop_core::observation::{AdapterManifest, AdapterOperation, Isolation};
use dgxtop_core::ports::{
    Collector, ConfigJob, Dispatch, DispatchError, SessionPort, SnapshotReader,
};
use dgxtop_core::quality::Namespace;
use dgxtop_core::testing::{
    CapturingDispatch, FakeClock, adapter_id, boot_id, host_id, test_process_key,
};
use dgxtop_manager::presentation::HostFacts;
use dgxtop_manager::testing::inert_ports;
use dgxtop_manager::{Manager, ManagerPorts, ManagerSetup};

#[derive(Default)]
struct Snapshots(Mutex<Arc<ImmutableSnapshot>>);

impl SnapshotReader for Snapshots {
    fn latest(&self) -> Arc<ImmutableSnapshot> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct NoopCollector(CollectorId);

impl Collector for NoopCollector {
    fn id(&self) -> &CollectorId {
        &self.0
    }

    fn consumes(&self, adapter_id: &AdapterId, read_group: &str) -> bool {
        adapter_id.as_str() == "procfs" && read_group == "cpu"
    }

    fn collect(&self, plan: &CollectionPlan) -> CollectionBatch {
        CollectionBatch {
            batch_id: plan.batch_id,
            collector_id: plan.collector_id.clone(),
            cycle_id: plan.cycle_id,
            epoch: plan.epoch,
            config_revision: plan.config_revision,
            catalog_revision: plan.catalog.revision,
            policy_revision: plan.policy.revision,
            state_base_revision: plan.state_revision,
            canonical: Vec::new(),
            explanations: Vec::new(),
            counter_intervals: Vec::new(),
            inputs: plan.inputs.clone(),
            process_table: None,
            next_state: (*plan.state).clone(),
            failures: Vec::new(),
        }
    }
}

struct Fixture {
    manager: Manager,
    config_jobs: CapturingDispatch<ConfigJob>,
}

fn manifest() -> AdapterManifest {
    AdapterManifest {
        api_version: 1,
        adapter_id: adapter_id("procfs"),
        implementation: "procfs-fake".into(),
        isolation: Isolation::PersistentProcess,
        operations: vec![AdapterOperation::Discover, AdapterOperation::Read],
        max_inflight: 1,
        runtime_library: None,
        minimum_sample_ms: 100,
        source_limit: 2048,
        sample_namespace: Namespace::Live,
    }
}

/// A port whose first use panics: an invariant failure injected into the
/// control thread.
struct PanickingStops;

impl Dispatch<StopRequest> for PanickingStops {
    fn try_dispatch(&self, _job: StopRequest) -> Result<(), DispatchError> {
        panic!("injected invariant failure in the control thread");
    }
}

fn fixture() -> Fixture {
    fixture_with_stops(Box::new(CapturingDispatch::<StopRequest>::new()))
}

fn fixture_with_stops(stops: Box<dyn Dispatch<StopRequest>>) -> Fixture {
    let config = Config::defaults().unwrap();
    let ledger = ByteLedger::for_memory_limit_mib(256);
    let config_jobs = CapturingDispatch::new();
    let ports = ManagerPorts {
        collector_registry: vec![Arc::new(NoopCollector(CollectorId::new("cpu").unwrap()))],
        config: Box::new(config_jobs.clone()),
        stops,
        ..inert_ports(
            FakeClock::new(1_000_000_000_000),
            Arc::new(Snapshots::default()),
            &ledger,
            QueueGate::new("ingress", 32, 8 << 20, ledger.clone(), Partition::Ingress),
        )
    };
    let setup = ManagerSetup {
        saved_config: config.clone(),
        effective_config: config,
        value_origins: BTreeMap::new(),
        config_file: PersistenceStatus::healthy(PersistenceKind::Config),
        host_id: host_id("test-host"),
        boot_id: boot_id("fake-boot"),
        actor: Actor {
            host_id: host_id("test-host"),
            boot_id: boot_id("fake-boot"),
            pid_namespace: PidNamespace::new("pid:[1]").unwrap(),
            pid: 4000,
            uid: Some(1000),
            any_user: false,
        },
        adapters: vec![manifest()],
        facts: HostFacts::default(),
        namespace: Namespace::Live,
    };
    let (manager, _inboxes) = Manager::new(setup, ports).unwrap();
    Fixture {
        manager,
        config_jobs,
    }
}

#[test]
fn at39_a_control_thread_that_panics_still_tells_the_screen_to_stop() {
    let manager = fixture_with_stops(Box::new(PanickingStops)).manager;
    let session = manager.session();
    assert!(!session.shutdown_requested());
    session
        .submit(Command::StopProcess {
            target: test_process_key(4242),
            signal: Signal::Sigkill,
        })
        .unwrap();
    let outcome = thread::spawn(move || manager.run()).join();
    assert!(
        outcome.is_err(),
        "the injected failure panics the control thread"
    );
    // The frontend must stop (and restore the terminal) instead of showing
    // a frozen view of a dead Manager.
    assert!(session.shutdown_requested());
}

#[test]
fn at39_run_shuts_down_within_three_seconds_despite_a_hung_config_worker() {
    let Fixture {
        manager,
        config_jobs,
    } = fixture();
    let session = manager.session();
    let trigger = manager.shutdown_trigger();
    let runner = thread::spawn(move || manager.run());
    // A configuration change whose persist receipt never arrives.
    session
        .submit(Command::Set(Setting::Interval(2000)))
        .unwrap();
    let waited = Instant::now();
    while config_jobs.is_empty() {
        assert!(
            waited.elapsed() < Duration::from_secs(5),
            "persist dispatched"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    trigger.trigger("integration test");
    let summary = runner.join().unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(3_800),
        "bounded: {elapsed:?}"
    );
    assert!(summary.timed_out);
    assert_eq!(summary.unfinished.len(), 1);
    assert!(session.shutdown_requested());
    // After run() returned, a command fails at once instead of waiting.
    assert_eq!(
        session.submit(Command::Set(Setting::Interval(1000))),
        Err(DispatchError::Closed)
    );
}
