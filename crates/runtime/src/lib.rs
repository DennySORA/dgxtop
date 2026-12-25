//! # dgxtop-runtime
//!
//! The mechanics under dgxtop: threads, child processes, the terminal, the
//! log file and what the host says about itself. It decides nothing about
//! what is read, when, or what it means.
//!
//! | Module | What it does |
//! |---|---|
//! | [`readers`] | one thread per adapter; the adapters that can hang run in a child process |
//! | [`queues`] | fixed worker pools behind bounded queues |
//! | [`terminal`] | non-blocking terminal output and the wait for input |
//! | [`logger`] | the log file, written by its own thread |
//! | [`signals`] | the termination flag |
//! | [`clock`], [`timezone`], [`users`] | the boot clock, the host's identity, the local time and login names |

pub mod clock;
pub mod logger;
pub mod queues;
pub mod readers;
pub mod signals;
pub mod terminal;
pub mod timezone;
pub mod users;
