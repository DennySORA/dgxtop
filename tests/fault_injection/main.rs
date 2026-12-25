//! Composition-level fault-injection suite.
//!
//! Each scenario assembles the real concretes the composition root wires
//! together — the Manager on its own control thread, the state actor, the
//! file configuration repository, the collector pool and the readers — and
//! fakes only the fault itself: a replay fixture whose reads hang, or
//! budgets that run full. What a broken child process does is shown in
//! `crates/runtime/tests/readers.rs` and with the whole program in
//! `tests/pty`.
//!
//! Scenarios run one at a time (`support::probes::serial`). Every wait is
//! bounded; time-heavy state machines (overload recovery needs 90 s of
//! healthy samples) run on a fake clock.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

mod support;

mod hung_source;
mod overload;
