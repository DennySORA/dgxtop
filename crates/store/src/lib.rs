//! # dgxtop-store
//!
//! The files of dgxtop, and nothing but their mechanics (D-79): the
//! settings, the Overview History's bars and the GPU process runs in
//! SQLite, the lock of the running instance and where all of them lie. What
//! is kept and for how long is the history's decision.

mod aside;
pub mod lock;
pub mod overview_history;
pub mod paths;
pub mod process_history;
#[cfg(test)]
mod scratch;
pub mod settings;
pub mod sqlite;
mod whole_file;

/// The mode of every file dgxtop keeps: nobody else reads them.
pub(crate) const PRIVATE_FILE_MODE: u32 = 0o600;
