//! Ports between the crates of the D-79 architecture.
//!
//! Every implementation crate depends only on `dgxtop-core` (the history
//! also on the pure `dgxtop-compression`); only the composition root
//! (`dgxtop`) wires the concrete types behind these traits.
//!
//! * Adapters: `TelemetryPort` (read-only, inside adapter hosts) and
//!   `ProcessProbe` (the followed GPU processes, D-76).
//! * Collectors: pure `Collector::collect` (state in, state out) and
//!   `ProbeDeriver` (the probe readings' rates, D-79).
//! * State: `StoreWriter` (the state actor only), `SnapshotReader` and
//!   `TrendReader` (the short trends it fills at commit, D-99); the
//!   Manager reaches the actor with `StateJob`s.
//! * History: `OverviewReader` (the charts' bars, D-82),
//!   `ProcessHistoryReader` (the GPU process runs) and
//!   `ProcessMemoryReader` (their parts of the memory charts), all read by
//!   the Manager; its process actor takes `ProcessHistoryInput`s.
//! * Store (SQLite and files only): `ConfigRepository`, `OverviewStore`
//!   (D-82) and `ProcessHistoryStore` (D-76); each executes what its owner
//!   decided (D-94, D-95).
//! * Runtime: `Dispatch<J>` submits jobs to fixed workers without blocking;
//!   results come back as `IngestionCompletion` / `ControlCompletion`;
//!   `Logger` is the bounded file log.
//! * UI: `SessionPort` (commands, projections, results) and
//!   `TerminalTransport` / `InputGate` (non-blocking terminal I/O owned by
//!   the runtime).

use std::collections::BTreeSet;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::action::{PersistenceStatus, Signal, StopReport};
use crate::budget::{BytePermit, CapacityError};
use crate::canonical::{
    CatalogSnapshot, CollectionBatch, CollectionPlan, CommitGuard, GapRecord, ImmutableSnapshot,
    StoreAck,
};
use crate::commands::{Command, CommandResult};
use crate::config::{Config, ConfigError, SamplingConfig, ValidationIssue};
use crate::errors::InfraError;
use crate::identity::{AdapterId, CollectorId, EntityId, MetricKey, ProcessKey};
use crate::observation::{
    AdapterManifest, CatalogDelta, DiscoverRequest, ObservationBatch, ReadPlan,
};
use crate::overview_history::{OverviewBucket, SeriesInEveryBoot, StoredSeries};
use crate::process_history::{
    BucketRequest, ProcessHistoryJournal, ProcessHistoryLoad, ProcessHistoryLoadRequest,
    RecentHistory, RunBucketRow, StoreUsage,
};
use crate::process_model::{MemoryPart, ProcessHistoryModel, ProcessTableSample, RunRequest};
use crate::process_probe::{ProbeReading, ProbeReport, ProbeState, ProbeTarget};
use crate::tiers::Tier;
use crate::view::{DiskHistory, HostStatus, Trend, ViewModel};

/// Read-only telemetry adapter. Owns its driver handles; returns native values
/// with provenance; never writes stores, never renders, never signals.
pub trait TelemetryPort: Send {
    fn manifest(&self) -> &AdapterManifest;
    fn discover(&mut self, request: &DiscoverRequest) -> CatalogDelta;
    fn read(&mut self, plan: &ReadPlan) -> ObservationBatch;
    fn shutdown(&mut self);
}

/// Pure domain collector: normalization, validation, origin de-duplication,
/// arbitration and derivation over bounded committed state.
pub trait Collector: Send + Sync {
    fn id(&self) -> &CollectorId;
    /// Whether batches of `(adapter_id, read_group)` feed this collector.
    /// `read_group` is the base group name (page suffix removed).
    fn consumes(&self, adapter_id: &AdapterId, read_group: &str) -> bool;
    /// Metrics of other domains whose committed samples a job reads
    /// (`CollectionPlan::committed`): none unless a derivation spans
    /// domains, like the host's total power (D-106).
    fn committed_metrics(&self) -> &'static [&'static str] {
        &[]
    }
    fn collect(&self, plan: &CollectionPlan) -> CollectionBatch;
}

/// Single writer of the live state (the state actor only).
pub trait StoreWriter: Send {
    /// Validates epoch/base/namespace/units, then commits samples and
    /// collector state atomically, or rejects the whole batch.
    fn commit_collection(
        &mut self,
        batch: CollectionBatch,
        guard: &CommitGuard,
        now_boot_ns: u64,
    ) -> StoreAck;
    fn record_gap(&mut self, gap: GapRecord);
    /// Lets what was not committed for long leave the snapshot.
    fn maintain(&mut self, now_boot_ns: u64);
}

/// Cheap access to the latest immutable snapshot.
pub trait SnapshotReader: Send + Sync {
    fn latest(&self) -> Arc<ImmutableSnapshot>;
}

/// Cheap access to the device catalog as the Manager last built it
/// (D-140): what names the entities of a snapshot's metrics for a reader
/// outside the control thread.
pub trait CatalogReader: Send + Sync {
    fn latest(&self) -> Arc<CatalogSnapshot>;
}

/// The state's short trends (D-79, D-99): the latest points of the
/// overview's sparkline series, one per new read, filled at commit.
pub trait TrendReader: Send + Sync {
    /// The latest `width` points of `key`, oldest first; empty when the
    /// state keeps none.
    fn trend(&self, key: &MetricKey, width: usize) -> Trend;
    /// Beside each of the latest `width` points of the `memory.used`
    /// series `used`: what the processes of the GPUs `gpus` held (their
    /// `gpu.memory.process_allocated` summed), a gap where any of them had
    /// no value; empty without a GPU.
    fn gpu_memory_beside(&self, used: &MetricKey, gpus: &BTreeSet<EntityId>, width: usize)
    -> Trend;
    /// Beside the same points: what `process` held on `gpus`, a gap where
    /// it held none, from the first point it held some (D-64); empty when
    /// it held none in the points kept.
    fn process_memory_beside(
        &self,
        used: &MetricKey,
        process: &ProcessKey,
        gpus: &BTreeSet<EntityId>,
        width: usize,
    ) -> Trend;
}

/// The Overview History's bars (D-82), answered from memory.
pub trait OverviewReader: Send + Sync {
    /// The bars of `tier` of `series` that start in `window`, `[start,
    /// end)` in UTC, oldest first, the last one with everything until now;
    /// a time without data has no bar.
    fn bars(
        &self,
        series: &SeriesInEveryBoot,
        tier: Tier,
        window: (i64, i64),
    ) -> Vec<OverviewBucket>;
    /// Whether it is kept on disk, and why not when that failed.
    fn disk(&self) -> DiskHistory;
}

/// The file the Overview History is kept in (D-82).
pub trait OverviewStore: Send {
    /// Opens the file and reads everything it holds, each size of a series
    /// oldest first.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the file cannot be opened or read.
    fn load(&mut self) -> Result<Vec<StoredSeries>, InfraError>;
    /// Writes the buckets in one transaction, over the ones it holds of the
    /// same start.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when nothing was written.
    fn save(&mut self, buckets: &[StoredSeries]) -> Result<(), InfraError>;
    /// Deletes what the history no longer shows: the buckets of a size past
    /// its latest [`TIER_BUCKETS`](crate::tiers::TIER_BUCKETS) and the
    /// series past
    /// [`MAX_OVERVIEW_SERIES`](crate::overview_history::MAX_OVERVIEW_SERIES).
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when nothing was deleted.
    fn prune(&mut self) -> Result<(), InfraError>;
}

/// Where the effective configuration came from at load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoadOrigin {
    /// No file existed; built-in defaults (not written until a commit).
    Defaults,
    File {
        path: String,
        sha256: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    pub config: Config,
    pub origin: LoadOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigLoadError {
    #[error("{path}: {error}")]
    Invalid { path: String, error: ConfigError },
    #[error("{path}: schema_version {found} is newer than supported; not rewritten")]
    FutureSchema { path: String, found: u64 },
    #[error("unsafe config path: {0}")]
    UnsafePath(String),
    #[error(transparent)]
    Io(#[from] InfraError),
}

/// Successful durable configuration commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistReceipt {
    pub revision: u32,
    pub sha256: String,
    pub path: String,
    /// Size of the committed file (the Settings view shows it beside the
    /// limit).
    pub file_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum PersistError {
    #[error("revision conflict: current revision is {current}")]
    Conflict { current: u32 },
    #[error("candidate invalid")]
    Invalid(Vec<ValidationIssue>),
    /// Failed before the rename: the previous file is intact.
    #[error(transparent)]
    Io(InfraError),
    /// The rename happened but durability is unknown (e.g. directory fsync
    /// failed); the repository reloaded what is on disk.
    #[error("commit outcome uncertain: {message}")]
    Uncertain {
        message: String,
        on_disk: Option<Box<Config>>,
    },
}

/// Versioned atomic JSON configuration store.
pub trait ConfigRepository: Send {
    /// # Errors
    ///
    /// Returns a `ConfigLoadError` when the file is invalid, of a newer schema,
    /// at an unsafe path or cannot be read.
    fn load(&mut self) -> Result<LoadedConfig, ConfigLoadError>;
    /// CAS on `revision`: stage -> temp 0600 -> fsync -> rename -> dir fsync.
    /// The candidate's revision must equal `expected_revision`; the stored
    /// document gets `expected_revision + 1`.
    ///
    /// # Errors
    ///
    /// Returns a `PersistError` when the revision conflicts, the document is
    /// invalid or the write fails or is left uncertain.
    fn compare_and_swap(
        &mut self,
        expected_revision: u32,
        candidate: &Config,
    ) -> Result<PersistReceipt, PersistError>;
    fn status(&self) -> PersistenceStatus;
}

/// Reads what the process history follows of a few GPU processes (D-76):
/// liveness, how a zombie ended, IO counters and, when asked, the command
/// line and working folder. Read-only: it never signals.
pub trait ProcessProbe: Send {
    fn probe(&mut self, targets: &[ProbeTarget]) -> ProbeReport;
}

/// Turns a probe reading of a running process into the values its run's
/// samples take (D-79: the process collector's transformation, kept apart
/// from the process history that follows the runs).
///
/// Pure: `previous` is what the last reading of the same process left;
/// the result is the state the next reading starts from.
pub trait ProbeDeriver: Send + Sync {
    /// `read_boot_ns` is when the probe read `reading`.
    fn derive(
        &self,
        previous: &ProbeState,
        reading: &ProbeReading,
        read_boot_ns: u64,
    ) -> ProbeState;
}

/// The stores of the process history (D-76): a long-term database of runs
/// and their buckets of a minute and more, and a short-term file of the
/// live runs' recent buckets.
///
/// They keep what they are told and read what they are asked; what stays
/// is the history's decision (D-94).
pub trait ProcessHistoryStore: Send {
    /// What both stores kept, read at startup, as `request` asks.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the system underneath fails: the
    /// filesystem, a pipe, the database or a driver, or when it does not answer
    /// in time.
    fn load(
        &mut self,
        request: &ProcessHistoryLoadRequest,
    ) -> Result<ProcessHistoryLoad, InfraError>;
    /// Writes the journal and says what the store holds then.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the system underneath fails: the
    /// filesystem, a pipe, the database or a driver, or when it does not answer
    /// in time.
    fn append(&mut self, journal: &ProcessHistoryJournal) -> Result<StoreUsage, InfraError>;
    /// Replaces the short-term file.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the system underneath fails: the
    /// filesystem, a pipe, the database or a driver, or when it does not answer
    /// in time.
    fn save_recent(&mut self, recent: &RecentHistory) -> Result<(), InfraError>;
    /// One run's buckets, for a run whose buckets are not in memory.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the system underneath fails: the
    /// filesystem, a pipe, the database or a driver, or when it does not answer
    /// in time.
    fn read_run(
        &mut self,
        key: &ProcessKey,
        buckets: &BucketRequest,
    ) -> Result<Vec<RunBucketRow>, InfraError>;
}

/// Process probe work (D-76).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessProbeJob {
    pub targets: Vec<ProbeTarget>,
}

/// Process history store work (D-76).
#[derive(Debug, Clone, PartialEq)]
pub enum ProcessHistoryJob {
    Load(ProcessHistoryLoadRequest),
    Append(ProcessHistoryJournal),
    SaveRecent(RecentHistory),
    ReadRun {
        key: ProcessKey,
        buckets: BucketRequest,
    },
}

/// What became of a [`ProcessHistoryJob`].
#[derive(Debug, Clone, PartialEq)]
pub enum ProcessHistoryCompletion {
    Loaded(Result<ProcessHistoryLoad, InfraError>),
    Appended(Result<StoreUsage, InfraError>),
    Saved(Result<(), InfraError>),
    RunRead {
        key: ProcessKey,
        result: Result<Vec<RunBucketRow>, InfraError>,
    },
}

/// What the history's process actor takes (D-79).
///
/// From the Manager the committed tables, the commits between them, the
/// signals dgxtop sent and the runs the screen shows; from the probe and the
/// stores what they did.
#[derive(Debug, Clone, PartialEq)]
pub enum ProcessHistoryInput {
    /// A committed process table new since the last one handed over.
    Table(Box<ProcessTableSample>),
    /// A commit without a new table: a finished probe is followed by the
    /// next one, and the writes leave when due.
    Tick,
    Probe(ProbeReport),
    Store(ProcessHistoryCompletion),
    /// dgxtop sent `signal` to `key` (D-71).
    Signal {
        key: ProcessKey,
        signal: Signal,
    },
    /// The screen shows this run.
    Show(RunRequest),
    /// The user deleted these runs (D-108): the ended ones leave the list
    /// and the stores; a run still running stays.
    Delete(Vec<ProcessKey>),
    /// At shutdown: whatever is left goes to the stores.
    Flush,
}

/// What the history's process actor publishes: the GPU process runs with
/// their colors, and what each of them held over time.
pub trait ProcessHistoryReader: Send + Sync {
    fn latest(&self) -> Arc<ProcessHistoryModel>;
    /// Each tracked process's part of a memory chart of the GPUs in `gpus`,
    /// in each of `cells` even cells of `window` (wall clock; a chart asks
    /// for its bars, D-97), in color order; a process that held nothing
    /// there is left out.
    fn memory_parts(
        &self,
        gpus: &BTreeSet<EntityId>,
        window: (u64, u64),
        cells: usize,
    ) -> Vec<MemoryPart>;
}

/// Non-blocking job submission to a fixed worker.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DispatchError {
    #[error("worker queue full")]
    Busy,
    #[error("worker stopped")]
    Closed,
    #[error(transparent)]
    Capacity(#[from] CapacityError),
}

/// Submits `J` to a bounded worker; never blocks the caller.
pub trait Dispatch<J>: Send {
    /// # Errors
    ///
    /// Returns a `DispatchError` when the worker is busy or closed, or its
    /// queue is full.
    fn try_dispatch(&self, job: J) -> Result<(), DispatchError>;
}

/// Adapter host work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterJob {
    Read(ReadPlan),
    Discover(DiscoverRequest),
}

/// What the live state's actor does for the Manager (D-79).
#[derive(Debug)]
pub enum StateJob {
    Commit {
        batch: Box<CollectionBatch>,
        guard: CommitGuard,
    },
    Gap(GapRecord),
    Maintain,
    /// A durable sampling change: future samples use its periods (stored
    /// deadlines never change).
    ApplySampling(SamplingConfig),
}

/// Config worker work.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigJob {
    Persist {
        request_id: Uuid,
        expected_revision: u32,
        candidate: Box<Config>,
    },
}

/// Ingress batch plus the byte permit that keeps it accounted while any
/// pipeline stage still references it.
#[derive(Debug)]
pub struct IngressBatch {
    batch: ObservationBatch,
    permit: Option<BytePermit>,
}

impl IngressBatch {
    #[must_use]
    pub const fn new(batch: ObservationBatch, permit: Option<BytePermit>) -> Self {
        Self { batch, permit }
    }

    #[must_use]
    pub const fn batch(&self) -> &ObservationBatch {
        &self.batch
    }

    pub fn accounted_bytes(&self) -> u64 {
        self.permit.as_ref().map_or(0, BytePermit::bytes)
    }
}

impl Deref for IngressBatch {
    type Target = ObservationBatch;
    fn deref(&self) -> &ObservationBatch {
        &self.batch
    }
}

/// Why an adapter request produced no batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterFailureKind {
    TimedOut,
    HostUnavailable,
    Protocol,
    CapacityExceeded,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterFailure {
    pub kind: AdapterFailureKind,
    pub message: String,
}

/// Data-path completions delivered to the Manager.
#[derive(Debug)]
pub enum IngestionCompletion {
    Batch {
        adapter_id: AdapterId,
        request_id: Uuid,
        host_generation: u32,
        result: Result<Arc<IngressBatch>, AdapterFailure>,
    },
    Catalog {
        adapter_id: AdapterId,
        request_id: Uuid,
        host_generation: u32,
        result: Result<CatalogDelta, AdapterFailure>,
    },
    Collected(Box<CollectionBatch>),
    CollectorFailed {
        collector_id: CollectorId,
        batch_id: Uuid,
        message: String,
    },
    Committed(StoreAck),
    HostStatus(HostStatus),
}

/// Control-path completions delivered to the Manager (never droppable).
#[derive(Debug)]
pub enum ControlCompletion {
    Config {
        request_id: Uuid,
        result: Result<PersistReceipt, PersistError>,
    },
    /// A step of ending a process.
    Stop(StopReport),
}

/// Ends a frontend's wait for input: something for it arrived.
pub trait Wake: Send + Sync {
    /// Never blocks; several wakes before the frontend looks are one.
    fn wake(&self);
}

/// The screen's end of the Manager.
pub trait SessionPort: Send {
    /// `wake` is called whenever a projection, a result or the Manager's
    /// stop is there to be taken, so the frontend waits instead of asking.
    fn wake_with(&self, wake: Arc<dyn Wake>);
    /// Hands over a command without waiting for it to be done.
    ///
    /// # Errors
    ///
    /// Returns a `DispatchError` when too many commands wait already or the
    /// Manager stopped; nothing happens then.
    fn submit(&self, command: Command) -> Result<(), DispatchError>;
    /// Latest pending projection (at most one is ever pending).
    fn take_projection(&self) -> Option<Arc<ViewModel>>;
    /// What there is to tell about the commands, at most `max` at a time.
    fn drain_results(&self, max: usize) -> Vec<CommandResult>;
    /// Asks the Manager to stop; it never waits behind the commands.
    fn request_shutdown(&self, reason: &str);
    /// The Manager stops, and the frontend with it.
    fn shutdown_requested(&self) -> bool;
    /// Pure viewport change (affects projection windowing only).
    fn set_viewport(&self, columns: u16, rows: u16);
}

/// Non-blocking terminal output, implemented in the runtime with `O_NONBLOCK`
/// and poll(POLLOUT); restores the original file flags.
pub trait TerminalTransport: Send {
    /// Writes what the terminal accepts now; `Ok(0)` means it would block.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    fn write_nonblocking(&mut self, bytes: &[u8]) -> std::io::Result<usize>;
    /// Waits up to `timeout` for writability.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    fn wait_writable(&mut self, timeout: Duration) -> std::io::Result<bool>;
    /// Restores the original descriptor flags (idempotent).
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    fn restore(&mut self) -> std::io::Result<()>;
}

/// Readiness of the terminal input device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputReadiness {
    Readable,
    /// Something arrived for the frontend ([`Wake`]).
    Woken,
    TimedOut,
    /// The terminal hung up (or errored); no further input will arrive.
    HungUp,
}

/// Waits for terminal input without depending on the input library's own
/// poll loop (which may spin on a hung-up terminal). Implemented in the
/// runtime with poll(2) on the controlling terminal.
pub trait InputGate: Send {
    /// Waits until input is pending, the gate is woken, the terminal hangs
    /// up, or `timeout` passes; the wake ends with the call that reports it.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    fn wait(&mut self, timeout: Duration) -> std::io::Result<InputReadiness>;

    /// Waits until the terminal hangs up (`Ok(true)`), the gate is woken or
    /// `timeout` passes, ignoring pending input: bytes the input library
    /// left unread must not turn its wait into a busy loop.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    fn wait_for_hang_up(&mut self, timeout: Duration) -> std::io::Result<bool>;
}

/// Log severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

/// Bounded, rate-limited logger; implementations must never block callers.
pub trait Logger: Send + Sync {
    fn log(&self, level: LogLevel, target: &'static str, message: &str);
}

/// Logger that discards everything.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullLogger;

impl Logger for NullLogger {
    fn log(&self, _level: LogLevel, _target: &'static str, _message: &str) {}
}
