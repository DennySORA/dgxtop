//! What the state actor does with one [`StateJob`]: the composition root's
//! only translation from the Manager's state jobs to the live state's
//! writer, shared by the monitor and the integration rigs.

use dgxtop_core::canonical::StoreAck;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::{StateJob, StoreWriter};
use dgxtop_state::StateWriter;

/// Applies `job` to the live state; a commit answers with its ack.
pub fn run_state_job(
    writer: &mut StateWriter,
    job: StateJob,
    clock: &dyn TimeProvider,
) -> Option<StoreAck> {
    match job {
        StateJob::Commit { batch, guard } => {
            Some(writer.commit_collection(*batch, &guard, clock.now_boot_ns()))
        }
        StateJob::Gap(gap) => {
            writer.record_gap(gap);
            None
        }
        StateJob::Maintain => {
            writer.maintain(clock.now_boot_ns());
            None
        }
        StateJob::SetInterval(interval_ms) => {
            writer.set_interval(interval_ms);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::budget::ByteLedger;
    use dgxtop_core::canonical::{CanonicalValue, CollectionBatch, CollectorState, CommitGuard};
    use dgxtop_core::identity::CollectorId;
    use dgxtop_core::metric::{CanonicalUnit, Scalar, ids};
    use dgxtop_core::ports::SnapshotReader;
    use dgxtop_core::quality::{Freshness, Namespace, Quality, SampleKind, SelectionState};
    use dgxtop_core::sampling::stale_deadline;
    use dgxtop_core::testing::{FakeClock, metric_key, source_id};
    use dgxtop_state::LiveState;
    use uuid::Uuid;

    use super::*;

    const SECOND: u64 = 1_000_000_000;

    fn temperature_commit(at: u64) -> StateJob {
        let collector = CollectorId::new("gpu").unwrap();
        let value = CanonicalValue {
            key: metric_key("gpu:0", ids::GPU_TEMPERATURE, "gpu"),
            cycle_id: 1,
            source_id: Some(source_id("nvml:0:temp")),
            source_generation: Some(1),
            unit: CanonicalUnit::DegC,
            value: Some(Scalar::from_f64(50.0).unwrap()),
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
        };
        let batch = CollectionBatch {
            batch_id: Uuid::new_v4(),
            collector_id: collector.clone(),
            cycle_id: 1,
            epoch: 1,
            catalog_revision: 1,
            policy_revision: 1,
            state_base_revision: 0,
            canonical: vec![value],
            explanations: Vec::new(),
            inputs: Vec::new(),
            process_table: None,
            next_state: CollectorState::default(),
            failures: Vec::new(),
        };
        StateJob::Commit {
            batch: Box::new(batch),
            guard: CommitGuard {
                expected_epoch: 1,
                collector_id: collector,
                state_base_revision: 0,
            },
        }
    }

    /// Another interval reaches the time the state's readings hold for,
    /// through the job the Manager sends.
    #[test]
    fn another_interval_retimes_the_state() {
        let ledger = ByteLedger::for_memory_limit_mib(64);
        let (mut writer, snapshots) = LiveState::new(1_000, ledger, Namespace::Live).into_parts();
        let clock = FakeClock::new(10 * SECOND);
        let slower = StateJob::SetInterval(5_000);
        assert!(run_state_job(&mut writer, slower, clock.as_ref()).is_none());
        let commit = temperature_commit(9 * SECOND);
        let ack = run_state_job(&mut writer, commit, clock.as_ref()).unwrap();
        assert!(ack.status.is_committed());

        let snapshot = snapshots.latest();
        let deadlines: Vec<Option<u64>> = snapshot
            .domains
            .values()
            .flat_map(|domain| domain.samples.values())
            .map(|entry| entry.stale_after_boot_ns)
            .collect();
        assert_eq!(deadlines, vec![Some(stale_deadline(9 * SECOND, 5_000))]);
    }
}
