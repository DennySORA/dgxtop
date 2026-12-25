//! # dgxtop-adapters
//!
//! Read-only telemetry adapters (one per driver interface), each a
//! `dgxtop_core::ports::TelemetryPort`, and apart from them
//! [`process_action`], the only code that signals a process.

pub mod common;
pub mod filesystem;
pub mod hwmon;
pub mod network;
pub mod nvml;
pub mod powercap;
pub mod process_action;
pub mod procfs;
pub mod registry;
pub mod replay;
pub mod thermal;
