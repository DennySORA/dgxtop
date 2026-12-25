//! Real worker wiring for the scenarios, mirroring the private assembly in
//! `crates/dgxtop/src/monitor/`: the collector and state workers on the
//! runtime's fixed pools and actors. Every worker runs the production job
//! functions (`dgxtop::collection_ops`, `dgxtop::state_actor`) on the
//! program's queue sizes (`dgxtop::worker_queues`).

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Sender;
use dgxtop::collection_ops::run_collection;
use dgxtop::state_actor::run_state_job;
use dgxtop::worker_queues::{COLLECTOR_QUEUE, COLLECTOR_THREADS, STATE_QUEUE};
use dgxtop_core::canonical::CollectionPlan;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::{Collector, IngestionCompletion, StateJob};
use dgxtop_runtime::queues::{PoolHandle, spawn_actor, spawn_pool};
use dgxtop_state::StateWriter;

/// Bounded wait for a worker to hand a completion over (as in the monitor).
const COMPLETION_SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// Where the workers tell the Manager what they did; a send is bounded in
/// time.
#[derive(Clone)]
pub struct Completions(pub Sender<IngestionCompletion>);

impl Completions {
    fn send(&self, completion: IngestionCompletion) {
        self.0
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

pub fn spawn_collector_pool(
    registry: Vec<Arc<dyn Collector>>,
    completions: Completions,
) -> PoolHandle<CollectionPlan> {
    spawn_pool(
        "collector",
        COLLECTOR_THREADS,
        COLLECTOR_QUEUE,
        move |plan: CollectionPlan| {
            completions.send(run_collection(&registry, &plan));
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
                completions.send(IngestionCompletion::Committed(ack));
            }
        },
    )
    .expect("spawn the state worker")
}
