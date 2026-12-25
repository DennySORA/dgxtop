//! Ports between the crates of the D-79 architecture.
//!
//! Every implementation crate depends only on `dgxtop-core` (the history
//! also on the pure `dgxtop-compression`); only the composition root
//! (`dgxtop`) wires the concrete types behind these traits.
//!
//! * Adapters: `TelemetryPort` (read-only, in its reader's thread).
//! * Collectors: pure `Collector::collect` (state in, state out).
//! * State: `StoreWriter` (the state actor only), `SnapshotReader` and
//!   `TrendReader` (the short trends it fills at commit, D-99); the
//!   Manager reaches the actor with `StateJob`s.
//! * History: `OverviewReader` (the charts' bars, D-82) and
//!   `ProcessHistoryPort` (the GPU process runs and their parts of the
//!   memory charts), both answered from memory.
//! * Store (SQLite and files only): `OverviewStore` (D-82) and
//!   `ProcessHistoryStore` (D-76).
//! * Runtime: `Dispatch<J>` submits jobs to fixed workers without blocking;
//!   results come back as `IngestionCompletion` / `ControlCompletion`;
//!   `Logger` is the bounded file log.
//! * UI: `SessionPort` (commands, projections, results) and
//!   `TerminalTransport` / `InputGate` (non-blocking terminal I/O owned by
//!   the runtime).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::action::{Signal, StopReport};
use crate::budget::CapacityError;
use crate::canonical::{
    CatalogSnapshot, CollectionBatch, CollectionPlan, CommitGuard, GapRecord, ImmutableSnapshot,
    StoreAck,
};
use crate::commands::{Command, CommandResult};
use crate::errors::InfraError;
use crate::identity::{AdapterId, CollectorId, EntityId, MetricKey, ProcessKey};
use crate::observation::{CatalogDelta, DiscoverRequest, ObservationBatch, ReadPlan};
use crate::overview_history::{OverviewBucket, SeriesInEveryBoot, StoredSeries};
use crate::process_history::StoredRun;
use crate::process_model::{ProcessHistoryModel, RunDetail, RunRequest};
use crate::tiers::Tier;
use crate::view::{DiskHistory, HistoryPart, HostStatus, Trend, ViewModel};

/// Read-only telemetry adapter. Owns its driver handles; returns native values
/// with provenance; never writes stores, never renders, never signals.
pub trait TelemetryPort: Send {
    fn discover(&mut self, request: &DiscoverRequest) -> CatalogDelta;
    fn read(&mut self, plan: &ReadPlan) -> ObservationBatch;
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

/// The history of the GPU processes (D-76): it follows each as a run and
/// records what each holds, and answers from memory.
pub trait ProcessHistoryPort: Send + Sync {
    /// Takes the process table of a committed `snapshot`, read every
    /// `period_ms`, with what a sample needs of the rest of the snapshot and
    /// of the `catalog`. Whether the table is a new one: every commit of a
    /// cycle carries the same.
    fn record(
        &self,
        snapshot: &ImmutableSnapshot,
        catalog: &CatalogSnapshot,
        period_ms: u64,
    ) -> bool;
    /// dgxtop sent `signal` to `key` (D-71): why it ends, if it soon does.
    fn note_signal(&self, key: &ProcessKey, signal: Signal);
    /// The user deleted these runs (D-108): the ended ones leave the list
    /// now and the file with its next write; a run still running stays.
    fn delete(&self, runs: &[ProcessKey]);
    /// The runs and colors; the same `Arc` until something changed.
    fn latest(&self) -> Arc<ProcessHistoryModel>;
    /// The run `request` names, with its bars; `None` when it is not listed.
    fn run(&self, request: &RunRequest) -> Option<RunDetail>;
    /// Each tracked process's part of a memory chart of the GPUs in `gpus`,
    /// a mean for each bar of `tier` in `window` (`[start, end)`, UTC), in
    /// color order; a process that held nothing there is left out.
    fn memory_parts(
        &self,
        gpus: &BTreeSet<EntityId>,
        tier: Tier,
        window: (i64, i64),
    ) -> Vec<HistoryPart>;
}

/// The file the runs are kept in (D-76).
pub trait ProcessHistoryStore: Send {
    /// Opens the file and reads every run it keeps, its buckets of each size
    /// oldest first.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the file cannot be opened or read;
    /// nothing in it changed then.
    fn load(&mut self) -> Result<Vec<StoredRun>, InfraError>;
    /// Writes the runs and their buckets over what it holds of them, and
    /// deletes the runs in `gone`, in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when nothing was written.
    fn save(&mut self, runs: &[StoredRun], gone: &[ProcessKey]) -> Result<(), InfraError>;
    /// Deletes what the history no longer shows: the buckets of a size past
    /// its latest [`TIER_BUCKETS`](crate::tiers::TIER_BUCKETS).
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when nothing was deleted.
    fn prune(&mut self) -> Result<(), InfraError>;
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

/// A question to an adapter's reader. Serialized for the adapters that run
/// in a child process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Another interval, in milliseconds, for the samples from now on.
    SetInterval(u32),
}

/// Why an adapter gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdapterFailure {
    /// None before the deadline.
    TimedOut,
    /// Its thread or process broke or is not running.
    HostUnavailable,
    /// What came was no answer.
    Protocol,
}

/// Data-path completions delivered to the Manager.
#[derive(Debug)]
pub enum IngestionCompletion {
    Batch {
        adapter_id: AdapterId,
        request_id: Uuid,
        host_generation: u32,
        result: Result<Arc<ObservationBatch>, AdapterFailure>,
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
    /// The settings were written, or not: why, in words.
    SettingsSaved(Result<(), String>),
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
