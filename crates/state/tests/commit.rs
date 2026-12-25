//! The commit of the live state: a batch is applied as a whole or not at
//! all, and readers see one new snapshot for each.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::sync::Arc;

use dgxtop_core::budget::{ByteLedger, Partition, PartitionLimits};
use dgxtop_core::canonical::{
    AckStatus, CanonicalValue, CollectionBatch, CollectorState, CommitGuard, CounterBase,
    Explanation, ProcessTable, StoreAck,
};
use dgxtop_core::config::Config;
use dgxtop_core::identity::{CollectorId, MetricKey};
use dgxtop_core::metric::{CanonicalUnit, Scalar, descriptor, ids};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::ports::{IngressBatch, SnapshotReader, StoreWriter};
use dgxtop_core::quality::{Freshness, Namespace, Quality, SampleKind, SelectionState};
use dgxtop_core::testing::{ObservationBuilder, batch_of, boot_id, metric_key, source_id};
use dgxtop_state::{LiveState, SharedSnapshot, StateWriter};
use uuid::Uuid;

const SECOND: u64 = 1_000_000_000;

/// A live state with the bookkeeping of one collector's commits.
struct Harness {
    writer: StateWriter,
    snapshots: SharedSnapshot,
    ledger: ByteLedger,
    collector: CollectorId,
    epoch: u64,
    cycle: u64,
}

impl Harness {
    fn new() -> Self {
        Self::build(ByteLedger::for_memory_limit_mib(256), Namespace::Live)
    }

    fn build(ledger: ByteLedger, namespace: Namespace) -> Self {
        let config = Config::defaults().unwrap();
        let (writer, snapshots) =
            LiveState::new(&config.store, &config.sampling, ledger.clone(), namespace).into_parts();
        Self {
            writer,
            snapshots,
            ledger,
            collector: CollectorId::new("network").unwrap(),
            epoch: 1,
            cycle: 0,
        }
    }

    fn batch(&mut self, values: Vec<CanonicalValue>) -> CollectionBatch {
        self.cycle += 1;
        CollectionBatch {
            batch_id: Uuid::new_v4(),
            collector_id: self.collector.clone(),
            cycle_id: self.cycle,
            epoch: self.epoch,
            config_revision: 1,
            catalog_revision: 1,
            policy_revision: 1,
            state_base_revision: self.snapshots.latest().collector_state(&self.collector).0,
            canonical: values,
            explanations: Vec::new(),
            inputs: Vec::new(),
            process_table: None,
            next_state: CollectorState::default(),
            failures: Vec::new(),
        }
    }

    fn commit_batch(&mut self, batch: CollectionBatch, now: u64) -> StoreAck {
        let guard = guard_for(&batch);
        self.writer.commit_collection(batch, &guard, now)
    }

    fn commit(&mut self, values: Vec<CanonicalValue>, now: u64) -> StoreAck {
        let batch = self.batch(values);
        self.commit_batch(batch, now)
    }
}

fn guard_for(batch: &CollectionBatch) -> CommitGuard {
    CommitGuard {
        expected_epoch: batch.epoch,
        collector_id: batch.collector_id.clone(),
        state_base_revision: batch.state_base_revision,
    }
}

fn temperature_key(entity: &str) -> MetricKey {
    metric_key(entity, ids::GPU_TEMPERATURE, "gpu")
}

/// A selected value read at `at`.
fn gauge(key: &MetricKey, value: f64, at: u64) -> CanonicalValue {
    CanonicalValue {
        key: key.clone(),
        cycle_id: 1,
        source_id: Some(source_id("nvml:0:temp")),
        source_generation: Some(1),
        unit: descriptor(key.metric_id.as_str())
            .map_or(CanonicalUnit::Count, |descriptor| descriptor.unit),
        value: Some(Scalar::from_f64(value).unwrap()),
        sample_kind: SampleKind::Measured,
        selection_state: SelectionState::Selected,
        quality: Quality::Verified,
        freshness: Freshness::Fresh,
        measurement_freshness: Freshness::Unknown,
        observed_boot_ns: None,
        read_finished_boot_ns: at,
        policy_revision: 1,
        candidate_source_ids: Vec::new(),
        reason_codes: Vec::new(),
        eligible_for_history: true,
    }
}

/// Sources that disagree: no value at `at`.
fn conflict(key: &MetricKey, at: u64) -> CanonicalValue {
    CanonicalValue {
        source_id: None,
        source_generation: None,
        value: None,
        selection_state: SelectionState::Conflict,
        eligible_for_history: false,
        reason_codes: vec!["source_conflict".to_owned()],
        ..gauge(key, 0.0, at)
    }
}

/// One reading for each of `count` GPUs.
fn wide(count: usize, value: f64, at: u64) -> Vec<CanonicalValue> {
    (0..count)
        .map(|index| gauge(&temperature_key(&format!("gpu:{index}")), value, at))
        .collect()
}

#[test]
fn a_commit_applies_samples_and_collector_state_together() {
    let mut harness = Harness::new();
    let key = metric_key("netif:ns:2", ids::NET_RX_BPS, "interface");
    let source = source_id("network:eth0:rx");
    let mut batch = harness.batch(vec![gauge(&key, 100.0, 3 * SECOND)]);
    batch.next_state.counters.insert(
        source.clone(),
        CounterBase {
            value: 1300,
            boot_id: boot_id("fake-boot"),
            generation: 1,
            sample_boot_ns: 3 * SECOND,
        },
    );
    let ack = harness.commit_batch(batch, 3 * SECOND);
    assert_eq!(ack.status, AckStatus::Committed);
    assert_eq!((ack.committed_revision, ack.state_revision), (1, 1));

    let snapshot = harness.snapshots.latest();
    assert_eq!(snapshot.revision, 1);
    let entry = snapshot.sample(&key).unwrap();
    assert_eq!(entry.sample.snapshot_revision, 1);
    assert_eq!(entry.sample.committed_boot_ns, 3 * SECOND);
    let last_good = entry.last_good.as_ref().unwrap();
    assert_eq!(last_good.value.to_f64_lossy(), 100.0);
    let (state_revision, state) = snapshot.collector_state(&harness.collector);
    assert_eq!((state_revision, state.revision), (1, 1));
    assert_eq!(state.counters[&source].value, 1300);
}

#[test]
fn a_stale_epoch_rejects_the_whole_batch_and_changes_nothing() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    harness.commit(vec![gauge(&key, 50.0, SECOND)], SECOND);
    let before = harness.snapshots.latest();

    // Batch computed for epoch 1 while the Manager already moved to epoch 2.
    let batch = harness.batch(vec![gauge(&key, 99.0, 2 * SECOND)]);
    let mut guard = guard_for(&batch);
    guard.expected_epoch = 2;
    let ack = harness.writer.commit_collection(batch, &guard, 2 * SECOND);
    assert_eq!(ack.status, AckStatus::RejectedStaleEpoch);
    assert!(ack.reason.unwrap().contains("epoch"));
    assert_eq!((ack.committed_revision, ack.state_revision), (1, 1));
    let after = harness.snapshots.latest();
    assert!(Arc::ptr_eq(&before, &after), "nothing was published");
    assert_eq!(harness.snapshots.counters().rejected_batches_total, 1);

    // A newer epoch commits; older epochs then stay stale.
    harness.epoch = 3;
    let ack = harness.commit(vec![gauge(&key, 51.0, 4 * SECOND)], 4 * SECOND);
    assert_eq!(ack.status, AckStatus::Committed);
    harness.epoch = 2;
    let ack = harness.commit(vec![gauge(&key, 52.0, 5 * SECOND)], 5 * SECOND);
    assert_eq!(ack.status, AckStatus::RejectedStaleEpoch);
}

#[test]
fn a_stale_base_rejects_the_whole_batch() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    harness.commit(vec![gauge(&key, 50.0, SECOND)], SECOND);
    let mut batch = harness.batch(vec![gauge(&key, 70.0, 2 * SECOND)]);
    batch.state_base_revision = 0;
    let before = harness.snapshots.latest();
    let ack = harness.commit_batch(batch, 2 * SECOND);
    assert_eq!(ack.status, AckStatus::RejectedStaleBase);
    assert!(Arc::ptr_eq(&before, &harness.snapshots.latest()));

    // Guard and batch disagreeing about the base is stale as well.
    let batch = harness.batch(vec![gauge(&key, 70.0, 2 * SECOND)]);
    let mut guard = guard_for(&batch);
    guard.state_base_revision += 5;
    let ack = harness.writer.commit_collection(batch, &guard, 2 * SECOND);
    assert_eq!(ack.status, AckStatus::RejectedStaleBase);

    // The collector's base only advances on a commit.
    let ack = harness.commit(vec![gauge(&key, 70.0, 2 * SECOND)], 2 * SECOND);
    assert_eq!(ack.state_revision, 2);
}

#[test]
fn a_batch_sent_again_answers_its_first_ack() {
    let mut harness = Harness::new();
    let batch = harness.batch(vec![gauge(&temperature_key("gpu:0"), 50.0, SECOND)]);
    let original = harness.commit_batch(batch.clone(), SECOND);
    assert_eq!(original.status, AckStatus::Committed);
    let duplicate = harness.commit_batch(batch, 2 * SECOND);
    assert_eq!(duplicate.status, AckStatus::Duplicate);
    assert!(duplicate.status.is_committed());
    assert_eq!(duplicate.committed_revision, original.committed_revision);
    assert_eq!(duplicate.state_revision, original.state_revision);
    assert_eq!(harness.snapshots.latest().revision, 1);
    assert_eq!(harness.snapshots.counters().duplicate_batches_total, 1);
}

#[test]
fn a_batch_id_with_other_content_is_a_conflict() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    let batch = harness.batch(vec![gauge(&key, 50.0, SECOND)]);
    let mut altered = batch.clone();
    altered.canonical[0].value = Some(Scalar::from_f64(51.0).unwrap());
    harness.commit_batch(batch, SECOND);
    let ack = harness.commit_batch(altered, 2 * SECOND);
    assert_eq!(ack.status, AckStatus::Conflict);
    assert!(!ack.status.is_committed());
    let snapshot = harness.snapshots.latest();
    assert_eq!(
        snapshot.sample(&key).unwrap().sample.value,
        Some(Scalar::from_f64(50.0).unwrap())
    );
}

#[test]
fn one_bad_value_rejects_the_whole_batch() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    let good = gauge(&key, 50.0, SECOND);

    let mut simulated = gauge(&temperature_key("gpu:1"), 40.0, SECOND);
    simulated.sample_kind = SampleKind::Simulated;
    simulated.eligible_for_history = false;
    let mut wrong_unit = gauge(&temperature_key("gpu:2"), 40.0, SECOND);
    wrong_unit.unit = CanonicalUnit::Watts;
    let unknown = metric_key("gpu:3", "gpu.no_such_metric", "gpu");
    let mut invalid = gauge(&temperature_key("gpu:4"), 40.0, SECOND);
    invalid.policy_revision = 0;
    for (bad, expected) in [
        (simulated, "namespace"),
        (wrong_unit, "unit"),
        (gauge(&unknown, 1.0, SECOND), "unknown metric"),
        (invalid, "policy_revision"),
        (gauge(&key, 51.0, SECOND), "twice"),
    ] {
        let ack = harness.commit(vec![good.clone(), bad], SECOND);
        assert_eq!(ack.status, AckStatus::RejectedInvalid, "{expected}");
        let reason = ack.reason.unwrap();
        assert!(reason.contains(expected), "{expected}: {reason}");
    }
    assert_eq!(harness.snapshots.latest().revision, 0);
    let ack = harness.commit(vec![good], SECOND);
    assert_eq!(ack.status, AckStatus::Committed);
}

#[test]
fn a_replay_takes_replayed_values_only() {
    let ledger = ByteLedger::for_memory_limit_mib(256);
    let mut harness = Harness::build(ledger, Namespace::Replay);
    let live = gauge(&temperature_key("gpu:0"), 50.0, SECOND);
    let replayed = CanonicalValue {
        sample_kind: SampleKind::Replay,
        eligible_for_history: false,
        ..live.clone()
    };
    let ack = harness.commit(vec![live], SECOND);
    assert_eq!(ack.status, AckStatus::RejectedInvalid);
    let ack = harness.commit(vec![replayed], SECOND);
    assert_eq!(ack.status, AckStatus::Committed);
}

#[test]
fn a_batch_past_the_budget_leaves_no_partial_state() {
    let ledger = ByteLedger::new(PartitionLimits::for_memory_limit_mib(1));
    let mut harness = Harness::build(ledger.clone(), Namespace::Live);
    let before = ledger.used(Partition::HotState);
    let ack = harness.commit(wide(400, 40.0, SECOND), SECOND);
    assert_eq!(ack.status, AckStatus::RejectedCapacity);
    assert!(ack.reason.unwrap().contains("hot_state"));
    assert_eq!(harness.snapshots.latest().revision, 0);
    assert_eq!(ledger.used(Partition::HotState), before);
    let small = harness.commit(wide(1, 40.0, SECOND), SECOND);
    assert_eq!(small.status, AckStatus::Committed);
}

#[test]
fn a_key_belongs_to_one_collector() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    harness.commit(vec![gauge(&key, 50.0, SECOND)], SECOND);
    let mut batch = harness.batch(vec![gauge(&key, 50.0, 2 * SECOND)]);
    batch.collector_id = CollectorId::new("gpu").unwrap();
    batch.state_base_revision = 0;
    let ack = harness.commit_batch(batch, 2 * SECOND);
    assert_eq!(ack.status, AckStatus::RejectedInvalid);
    assert!(ack.reason.unwrap().contains("owned by collector network"));
}

#[test]
fn a_batch_without_a_process_table_keeps_the_one_before() {
    let mut harness = Harness::new();
    let mut batch = harness.batch(vec![]);
    batch.process_table = Some(ProcessTable {
        cycle_id: 9,
        ..ProcessTable::default()
    });
    let ack = harness.commit_batch(batch, SECOND);
    assert_eq!(ack.status, AckStatus::Committed);
    assert_eq!(harness.snapshots.latest().process_table.cycle_id, 9);
    harness.commit(vec![], 2 * SECOND);
    assert_eq!(harness.snapshots.latest().process_table.cycle_id, 9);
}

#[test]
fn a_missing_value_never_refreshes_the_last_good_one() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    harness.commit(vec![gauge(&key, 61.0, SECOND)], SECOND);
    harness.commit(vec![conflict(&key, 2 * SECOND)], 2 * SECOND);
    let snapshot = harness.snapshots.latest();
    let entry = snapshot.sample(&key).unwrap();
    assert!(entry.sample.value.is_none());
    let last_good = entry.last_good.as_ref().unwrap();
    assert_eq!(last_good.value.to_f64_lossy(), 61.0);
    assert_eq!(last_good.sample_boot_ns, SECOND);
}

#[test]
fn the_budget_shows_the_state_and_not_the_readings_it_came_from() {
    let mut harness = Harness::new();
    let key = temperature_key("gpu:0");
    let observation = ObservationBuilder::new(key.clone(), "nvml", "nvml:0:temp")
        .unit("degC")
        .f64(50.0)
        .read_at(SECOND)
        .build();
    let raw = IngressBatch::new(batch_of("nvml", "fast", 1, vec![observation]), None);
    let mut batch = harness.batch(vec![gauge(&key, 50.0, SECOND)]);
    batch.inputs = vec![Arc::new(raw)];
    harness.commit_batch(batch, SECOND);
    let ledger = harness.snapshots.latest().health.ledger.clone().unwrap();
    let used = |wanted: Partition| {
        ledger
            .partitions
            .iter()
            .find(|usage| usage.partition == wanted)
            .map_or(0, |usage| usage.used)
    };
    assert!(used(Partition::HotState) > 0);
    assert!(used(Partition::Catalog) > 0);
    assert_eq!(used(Partition::Ingress), 0);
}

#[test]
fn a_snapshot_is_accounted_for_as_long_as_somebody_holds_it() {
    let mut harness = Harness::new();
    harness.commit(wide(100, 50.0, SECOND), SECOND);
    harness.writer.maintain(SECOND);
    let single = harness.ledger.used(Partition::HotState);
    let held = harness.snapshots.latest();
    for second in 2..=21u64 {
        let value = 50.0 + second.to_f64_lossy();
        harness.commit(wide(100, value, second * SECOND), second * SECOND);
    }
    harness.writer.maintain(22 * SECOND);
    let with_reader = harness.ledger.used(Partition::HotState);
    assert_eq!(held.revision, 1);
    assert!(with_reader > single, "the held revision is accounted");
    drop(held);
    harness.writer.maintain(23 * SECOND);
    let released = harness.ledger.used(Partition::HotState);
    assert!(released < with_reader);
    assert!(
        released <= single + single / 2,
        "only the latest snapshot remains: {released} vs {single}"
    );
}

#[test]
fn processes_that_left_and_orphan_explanations_leave_the_snapshot() {
    let mut harness = Harness::new();
    let process_key = metric_key("process:ns:42:100", ids::PROCESS_RSS, "process");
    let gpu_key = temperature_key("gpu:0");
    let orphan_key = temperature_key("gpu:7");
    let mut batch = harness.batch(vec![
        gauge(&process_key, 12.0, SECOND),
        gauge(&gpu_key, 50.0, SECOND),
    ]);
    batch.explanations = vec![Explanation {
        key: orphan_key.clone(),
        policy_revision: 1,
        selection_state: SelectionState::Unavailable,
        selected_source: None,
        pinned_source: None,
        candidates: Vec::new(),
        conflict_spread: None,
        tolerance: None,
        switch: None,
        reason_codes: vec!["no_candidate".to_owned()],
    }];
    harness.commit_batch(batch, SECOND);
    let snapshot = harness.snapshots.latest();
    assert!(snapshot.explanation(&orphan_key).is_some());
    harness.writer.maintain(10 * SECOND);
    let snapshot = harness.snapshots.latest();
    assert!(snapshot.explanation(&orphan_key).is_none());
    assert!(snapshot.sample(&process_key).is_some());
    harness.writer.maintain(400 * SECOND);
    let snapshot = harness.snapshots.latest();
    assert!(snapshot.sample(&process_key).is_none(), "the process left");
    assert!(snapshot.sample(&gpu_key).is_some(), "the GPU stays");
}
