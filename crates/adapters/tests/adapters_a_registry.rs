//! The live adapters are built by their names.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use dgxtop_adapters::registry::{AdapterOptions, build_live_adapter};
use dgxtop_core::naming::adapters;
use dgxtop_core::testing::{FakeClock, host_id};

#[test]
fn every_live_adapter_is_built_by_its_name_and_no_other() {
    let is_built = |name: &str| {
        build_live_adapter(
            name,
            FakeClock::new(0),
            host_id("h"),
            AdapterOptions::default(),
        )
        .is_some()
    };
    for name in adapters::LIVE {
        assert!(is_built(name), "{name}");
    }
    for name in ["bogus", "libnvidia-ml.so", "replay", "replay-2"] {
        assert!(!is_built(name), "{name}");
    }
}
