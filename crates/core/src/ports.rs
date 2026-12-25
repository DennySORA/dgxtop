//! What one part of dgxtop needs of another that it does not know: the
//! files behind the histories, the screen's end of the Manager, the
//! terminal and the log.
//!
//! `dgxtop` alone puts the parts together. What only has one form is no
//! trait here: the state, the histories and the readers are used as they
//! are.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::action::StopReport;
use crate::commands::{Command, CommandResult};
use crate::errors::InfraError;
use crate::identity::ProcessKey;
use crate::overview_history::StoredSeries;
use crate::process_history::StoredRun;
use crate::view::ViewModel;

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

/// What a worker of the Manager is done with.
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

/// Why the Manager did not take a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refused {
    #[error("too many commands wait already")]
    Busy,
    #[error("dgxtop is stopping")]
    Stopped,
}

/// The screen's end of the Manager.
pub trait SessionPort: Send {
    /// `wake` is called whenever a model, a result or the Manager's stop is
    /// there to be taken, so the frontend waits instead of asking.
    fn wake_with(&self, wake: Arc<dyn Wake>);
    /// Hands over a command without waiting for it to be done.
    ///
    /// # Errors
    ///
    /// Returns a `Refused` when nothing will happen.
    fn submit(&self, command: Command) -> Result<(), Refused>;
    /// The newest model since the last call.
    fn take_model(&self) -> Option<Arc<ViewModel>>;
    /// What there is to tell about the commands, at most `max` at a time.
    fn drain_results(&self, max: usize) -> Vec<CommandResult>;
    /// Asks the Manager to stop; it never waits behind the commands.
    fn request_shutdown(&self, reason: &str);
    /// The Manager stops, and the frontend with it.
    fn shutdown_requested(&self) -> bool;
    /// The size of the screen, which says how many bars a chart has.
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

/// Takes lines for the log; it never makes a caller wait.
pub trait Logger: Send + Sync {
    fn log(&self, level: LogLevel, target: &'static str, message: &str);
}

/// Logger that discards everything.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullLogger;

impl Logger for NullLogger {
    fn log(&self, _level: LogLevel, _target: &'static str, _message: &str) {}
}
