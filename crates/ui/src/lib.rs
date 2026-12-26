//! The interface of dgxtop: what the terminal shows and what its keys do.
//!
//! * `terminal` owns the terminal. Its loop sleeps until input, a wake of
//!   the Manager or the next frame of a movement, and sends only the cells
//!   that changed.
//! * `controller` answers keys and clicks: it changes the `state` of the
//!   screen, and what only the Manager can do leaves as a command. A process
//!   or a GPU is chosen by its identity, never by its row.
//! * `viewer` and `modules` draw the readings, a
//!   [`ViewModel`](dgxtop_core::view::ViewModel), as that state says. They
//!   measure nothing and correct nothing: a value that is missing is shown
//!   as missing, never as 0.
//! * `scene` is what a drawing leaves behind: the cells that stand still and
//!   the parts that move.
//! * `stage` composes every frame of a movement from it, `widgets` are what
//!   the views are built of and `theme` holds their colors.
//!
//! Drivers, files and the store are out of reach from here.

#![forbid(unsafe_code)]

mod clipboard;
mod color;
mod controller;
mod format;
mod modules;
mod motion;
mod num;
mod scene;
mod stage;
mod state;
mod terminal;
mod theme;
mod viewer;
mod views;
mod widgets;

#[cfg(test)]
mod test_fixtures;

pub use terminal::{
    Terminal, TuiError, TuiExit, TuiExitReason, install_panic_hook, restore_terminal, run_tui,
};
pub use viewer::{is_page_read, page};
