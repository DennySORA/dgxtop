//! A real `Manager` on its own control thread, driven only through its
//! public surface: the `SessionHandle` (commands, results, projections) and
//! the shutdown trigger. Ports default to inert capturing fakes; each
//! scenario swaps in the real workers it exercises.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dgxtop_core::action::Actor;
use dgxtop_core::budget::{ByteLedger, Partition, QueueGate};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::commands::{About, Command, CommandResult, ViewKind};
use dgxtop_core::config::Config;
use dgxtop_core::identity::{BootId, HostId, PidNamespace};
use dgxtop_core::observation::AdapterManifest;
use dgxtop_core::ports::{LoadOrigin, SessionPort};
use dgxtop_core::quality::Namespace;
use dgxtop_core::view::{SessionState, ViewModel};
use dgxtop_manager::presentation::HostFacts;
use dgxtop_manager::{
    Manager, ManagerChannels, ManagerPorts, ManagerSetup, SessionHandle, ShutdownSummary,
    ShutdownTrigger,
};

use super::probes::wait_until;

const PID_NAMESPACE: &str = "pid:[4026531836]";
const POLL_STEP: Duration = Duration::from_millis(5);
/// Bound for one command's result in real time.
pub const RESULT_WAIT: Duration = Duration::from_secs(5);

/// Who this dgxtop instance is.
#[derive(Debug, Clone)]
pub struct Identity {
    pub host_id: HostId,
    pub boot_id: BootId,
    pub pid_namespace: PidNamespace,
}

impl Identity {
    /// Identity on `host_id` in the clock's boot.
    pub fn new(host_id: HostId, clock: &dyn TimeProvider) -> Self {
        Self {
            host_id,
            boot_id: clock.boot_id(),
            pid_namespace: PidNamespace::new(PID_NAMESPACE).expect("pid namespace"),
        }
    }

    pub fn fault_host(clock: &dyn TimeProvider) -> Self {
        Self::new(HostId::new("fault-host").expect("host id"), clock)
    }
}

pub fn manager_setup(
    config: &Config,
    identity: &Identity,
    adapters: Vec<AdapterManifest>,
    namespace: Namespace,
) -> ManagerSetup {
    ManagerSetup {
        saved_config: config.clone(),
        effective_config: config.clone(),
        value_origins: dgxtop::startup::value_origins(config, &LoadOrigin::Defaults, &[]),
        config_file: dgxtop_core::action::PersistenceStatus::healthy(
            dgxtop_core::action::PersistenceKind::Config,
        ),
        host_id: identity.host_id.clone(),
        boot_id: identity.boot_id.clone(),
        actor: Actor {
            host_id: identity.host_id.clone(),
            boot_id: identity.boot_id.clone(),
            pid_namespace: identity.pid_namespace.clone(),
            pid: super::probes::own_pid(),
            uid: None,
            any_user: false,
        },
        adapters,
        facts: HostFacts {
            host_name: identity.host_id.to_string(),
            version: dgxtop_core::VERSION.to_owned(),
            ..HostFacts::default()
        },
        namespace,
    }
}

/// Ingress gate sized like the composition root's.
pub fn ingress_gate(config: &Config, ledger: &ByteLedger) -> QueueGate {
    QueueGate::new(
        "ingress",
        usize::try_from(config.queues.collection_batches).unwrap_or(32),
        u64::from(config.queues.ingress_bytes),
        ledger.clone(),
        Partition::Ingress,
    )
}

/// Ports where nothing happens: no adapters, collectors, state, history,
/// config or stop traffic reaches a real worker.
pub use dgxtop_manager::testing::inert_ports;

/// The Manager running `Manager::run` on its own thread.
pub struct RunningManager {
    pub session: SessionHandle,
    pub trigger: ShutdownTrigger,
    thread: Option<JoinHandle<ShutdownSummary>>,
}

impl RunningManager {
    pub fn start(setup: ManagerSetup, ports: ManagerPorts, channels: ManagerChannels) -> Self {
        let manager = Manager::with_channels(setup, ports, channels).expect("valid manager setup");
        let session = manager.session();
        let trigger = manager.shutdown_trigger();
        let thread = std::thread::Builder::new()
            .name("fault-manager".to_owned())
            .spawn(move || manager.run())
            .expect("spawn the manager thread");
        Self {
            session,
            trigger,
            thread: Some(thread),
        }
    }

    pub fn submit(&self, command: Command) {
        self.session.submit(command).expect("a queued command");
    }

    /// Submits `command` and waits for what is said about it.
    pub fn execute(&self, command: Command, about: &About) -> CommandResult {
        self.submit(command);
        let deadline = Instant::now() + RESULT_WAIT;
        loop {
            let results = self.session.drain_results(usize::MAX);
            if let Some(result) = results.into_iter().find(|result| result.about == *about) {
                return result;
            }
            assert!(Instant::now() < deadline, "no result about {about:?}");
            std::thread::sleep(POLL_STEP);
        }
    }

    /// Switches the view (decides which module views are filled).
    pub fn show(&self, view: ViewKind) {
        self.submit(Command::Show(SessionState {
            view,
            ..SessionState::default()
        }));
    }

    /// Newest projection accepted by `accept`, waiting for fresh frames.
    pub fn projection_where(
        &self,
        what: &str,
        timeout: Duration,
        mut accept: impl FnMut(&ViewModel) -> bool,
    ) -> Arc<ViewModel> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(projection) = self.session.take_projection()
                && accept(&projection)
            {
                return projection;
            }
            assert!(
                Instant::now() < deadline,
                "no projection with {what} within {timeout:?}"
            );
            std::thread::sleep(POLL_STEP);
        }
    }

    /// Waits (bounded) for the control thread and returns its outcome
    /// (`Err` when it panicked).
    pub fn join_within(&mut self, bound: Duration) -> std::thread::Result<ShutdownSummary> {
        let thread = self
            .thread
            .take()
            .expect("the manager thread is joined once");
        wait_until("the manager thread to end", bound, || thread.is_finished());
        thread.join()
    }

    /// Requests shutdown out of band and returns the summary plus how long
    /// the bounded shutdown took.
    pub fn shut_down(&mut self, reason: &str, bound: Duration) -> (ShutdownSummary, Duration) {
        let started = Instant::now();
        self.trigger.trigger(reason);
        let summary = self
            .join_within(bound)
            .unwrap_or_else(|_| panic!("the manager thread panicked during shutdown"));
        (summary, started.elapsed())
    }
}

impl Drop for RunningManager {
    fn drop(&mut self) {
        // Never leave a control thread behind a failed assertion.
        if let Some(thread) = self.thread.take() {
            self.trigger.trigger("test teardown");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(POLL_STEP);
            }
            if thread.is_finished() {
                drop(thread.join());
            }
        }
    }
}
