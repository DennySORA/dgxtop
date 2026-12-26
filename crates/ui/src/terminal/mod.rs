//! The terminal: the loop on its main thread, what reaches it and what
//! comes back.

mod ability;
mod clock;
mod error;
mod fit;
mod input;
mod output;
mod pace;
mod probe;
mod runner;
mod screen;
mod setup;

pub(crate) use ability::{Ability, Colors, Glyphs, is_utf8};
pub use error::TuiError;
pub(crate) use fit::Fit;
pub use runner::{TuiExit, TuiExitReason};
pub use setup::{Terminal, install_panic_hook, restore_terminal, run_tui};
