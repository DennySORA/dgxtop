//! # dgxtop-compression
//!
//! Compression of dgxtop (D-79): one series kept in buckets of every bar
//! size (1 minute to 24 hours, D-77, D-78), each size with its latest
//! buckets, and laid out as the bars of a chart. No I/O, no clock, no
//! threads.

#![forbid(unsafe_code)]

mod bar_series;
mod bars;
mod bucket;

pub use bar_series::BarSeries;
pub use bucket::Bucket;
