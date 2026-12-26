//! # dgxtop-manager
//!
//! What dgxtop does with what it reads: one thread that takes in the
//! readers' beats, keeps the state and the histories, does what the user
//! asks for and builds what the screen shows.
//!
//! [`Manager`] is that thread and [`SessionHandle`] the screen's end of it.
//! [`Telemetry`] is its picture of the host, which a single look at the host
//! uses without the rest.

#![forbid(unsafe_code)]

mod black_box;
mod commands;
mod history;
mod manager;
mod presentation;
mod session;
mod settings;
mod shutdown;
mod telemetry;
#[cfg(test)]
mod tests;
mod watch;

pub use manager::{Inbox, Manager, ManagerPorts, ManagerSetup};
pub use session::SessionHandle;
pub use settings::StartSettings;
pub use shutdown::ShutdownTrigger;
pub use telemetry::Telemetry;
