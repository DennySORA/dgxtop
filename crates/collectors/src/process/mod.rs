//! Process part of the collectors (D-79).
//!
//! The process table with its GPU process links and what each process's
//! descendants use, and the values the probe readings of the followed GPU
//! processes give their runs.

pub mod probe;
pub mod table;

pub use probe::ProcessProbeDeriver;
pub use table::ProcessCollector;
