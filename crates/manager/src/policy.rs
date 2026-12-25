//! `QualityPolicyService`: the versioned arbitration policy handed to
//! collectors (`PolicySnapshot`).
//!
//! The snapshot combines the tolerances below, the effective period of every
//! scheduled read group (`naming::period_key`) plus the discovery period of
//! every adapter (`naming::static_period_key`, used for static metadata
//! sources) and the namespace accepted into canonical state.
//! The revision only moves when the content changes, so collectors and the
//! store see a new `policy_revision` exactly when arbitration inputs differ.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dgxtop_core::canonical::PolicySnapshot;
use dgxtop_core::quality::Namespace;
use dgxtop_core::sampling::STALE_FACTOR;

/// Readings a better source has to give in a row before it is taken.
const SWITCH_SUCCESSES: u32 = 3;
/// How long a source is kept at least.
const SWITCH_MIN_HOLD_MS: u32 = 5000;
/// Two temperatures of the same thing further apart than this contradict
/// each other, in degrees Celsius.
const TEMPERATURE_DISAGREEMENT_DEG_C: f64 = 8.0;
/// The same for other gauges, in percent of their magnitude.
const RELATIVE_TOLERANCE_PERCENT: f64 = 10.0;
/// Readings this close in time are of the same moment.
const ALIGNMENT_TOLERANCE_MS: u32 = 250;

#[derive(Debug)]
pub(crate) struct QualityPolicyService {
    current: Arc<PolicySnapshot>,
}

impl QualityPolicyService {
    pub(crate) fn new(periods: BTreeMap<String, u32>, namespace: Namespace) -> Self {
        Self {
            current: Arc::new(build(periods, namespace, 1)),
        }
    }

    pub(crate) fn snapshot(&self) -> Arc<PolicySnapshot> {
        Arc::clone(&self.current)
    }

    #[cfg(test)]
    pub(crate) fn revision(&self) -> u32 {
        self.current.revision
    }

    /// Takes over the periods in force; whether that made a new revision.
    pub(crate) fn update(&mut self, periods: BTreeMap<String, u32>) -> bool {
        if periods == self.current.effective_periods_ms {
            return false;
        }
        let revision = self.current.revision.saturating_add(1);
        self.current = Arc::new(build(periods, self.current.namespace, revision));
        true
    }
}

const fn build(
    periods: BTreeMap<String, u32>,
    namespace: Namespace,
    revision: u32,
) -> PolicySnapshot {
    PolicySnapshot {
        revision,
        switch_successes: SWITCH_SUCCESSES,
        switch_min_hold_ms: SWITCH_MIN_HOLD_MS,
        temperature_disagreement_deg_c: TEMPERATURE_DISAGREEMENT_DEG_C,
        relative_tolerance_percent: RELATIVE_TOLERANCE_PERCENT,
        alignment_tolerance_ms: ALIGNMENT_TOLERANCE_MS,
        excluded_sources: BTreeSet::new(),
        pinned_sources: BTreeMap::new(),
        stale_factor: STALE_FACTOR,
        effective_periods_ms: periods,
        namespace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn periods(fast: u32) -> BTreeMap<String, u32> {
        BTreeMap::from([
            ("procfs/cpu".to_owned(), fast),
            ("procfs/discovery".to_owned(), 10_000),
        ])
    }

    #[test]
    fn revision_moves_only_on_content_change() {
        let mut policy = QualityPolicyService::new(periods(1000), Namespace::Live);
        assert!(!policy.update(periods(1000)));
        assert_eq!(policy.revision(), 1);
        // The overload multiplier changes the effective periods.
        assert!(policy.update(periods(2000)));
        assert_eq!(policy.revision(), 2);
        assert_eq!(policy.snapshot().namespace, Namespace::Live);
        assert_eq!(
            policy.snapshot().effective_periods_ms.get("procfs/cpu"),
            Some(&2000)
        );
    }
}
