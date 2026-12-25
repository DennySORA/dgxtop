//! Real worker wiring for the scenarios, mirroring the private assembly in
//! `crates/dgxtop/src/monitor/`: the config, collector and state workers on
//! the runtime's fixed pools and actors. Every worker runs the production
//! job functions (`dgxtop::control_ops`, `dgxtop::collection_ops`,
//! `dgxtop::state_actor`) on the program's queue sizes
//! (`dgxtop::worker_queues`).

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Sender;
use dgxtop::collection_ops::run_collection;
use dgxtop::control_ops::run_config_job;
use dgxtop::state_actor::run_state_job;
use dgxtop::worker_queues::{CONFIG_QUEUE, STATE_QUEUE};
use dgxtop_core::canonical::CollectionPlan;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::config::Config;
use dgxtop_core::ports::{Collector, ConfigJob, ControlCompletion, IngestionCompletion, StateJob};
use dgxtop_manager::ManagerInboxes;
use dgxtop_runtime::queues::{PoolHandle, spawn_actor, spawn_pool};
use dgxtop_state::StateWriter;
use dgxtop_store::config::FileConfigRepository;

/// Bounded wait for a worker to hand a completion over (as in the monitor).
const COMPLETION_SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// Completion senders shared by every worker; sends are bounded in time.
#[derive(Clone)]
pub struct Completions {
    ingestion: Sender<IngestionCompletion>,
    control: Sender<ControlCompletion>,
}

impl Completions {
    pub fn from_inboxes(inboxes: &ManagerInboxes) -> Self {
        Self {
            ingestion: inboxes.ingestion.clone(),
            control: inboxes.control.clone(),
        }
    }

    fn ingestion(&self, completion: IngestionCompletion) {
        self.ingestion
            .send_timeout(completion, COMPLETION_SEND_TIMEOUT)
            .unwrap_or_default();
    }

    fn control(&self, completion: ControlCompletion) {
        self.control
            .send_timeout(completion, COMPLETION_SEND_TIMEOUT)
            .unwrap_or_default();
    }
}

/// Bounded stop of one worker (its `PoolHandle::stop`): whether it ended.
type Stopper = Box<dyn Fn(Duration) -> bool + Send>;

/// Every worker of one rig, stopped (bounded) together.
#[derive(Default)]
pub struct WorkerSet {
    workers: Vec<(String, Stopper)>,
}

impl WorkerSet {
    pub fn track<J: Send + 'static>(&mut self, handle: &PoolHandle<J>) {
        let handle = handle.clone();
        let name = handle.name().to_owned();
        self.workers
            .push((name, Box::new(move |timeout| handle.stop(timeout))));
    }

    /// Stops every worker, each within `timeout`; the ones that are busy
    /// for longer.
    pub fn stop_all(&mut self, timeout: Duration) -> Vec<String> {
        self.workers
            .drain(..)
            .filter_map(|(name, stop)| (!stop(timeout)).then_some(name))
            .collect()
    }
}

impl Drop for WorkerSet {
    fn drop(&mut self) {
        self.stop_all(Duration::from_millis(500));
    }
}

pub fn spawn_config_worker(
    repository: FileConfigRepository,
    completions: Completions,
) -> PoolHandle<ConfigJob> {
    spawn_actor(
        "config",
        CONFIG_QUEUE,
        repository,
        move |repository: &mut FileConfigRepository, job: ConfigJob| {
            completions.control(run_config_job(repository, job));
        },
    )
    .expect("spawn config worker")
}

pub fn spawn_collector_pool(
    config: &Config,
    registry: Vec<Arc<dyn Collector>>,
    completions: Completions,
) -> PoolHandle<CollectionPlan> {
    spawn_pool(
        "collector",
        usize::try_from(config.runtime.compute_workers).unwrap_or(2),
        usize::try_from(config.queues.collector_jobs).unwrap_or(8),
        move |plan: CollectionPlan| {
            completions.ingestion(run_collection(&registry, &plan));
        },
    )
    .expect("spawn collector pool")
}

pub fn spawn_state_worker(
    writer: StateWriter,
    clock: Arc<dyn TimeProvider>,
    completions: Completions,
) -> PoolHandle<StateJob> {
    spawn_actor(
        "state",
        STATE_QUEUE,
        writer,
        move |writer: &mut StateWriter, job: StateJob| {
            if let Some(ack) = run_state_job(writer, job, clock.as_ref()) {
                completions.ingestion(IngestionCompletion::Committed(ack));
            }
        },
    )
    .expect("spawn the state worker")
}
