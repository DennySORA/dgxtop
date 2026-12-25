//! Test rig shared by the fault-injection scenarios.
//!
//! * [`probes`]: serial lock, temp dirs and bounded polling.
//! * [`workers`]: real workers wired like the composition root.
//! * [`manager_rig`]: a real Manager on its own control thread.
//! * [`telemetry_rig`]: Manager + readers + collectors + state.

pub mod manager_rig;
pub mod probes;
pub mod telemetry_rig;
pub mod workers;
