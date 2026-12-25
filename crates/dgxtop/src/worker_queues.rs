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
/// Probes of the followed processes waiting (D-76): each reads what is
/// followed when it runs, so one behind the running one is enough.
pub const PROCESS_PROBE_QUEUE: usize = 1;
