//! The workers beside the Manager: the live state's actor, which records
//! the Overview History too, the thread that keeps that history in its
//! file, the collector pool and the configuration actor. Each is spawned
//! through [`Workers`], which keeps it for the bounded stop at shutdown.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use crossbeam_channel::Sender;
use dgxtop_core::canonical::CollectionPlan;
use dgxtop_core::config::Config;
use dgxtop_core::ports::{
    Collector, ConfigJob, ControlCompletion, IngestionCompletion, LogLevel, Logger, SnapshotReader,
    StateJob,
};
use dgxtop_history::{OverviewHistory, OverviewKeeper};
use dgxtop_runtime::queues::{PoolHandle, spawn_actor, spawn_pool};
use dgxtop_state::{SharedSnapshot, StateWriter};
use dgxtop_store::config::FileConfigRepository;
use dgxtop_store::overview_history::OverviewDatabase;
use dgxtop_store::paths::StatePaths;

use super::StartError;
use super::assemble::Wiring;
use crate::collection_ops::run_collection;
use crate::control_ops::run_config_job;
use crate::state_actor::run_state_job;
use crate::worker_queues::{CONFIG_QUEUE, STATE_QUEUE};

/// Bounded wait for a worker to hand a completion to the Manager.
pub(super) const COMPLETION_SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// A worker whose bounded stop is part of shutdown.
trait StopOnShutdown {
    /// Takes no further work; what is queued is still done.
    fn close(&self) {}

    fn stop_within(&self, timeout: Duration) -> Option<String>;
}

impl<J: Send + 'static> StopOnShutdown for PoolHandle<J> {
    fn close(&self) {
        self.close();
    }

    fn stop_within(&self, timeout: Duration) -> Option<String> {
        (!self.stop(timeout)).then(|| still_busy(self.name()))
    }
}

/// A thread with its own loop, told to stop and waited for.
struct LoopThread {
    name: &'static str,
    stop: mpsc::Sender<()>,
    /// Closed when the thread has ended.
    ended: mpsc::Receiver<()>,
}

impl StopOnShutdown for LoopThread {
    /// Told now and not in `close`: what it writes last has to hold what
    /// the workers before it recorded.
    fn stop_within(&self, timeout: Duration) -> Option<String> {
        self.stop.send(()).unwrap_or_default();
        let waited = self.ended.recv_timeout(timeout);
        (waited == Err(mpsc::RecvTimeoutError::Timeout)).then(|| still_busy(self.name))
    }
}

fn still_busy(name: &str) -> String {
    format!("worker {name} still busy at shutdown")
}

/// Every worker spawned for this run, in spawn order: each one spawned
/// here is stopped (bounded) at shutdown, so none can be forgotten.
#[derive(Default)]
pub(super) struct Workers {
    spawned: Vec<Box<dyn StopOnShutdown>>,
}

impl Workers {
    /// Spawns a single-threaded actor owning `state` and tracks it.
    pub(super) fn actor<S, J, H>(
        &mut self,
        name: &str,
        capacity: usize,
        state: S,
        handler: H,
    ) -> Result<PoolHandle<J>, StartError>
    where
        S: Send + 'static,
        J: Send + 'static,
        H: FnMut(&mut S, J) + Send + 'static,
    {
        let handle = spawn_actor(name, capacity, state, handler)?;
        self.spawned.push(Box::new(handle.clone()));
        Ok(handle)
    }

    /// Spawns a pool of `threads` sharing `handler` and tracks it.
    pub(super) fn pool<J: Send + 'static>(
        &mut self,
        name: &str,
        (threads, capacity): (u32, u32),
        handler: impl Fn(J) + Send + Sync + 'static,
    ) -> Result<PoolHandle<J>, StartError> {
        let handle = spawn_pool(
            name,
            usize::try_from(threads).unwrap_or(1),
            usize::try_from(capacity).unwrap_or(1),
            handler,
        )?;
        self.spawned.push(Box::new(handle.clone()));
        Ok(handle)
    }

    /// Spawns a thread that runs `work` until the receiver it gets says
    /// stop, and tracks it.
    fn looping(
        &mut self,
        name: &'static str,
        work: impl FnOnce(&mpsc::Receiver<()>) + Send + 'static,
    ) -> Result<(), StartError> {
        let (stop, told) = mpsc::channel();
        let (running, ended) = mpsc::channel();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _running: mpsc::Sender<()> = running;
                work(&told);
            })?;
        self.spawned
            .push(Box::new(LoopThread { name, stop, ended }));
        Ok(())
    }

    /// Stops every worker in spawn order, each within the time `timeout`
    /// leaves it; returns a warning per worker still busy.
    pub(super) fn stop_each(&self, timeout: impl Fn() -> Duration) -> Vec<String> {
        // First of all, so that they end beside each other.
        for worker in &self.spawned {
            worker.close();
        }
        self.spawned
            .iter()
            .filter_map(|worker| worker.stop_within(timeout()))
            .collect()
    }
}

/// Completion senders shared by every worker; sends are bounded in time.
#[derive(Clone)]
pub(super) struct Completions {
    pub(super) ingestion: Sender<IngestionCompletion>,
    pub(super) control: Sender<ControlCompletion>,
    pub(super) logger: Arc<dyn Logger>,
}

impl Completions {
    fn ingestion(&self, completion: IngestionCompletion) {
        if self
            .ingestion
            .send_timeout(completion, COMPLETION_SEND_TIMEOUT)
            .is_err()
        {
            self.logger.log(
                LogLevel::Warn,
                "composition",
                "manager ingestion inbox full or closed; completion dropped",
            );
        }
    }

    fn control(&self, completion: ControlCompletion) {
        if self
            .control
            .send_timeout(completion, COMPLETION_SEND_TIMEOUT)
            .is_err()
        {
            self.logger.log(
                LogLevel::Error,
                "composition",
                "manager control inbox full or closed; completion dropped",
            );
        }
    }
}

impl Wiring {
    /// The state's actor: each commit is recorded in the Overview History
    /// before the Manager hears of it.
    pub(super) fn spawn_state(
        &self,
        writer: StateWriter,
        (snapshots, history): (SharedSnapshot, OverviewHistory),
        completions: Completions,
        workers: &mut Workers,
    ) -> Result<PoolHandle<StateJob>, StartError> {
        let clock = Arc::clone(&self.clock);
        let fail_stop = self.fail_stop.clone();
        workers.actor(
            "state",
            STATE_QUEUE,
            writer,
            move |writer: &mut StateWriter, job: StateJob| {
                // After a fail-stop the writer's state is not trusted again.
                if fail_stop.is_halted() {
                    return;
                }
                fail_stop.guard("state", || {
                    if let Some(ack) = run_state_job(writer, job, clock.as_ref()) {
                        history.record(&snapshots.latest());
                        completions.ingestion(IngestionCompletion::Committed(ack));
                    }
                });
            },
        )
    }

    /// Keeps `history` in its file (D-82). It is spawned after the state's
    /// actor, so its last write holds everything that was recorded.
    pub(super) fn keep_overview(
        &self,
        history: OverviewHistory,
        paths: &StatePaths,
        workers: &mut Workers,
    ) -> Result<(), StartError> {
        let logger = Arc::clone(&self.logger);
        let database =
            OverviewDatabase::new(paths.history_tiers_database.clone(), Arc::clone(&logger));
        workers.looping("history", move |stop| {
            OverviewKeeper::new(history, Box::new(database), logger).run(stop);
        })
    }

    pub(super) fn spawn_collectors(
        effective: &Config,
        registry: Vec<Arc<dyn Collector>>,
        completions: Completions,
        workers: &mut Workers,
    ) -> Result<PoolHandle<CollectionPlan>, StartError> {
        workers.pool(
            "collector",
            (
                effective.runtime.compute_workers,
                effective.queues.collector_jobs,
            ),
            move |plan: CollectionPlan| {
                completions.ingestion(run_collection(&registry, &plan));
            },
        )
    }

    pub(super) fn spawn_config(
        repository: FileConfigRepository,
        completions: Completions,
        workers: &mut Workers,
    ) -> Result<PoolHandle<ConfigJob>, StartError> {
        workers.actor(
            "config",
            CONFIG_QUEUE,
            repository,
            move |repository: &mut FileConfigRepository, job: ConfigJob| {
                completions.control(run_config_job(repository, job));
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use dgxtop_core::ports::Dispatch;

    use super::*;

    /// Every worker spawned through `Workers` is stopped at shutdown, an
    /// actor, a pool and a thread with its own loop alike, each asked for
    /// its own share of the time.
    #[test]
    fn every_spawned_worker_is_stopped_at_shutdown() {
        let mut workers = Workers::default();
        let actor = workers
            .actor("acme-actor", 2, (), |(): &mut (), _: u8| {})
            .unwrap();
        let pool = workers.pool("acme-pool", (1, 2), |_: u8| {}).unwrap();
        let (told, stopped) = mpsc::channel();
        workers
            .looping("acme-loop", move |stop| {
                told.send(stop.recv()).unwrap_or_default();
            })
            .unwrap();
        let asked = AtomicUsize::new(0);
        let warnings = workers.stop_each(|| {
            asked.fetch_add(1, Ordering::SeqCst);
            Duration::from_millis(500)
        });
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 3);
        assert_eq!(stopped.try_recv(), Ok(Ok(())));
        assert!(actor.try_dispatch(1).is_err(), "the actor still takes jobs");
        assert!(pool.try_dispatch(1).is_err(), "the pool still takes jobs");
    }

    /// A worker still busy when its time runs out is named in a warning.
    #[test]
    fn a_worker_busy_at_shutdown_is_named() {
        let mut workers = Workers::default();
        let (started, running) = crossbeam_channel::bounded(1);
        let (release, wait) = crossbeam_channel::bounded::<()>(1);
        let actor = workers
            .actor("acme-busy", 2, (), move |(): &mut (), _: u8| {
                started.send(()).unwrap_or_default();
                wait.recv().unwrap_or_default();
            })
            .unwrap();
        actor.try_dispatch(1).unwrap();
        running.recv().unwrap();
        let (_open, never) = mpsc::channel::<()>();
        workers
            .looping("acme-loop", move |_stop| {
                never.recv().unwrap_or_default();
            })
            .unwrap();
        let warnings = workers.stop_each(|| Duration::from_millis(20));
        release.send(()).unwrap_or_default();
        assert_eq!(
            warnings,
            [
                "worker acme-busy still busy at shutdown",
                "worker acme-loop still busy at shutdown",
            ]
        );
    }
}
