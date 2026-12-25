//! # dgxtop-store
//!
//! The files of dgxtop, and nothing but their mechanics (D-79): the
//! configuration, the Overview History's bars and the GPU process runs in
//! SQLite, the lock of the running instance and where all of them lie. What
//! is kept and for how long is the history's decision.

mod aside;
pub mod config;
pub mod fs;
pub mod lock;
pub mod overview_history;
pub mod paths;
pub mod process_history;
#[cfg(test)]
mod scratch;
pub mod sqlite;
