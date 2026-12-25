//! # dgxtop-history
//!
//! The history of dgxtop (D-79): it takes what the state knows after each
//! beat, decides what is kept and for how long, and answers the Manager's
//! reads. The bars of every size are `dgxtop-compression`'s; the files are
//! the store's.
//!
//! * [`OverviewHistory`] (D-82): the series of the history charts.
//! * [`ProcessHistory`] (D-76): the GPU processes' runs, and what each
//!   process held.
//!
//! Both record straight into their bars, answer from memory, and write what
//! ended to their file once a minute, on a thread the composition root lends
//! them ([`OverviewHistory::keep`], [`ProcessHistory::keep`]).

#![forbid(unsafe_code)]

mod clock;
mod held;
mod keeper;
mod overview;
mod process;

pub use overview::OverviewHistory;
pub use process::ProcessHistory;
