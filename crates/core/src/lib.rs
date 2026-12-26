//! # dgxtop-core
//!
//! What the parts of dgxtop say to each other: what there is on a host
//! ([`entity`], [`metric`], [`identity`]), what an adapter reads and when
//! ([`reading`], [`schedule`]), what is known at one moment ([`snapshot`],
//! [`process_table`]), what the histories keep, what the screen draws
//! ([`view`]) and what the user asks for ([`commands`], [`config`]).
//!
//! It reads no file and opens nothing: it depends on std and a few small
//! crates for data.

#![forbid(unsafe_code)]

pub mod action;
pub mod bars;
pub mod clock;
pub mod commands;
pub mod config;
pub mod course;
pub mod digest;
pub mod entity;
pub mod errors;
pub mod event;
pub mod gpu_bandwidth;
pub mod gpu_error;
pub mod gpu_state;
pub mod identity;
pub mod isolated;
pub mod metric;
pub mod num;
pub mod ports;
pub mod pressure;
pub mod process_history;
pub mod process_model;
pub mod process_probe;
pub mod process_table;
pub mod reading;
pub mod recorded;
pub mod schedule;
pub mod snapshot;
pub mod snapshot_report;
pub mod text;
pub mod users;
pub mod view;
pub mod wire;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

/// Package version shared by every crate of the workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
