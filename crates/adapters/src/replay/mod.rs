//! Replay adapter (`replay` / `replay-N`): serves recorded or synthetic
//! fixtures in the **replay namespace** only.
//!
//! Every source of a fixture must be `replay` or `simulated`; live sample
//! kinds are rejected at validation, so replay can never inject live data.
//! Read groups mirror the live groups as `<live adapter>.<group>`
//! (`naming::replay_group`) and are routed to the same collectors.
//!
//! * [`ReplayFixture`]: format `dgxtop-replay-fixture/1` (see `fixture`).
//! * [`ReplayAdapter`]: `TelemetryPort` over a fixture (see `adapter`).
//! * A small curated fixture ships as `crates/adapters/fixtures/replay/demo.json`
//!   for `dgxtop --replay`.

mod adapter;
mod fixture;

pub use self::adapter::{MAX_SOURCES_PER_HOST, ReplayAdapter};
pub use self::fixture::{
    FIXTURE_FORMAT, FaultKind, FixtureEntity, FixtureFault, FixtureSample, FixtureSource,
    FixtureValue, FixtureViolation, MAX_CYCLES, MAX_ENTITIES, MAX_FAULTS, MAX_FIXTURE_BYTES,
    MAX_HANG_MS, MAX_SAMPLES_PER_CYCLE, MAX_SIMULATED_LATENCY_US, MAX_SOURCES, MAX_TOTAL_SAMPLES,
    ReplayError, ReplayFixture,
};
