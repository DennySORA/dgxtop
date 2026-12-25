//! How much waits for each worker, and how many share the work. The
//! composition root sizes its workers with these, and the integration rigs
//! reuse them, so a rig's back-pressure is the program's.

/// Readings waiting to be collected, and their bytes.
pub const INGRESS_BATCHES: usize = 32;
pub const INGRESS_BYTES: u64 = 8 << 20;
/// Threads that collect readings, and plans waiting for one.
pub const COLLECTOR_THREADS: usize = 2;
pub const COLLECTOR_QUEUE: usize = 8;
/// State jobs waiting: commits, gaps, maintenance and a changed interval.
pub const STATE_QUEUE: usize = 64;
/// Probe jobs waiting (D-76); the process actor keeps one in flight.
pub const PROCESS_PROBE_QUEUE: usize = 2;
/// Inputs waiting for the history's process actor (D-79): a table each
/// process period, a tick each commit, the probe's and the stores' answers.
pub const PROCESS_HISTORY_INPUTS: usize = 64;
/// Process history store jobs waiting (D-76): a journal every 10 s, the
/// short-term file every 30 s, a run's read now and then.
pub const PROCESS_HISTORY_QUEUE: usize = 8;
