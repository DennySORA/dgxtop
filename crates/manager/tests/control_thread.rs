//! Public-API tests with a real control thread (`Manager::run`): what was
//! asked right before the quit, and a control thread that panics (AT39).
//! Every port is a fake from `dgxtop_core::testing`; no real I/O happens.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use crossbeam_channel::{Receiver, unbounded};
use dgxtop_core::action::{Actor, Signal, StopRequest};
use dgxtop_core::budget::{ByteLedger, Partition, QueueGate};
use dgxtop_core::canonical::{CollectionBatch, CollectionPlan, ImmutableSnapshot};
use dgxtop_core::commands::{Command, Setting};
use dgxtop_core::config::Settings;
use dgxtop_core::identity::{AdapterId, CollectorId, PidNamespace};
use dgxtop_core::ports::{Collector, Dispatch, DispatchError, SessionPort, SnapshotReader};
use dgxtop_core::quality::Namespace;
use dgxtop_core::sampling::SLOW_INTERVAL_MS;
use dgxtop_core::testing::{
    CapturingDispatch, FakeClock, adapter_id, boot_id, host_id, test_process_key,
};
use dgxtop_manager::presentation::HostFacts;
use dgxtop_manager::testing::inert_ports;
use dgxtop_manager::{Manager, ManagerPorts, ManagerSetup, StartSettings};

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
            catalog_revision: plan.catalog.revision,
            policy_revision: plan.policy.revision,
            state_base_revision: plan.state_revision,
            canonical: Vec::new(),
            explanations: Vec::new(),
            inputs: plan.inputs.clone(),
            process_table: None,
            next_state: (*plan.state).clone(),
            failures: Vec::new(),
        }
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

/// A Manager, and what it gives out to be saved.
fn manager(stops: Box<dyn Dispatch<StopRequest>>) -> (Manager, Receiver<Settings>) {
    let ledger = ByteLedger::for_memory_limit_mib(256);
    let (settings, saved) = unbounded();
    let ports = ManagerPorts {
        collector_registry: vec![Arc::new(NoopCollector(CollectorId::new("cpu").unwrap()))],
        settings: Some(settings),
        stops,
        ..inert_ports(
            FakeClock::new(1_000_000_000_000),
            Arc::new(Snapshots::default()),
            &ledger,
            QueueGate::new("ingress", 32, 8 << 20, ledger.clone(), Partition::Ingress),
        )
    };
    let setup = ManagerSetup {
        settings: StartSettings::default(),
        slow_interval_ms: SLOW_INTERVAL_MS,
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
        adapters: vec![adapter_id("procfs")],
        facts: HostFacts::default(),
        namespace: Namespace::Live,
    };
    let (manager, _inboxes) = Manager::new(setup, ports).unwrap();
    (manager, saved)
}

#[test]
fn at39_a_control_thread_that_panics_still_tells_the_screen_to_stop() {
    let (manager, _saved) = manager(Box::new(PanickingStops));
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

/// What the user changed right before they quit is given out to be saved,
/// and then the writer hears that nothing follows.
#[test]
fn at39_a_change_right_before_the_quit_is_still_saved() {
    let (manager, saved) = manager(Box::new(CapturingDispatch::<StopRequest>::new()));
    let session = manager.session();
    session
        .submit(Command::Set(Setting::Interval(2000)))
        .unwrap();
    session.request_shutdown("integration test");
    let summary = thread::spawn(move || manager.run()).join().unwrap();
    assert!(!summary.timed_out);
    let intervals: Vec<u32> = saved.iter().map(|settings| settings.interval_ms).collect();
    assert_eq!(intervals, [2000]);
    assert!(session.shutdown_requested());
    // After run() returned, a command fails at once instead of waiting.
    assert_eq!(
        session.submit(Command::Set(Setting::Interval(1000))),
        Err(DispatchError::Closed)
    );
}
