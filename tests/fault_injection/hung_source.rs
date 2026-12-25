//! A source that hangs inside a read, as in a driver that stopped
//! answering, with the rest of the program running: the real Manager,
//! collectors and live state, and two replay sources, one with the GPUs of
//! the demo and one with everything else.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use dgxtop_core::commands::ViewKind;
use dgxtop_core::sampling::READ_DEADLINE_MS;
use dgxtop_core::view::{CellState, HostState};

use crate::support::probes::{serial, wait_until};
use crate::support::telemetry_rig::{SAMPLING_MS, TelemetryRig, demo_of};

const GPUS: &str = "replay-1";
const REST: &str = "replay-2";
/// Longer than the scenario: the read never returns.
const HANG: Duration = Duration::from_secs(60);
const WAIT: Duration = Duration::from_secs(10);

#[test]
#[ignore = "fault-injection run (opt-in): cargo test --test fault_injection -- --ignored"]
fn a_hung_source_stops_nothing_else_and_does_not_hold_the_exit() {
    let _serial = serial();
    let mut rig = TelemetryRig::start(vec![
        (GPUS, demo_of("nvml.", Some((10, HANG)))),
        (REST, demo_of("", None)),
    ]);
    wait_until("both sources to be read", WAIT, || {
        rig.committed_ns("gpu").is_some() && rig.committed_ns("cpu").is_some()
    });
    wait_until("the GPU source to be known as hung", WAIT, || {
        rig.status(GPUS).state == HostState::Degraded
    });

    // Everything else is read at its pace.
    let last_gpu_values = rig.committed_ns("gpu");
    let mut commits = BTreeSet::new();
    let watched = Instant::now();
    while watched.elapsed() < Duration::from_secs(2) {
        commits.extend(rig.committed_ns("cpu"));
        assert_eq!(rig.status(REST).state, HostState::Healthy);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(commits.len() >= 5, "{} beats in 2 s", commits.len());
    assert_eq!(rig.committed_ns("gpu"), last_gpu_values);

    // The screen counts the source as broken and shows its last values as
    // old, not as current.
    rig.manager.show(ViewKind::Overview);
    let old_after_ms = 2 * u64::from(3 * SAMPLING_MS + READ_DEADLINE_MS);
    let model = rig
        .manager
        .projection_where("old GPU values", WAIT, |model| {
            model.header.hosts_healthy == 1
                && model.modules.gpu.as_deref().is_some_and(|gpu| {
                    let ages = gpu.cards.iter().map(|card| card.temperature.age_ms);
                    ages.flatten().any(|age| age > old_after_ms)
                })
        });
    assert_eq!(model.header.hosts_total, 2);
    for card in &model.modules.gpu.as_deref().expect("checked").cards {
        assert_ne!(card.temperature.state, CellState::Ok, "{}", card.label);
    }

    let quitting = Instant::now();
    assert_eq!(rig.tear_down(), Vec::<String>::new(), "still busy");
    assert!(
        quitting.elapsed() < Duration::from_millis(500),
        "{:?}",
        quitting.elapsed()
    );
}
