//! Real worker wiring for the scenarios, mirroring the private assembly in
//! `crates/dgxtop/src/monitor/`: the config, collector, history and state
//! workers on the runtime's fixed pools and actors, and the archive actor
//! the state feeds. The only deviations are test seams: a [`Gate`] in front
//! of the archive and a probe recording what it did. Every worker runs the
//! production job functions (`dgxtop::control_ops`,
//! `dgxtop::collection_ops`, `dgxtop::state_actor`) on the program's queue
//! sizes (`dgxtop::worker_queues`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crossbeam_channel::Sender;
use dgxtop::collection_ops::run_collection;
use dgxtop::control_ops::{run_config_job, run_history_job};
use dgxtop::state_actor::run_state_job;
use dgxtop::worker_queues::{ARCHIVE_QUEUE, CONFIG_QUEUE, STATE_QUEUE};
use dgxtop_core::action::PersistenceStatus;
use dgxtop_core::canonical::CollectionPlan;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::config::Config;
use dgxtop_core::errors::InfraError;
use dgxtop_core::ports::{
    ArchiveJournal, ArchiveReceipt, ArchiveSink, Collector, ConfigJob, ControlCompletion, Dispatch,
    HistoryJob, IngestionCompletion, OverviewReader, StateJob,
};
use dgxtop_manager::ManagerInboxes;
use dgxtop_runtime::queues::{PoolHandle, StopReport, spawn_actor, spawn_pool};
use dgxtop_state::StateWriter;
use dgxtop_store::archive::{ArchiveStats, SqliteArchive};
use dgxtop_store::config::FileConfigRepository;

use super::probes::Gate;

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

    pub const fn new(
        ingestion: Sender<IngestionCompletion>,
        control: Sender<ControlCompletion>,
    ) -> Self {
        Self { ingestion, control }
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

/// Bounded stop of one worker (its `PoolHandle::stop`).
type Stopper = Box<dyn Fn(Duration) -> StopReport + Send>;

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

    /// Stops every worker, each within `timeout` (busy ones are detached).
    pub fn stop_all(&mut self, timeout: Duration) -> Vec<(String, StopReport)> {
        self.workers
            .drain(..)
            .map(|(name, stop)| (name, stop(timeout)))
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

pub fn spawn_history_pool(
    config: &Config,
    history: Arc<dyn OverviewReader>,
    clock: Arc<dyn TimeProvider>,
    completions: Completions,
) -> PoolHandle<HistoryJob> {
    spawn_pool(
        "history",
        usize::try_from(config.runtime.history_workers).unwrap_or(1),
        usize::try_from(config.queues.history_requests).unwrap_or(4),
        move |job: HistoryJob| {
            completions.control(run_history_job(history.as_ref(), &job, clock.as_ref()));
        },
    )
    .expect("spawn history pool")
}

/// What the archive actor did with each journal it received.
#[derive(Debug, Clone, Default)]
pub struct ArchiveRecord {
    pub receipts: Vec<ArchiveReceipt>,
    pub failures: Vec<InfraError>,
    pub stats: ArchiveStats,
    pub status: Option<PersistenceStatus>,
}

#[derive(Debug, Default)]
pub struct ArchiveProbe(Mutex<ArchiveRecord>);

impl ArchiveRecord {
    /// Journals the archive finished (persisted or failed).
    pub fn processed(&self) -> u64 {
        u64::try_from(self.receipts.len() + self.failures.len()).unwrap_or(u64::MAX)
    }
}

impl ArchiveProbe {
    pub fn snapshot(&self) -> ArchiveRecord {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn record(
        &self,
        result: Result<ArchiveReceipt, InfraError>,
        stats: ArchiveStats,
        persistence: PersistenceStatus,
    ) {
        let mut record = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match result {
            Ok(receipt) => record.receipts.push(receipt),
            Err(error) => record.failures.push(error),
        }
        record.stats = stats;
        record.status = Some(persistence);
    }
}

/// Archive actor; each journal first passes `gate` (stuck storage).
pub fn spawn_archive_worker(
    archive: SqliteArchive,
    gate: Gate,
    probe: Arc<ArchiveProbe>,
) -> PoolHandle<ArchiveJournal> {
    spawn_actor(
        "archive",
        ARCHIVE_QUEUE,
        archive,
        move |archive: &mut SqliteArchive, journal: ArchiveJournal| {
            gate.pass();
            let result = archive.append(journal);
            let stats = archive.stats();
            let persistence = archive.status();
            probe.record(result, stats, persistence);
        },
    )
    .expect("spawn archive worker")
}

/// The archive side of the state actor: journals go to the archive actor
/// with `try_dispatch`; a refusal (busy archive) is counted, never waited on.
#[derive(Clone)]
pub struct ArchiveFeed {
    worker: PoolHandle<ArchiveJournal>,
    accepted: Arc<AtomicU64>,
    refused: Arc<AtomicU64>,
}

impl ArchiveFeed {
    pub fn new(worker: PoolHandle<ArchiveJournal>) -> Self {
        Self {
            worker,
            accepted: Arc::new(AtomicU64::new(0)),
            refused: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Journals the archive mailbox accepted.
    pub fn accepted(&self) -> u64 {
        self.accepted.load(Ordering::SeqCst)
    }

    /// Journals the busy archive refused (the monitor only logs them).
    pub fn refused(&self) -> u64 {
        self.refused.load(Ordering::SeqCst)
    }

    fn offer(&self, journal: ArchiveJournal) {
        let counter = match self.worker.try_dispatch(journal) {
            Ok(()) => &self.accepted,
            Err(_) => &self.refused,
        };
        counter.fetch_add(1, Ordering::SeqCst);
    }
}

pub fn spawn_state_worker(
    writer: StateWriter,
    archive: Option<ArchiveFeed>,
    clock: Arc<dyn TimeProvider>,
    completions: Completions,
    archive_bytes: u64,
) -> PoolHandle<StateJob> {
    spawn_actor(
        "state",
        STATE_QUEUE,
        writer,
        move |writer: &mut StateWriter, job: StateJob| {
            if let Some(ack) = run_state_job(writer, job, clock.as_ref()) {
                completions.ingestion(IngestionCompletion::Committed(ack));
            }
            if let Some(archive) = &archive
                && let Some(journal) = writer.take_archive_journal(archive_bytes)
            {
                archive.offer(journal);
            }
        },
    )
    .expect("spawn the state worker")
}
