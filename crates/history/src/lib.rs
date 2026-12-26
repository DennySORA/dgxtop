//! # dgxtop-history
//!
//! The history of dgxtop (D-79, D-171): it takes what the state knows after
//! each beat, records the series the charts show and the GPU processes' runs
//! by the second, and answers the Manager's reads.
//!
//! What is recorded lies in blocks of time: seconds, which are made into
//! minutes, which are made into quarters of an hour. Packed by
//! `dgxtop-compression`, a day of seconds takes a megabyte or two. The
//! [`Keeper`] works on a thread the composition root lends it: it closes the
//! blocks whose time is over and keeps them in the store's file.

#![forbid(unsafe_code)]

mod blocks;
mod clock;
mod earlier;
pub mod events;
mod history;
mod keeper;
mod pen;
pub mod playback;
mod process;
mod series;
#[cfg(test)]
mod tests;

pub use history::{History, Pages};
pub use keeper::Keeper;
