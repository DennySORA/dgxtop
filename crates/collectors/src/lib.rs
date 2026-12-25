//! # dgxtop-collectors
//!
//! What follows from what was read (D-79): a rate from two readings of a
//! counter ([`change`]), one figure from several sensors ([`together`]),
//! the process table ([`processes`]) and a followed run's figures
//! ([`probe`]).
//!
//! Everything here is a function: what an earlier reading left comes in
//! and what the next one needs goes out. The state keeps it.

#![forbid(unsafe_code)]

pub mod change;
pub mod probe;
pub mod processes;
pub mod together;
