//! # dgxtop-runtime
//!
//! The mechanics under dgxtop: threads, child processes, the terminal, the
//! log file and what the host says about itself. It decides nothing about
//! what is read, when, or what it means.
//!
//! | Module | What it does |
//! |---|---|
//! | [`readers`] | one thread per adapter; what can hang works in a process of its own |
//! | [`terminal`] | non-blocking terminal output and the wait for input |
//! | [`logger`] | the log file, written by its own thread |
//! | [`signals`] | what asks dgxtop to end from outside |
//! | [`host`] | which machine this is, its users and as whom dgxtop runs |
//! | [`clock`] | the boot clock and the local time |

pub mod clock;
pub mod host;
pub mod logger;
pub mod readers;
pub mod signals;
pub mod terminal;

#[cfg(test)]
mod scratch;
