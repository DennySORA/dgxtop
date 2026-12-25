//! # dgxtop-history
//!
//! The history of dgxtop (D-79): it takes what the state committed, decides
//! what is kept and for how long, and answers the Manager's reads. The
//! compression into bars of every size is `dgxtop-compression`'s; the SQLite
//! files are the store's, reached through ports.
//!
//! * [`OverviewHistory`] (D-82): the series of the history charts, from the
//!   committed snapshot straight into their bars; an [`OverviewKeeper`]
//!   keeps them in their file.
//! * [`ProcessHistory`] (D-76): the process actor follows the GPU
//!   processes' runs and memory; the Manager hands it the committed process
//!   tables with the snapshot and catalog they came with and reads the model
//!   it publishes ([`PublishedProcessHistory`]) through
//!   `ProcessHistoryReader`.

#![forbid(unsafe_code)]

mod held;
mod overview;
mod process;

pub use overview::{OverviewHistory, OverviewKeeper};
pub use process::{
    ProcessHistory, ProcessHistoryPorts, ProcessHistorySettings, PublishedProcessHistory,
};
