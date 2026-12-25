//! The terminal: the loop on its main thread, what reaches it and what
//! comes back.

mod clock;
mod error;
mod input;
mod output;
mod pace;
mod runner;
mod screen;
mod setup;

pub use error::TuiError;
pub use runner::{TuiExit, TuiExitReason};
pub use setup::{install_panic_hook, restore_terminal, run_tui};
