//! # dgxtop-compression
//!
//! Compression of dgxtop (D-79, D-171): the samples of many series over one
//! stretch of time, a [`Strip`] each, packed into a few bytes. A value is
//! told by how it differs from the one before it, and an adaptive arithmetic
//! coder makes what comes as expected nearly free. What is lost is less than
//! a chart shows ([`Grain`]). No I/O, no clock, no threads.

#![forbid(unsafe_code)]

mod coder;
mod grain;
mod numbers;
mod packed;
mod strip;

pub use grain::Grain;
pub use packed::{Packed, Strips, Track, pack};
pub use strip::{Sample, Strip};
