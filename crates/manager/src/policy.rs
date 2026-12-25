//! `QualityPolicyService`: the versioned policy handed to collectors
//! (`PolicySnapshot`).
//!
//! The snapshot combines the effective period of every scheduled read group
//! (`naming::period_key`) plus the discovery period of every adapter
//! (`naming::static_period_key`, used for static metadata sources) and the
//! namespace accepted into canonical state.
//! The revision only moves when the content changes, so collectors and the
//! store see a new `policy_revision` exactly when arbitration inputs differ.

use std::collections::BTreeMap;
use std::sync::Arc;

use dgxtop_core::canonical::PolicySnapshot;
use dgxtop_core::quality::Namespace;

#[derive(Debug)]
pub(crate) struct QualityPolicyService {
    current: Arc<PolicySnapshot>,
}

impl QualityPolicyService {
    pub(crate) fn new(periods: BTreeMap<String, u32>, namespace: Namespace) -> Self {
        Self {
            current: Arc::new(PolicySnapshot {
                revision: 1,
                effective_periods_ms: periods,
                namespace,
            }),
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
        self.current = Arc::new(PolicySnapshot {
            revision: self.current.revision.saturating_add(1),
            effective_periods_ms: periods,
            namespace: self.current.namespace,
        });
        true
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
