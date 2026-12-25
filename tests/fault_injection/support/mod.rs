//! Test rig shared by the fault-injection scenarios.
//!
//! * [`probes`]: serial lock, temp dirs, free-space double, storage gate,
//!   bounded polling and `/proc` leak counters.
//! * [`workers`]: real workers wired like the composition root.
//! * [`manager_rig`]: a real Manager on its own control thread.
//! * [`filesystem`]: failpoint filesystem plus an unreadable file.
//! * [`hosts`]: replay fixtures split per backend, `dgxtop --adapter-host`
//!   child launches and an unreapable-child launcher.
//! * [`telemetry_rig`]: Manager + supervisor + collectors + state.

pub mod filesystem;
pub mod hosts;
pub mod manager_rig;
pub mod probes;
pub mod telemetry_rig;
pub mod workers;
