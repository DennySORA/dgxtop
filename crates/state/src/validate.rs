//! Commit validation. Everything here runs before any state is touched, so a
//! rejected batch leaves no trace.

use std::collections::{BTreeMap, BTreeSet};

use dgxtop_core::canonical::{
    AckStatus, CollectionBatch, CollectionLimits, CommitGuard, MAX_CANDIDATE_IDS,
};
use dgxtop_core::identity::{CollectorId, MetricKey};
use dgxtop_core::metric::{METRIC_CATALOG, MetricDescriptor};
use dgxtop_core::quality::Namespace;

/// Most canonical values, explanations or counter intervals in one batch.
pub(crate) const MAX_BATCH_ITEMS: usize = 16_384;

/// Why a batch was not committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rejection {
    pub status: AckStatus,
    pub reason: String,
}

impl Rejection {
    pub(crate) fn invalid(reason: impl Into<String>) -> Self {
        Self {
            status: AckStatus::RejectedInvalid,
            reason: reason.into(),
        }
    }

    fn stale_epoch(reason: impl Into<String>) -> Self {
        Self {
            status: AckStatus::RejectedStaleEpoch,
            reason: reason.into(),
        }
    }

    fn stale_base(reason: impl Into<String>) -> Self {
        Self {
            status: AckStatus::RejectedStaleBase,
            reason: reason.into(),
        }
    }

    pub(crate) fn capacity(reason: impl Into<String>) -> Self {
        Self {
            status: AckStatus::RejectedCapacity,
            reason: reason.into(),
        }
    }

    pub(crate) fn conflict(reason: impl Into<String>) -> Self {
        Self {
            status: AckStatus::Conflict,
            reason: reason.into(),
        }
    }
}

/// O(log n) lookup into the compile-time metric catalog.
pub(crate) struct DescriptorIndex {
    by_id: BTreeMap<&'static str, &'static MetricDescriptor>,
}

impl DescriptorIndex {
    pub(crate) fn new() -> Self {
        Self {
            by_id: METRIC_CATALOG
                .iter()
                .map(|entry| (entry.id, entry))
                .collect(),
        }
    }

    pub(crate) fn get(&self, metric_id: &str) -> Option<&'static MetricDescriptor> {
        self.by_id.get(metric_id).copied()
    }
}

/// Epochs the store has seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct EpochState {
    /// Highest epoch of a committed batch; older epochs are stale.
    pub highest_committed: Option<u64>,
}

/// Epoch and base checks of the commit handshake.
pub(crate) fn check_guard(
    batch: &CollectionBatch,
    guard: &CommitGuard,
    epochs: &EpochState,
    committed_state_revision: u64,
) -> Result<(), Rejection> {
    if guard.collector_id != batch.collector_id {
        return Err(Rejection::invalid(format!(
            "guard collector {} does not match batch collector {}",
            guard.collector_id, batch.collector_id
        )));
    }
    if batch.epoch != guard.expected_epoch {
        return Err(Rejection::stale_epoch(format!(
            "batch epoch {} differs from expected epoch {}",
            batch.epoch, guard.expected_epoch
        )));
    }
    if let Some(highest) = epochs.highest_committed
        && batch.epoch < highest
    {
        return Err(Rejection::stale_epoch(format!(
            "batch epoch {} is older than committed epoch {highest}",
            batch.epoch
        )));
    }
    if guard.state_base_revision != batch.state_base_revision {
        return Err(Rejection::stale_base(format!(
            "guard base {} differs from batch base {}",
            guard.state_base_revision, batch.state_base_revision
        )));
    }
    if batch.state_base_revision != committed_state_revision {
        return Err(Rejection::stale_base(format!(
            "batch base {} but committed state revision of {} is {committed_state_revision}",
            batch.state_base_revision, batch.collector_id
        )));
    }
    if batch.state_base_revision == u64::MAX {
        return Err(Rejection::invalid("state revision exhausted"));
    }
    Ok(())
}

/// Content rules a batch must satisfy.
pub(crate) struct ContentRules<'a> {
    pub namespace: Namespace,
    pub descriptors: &'a DescriptorIndex,
    pub key_owners: &'a BTreeMap<MetricKey, CollectorId>,
    pub limits: CollectionLimits,
}

fn check_bounds(batch: &CollectionBatch) -> Result<(), Rejection> {
    let sizes = [
        ("canonical values", batch.canonical.len()),
        ("explanations", batch.explanations.len()),
    ];
    for (name, size) in sizes {
        if size > MAX_BATCH_ITEMS {
            return Err(Rejection::invalid(format!(
                "{size} {name} exceed the batch limit of {MAX_BATCH_ITEMS}"
            )));
        }
    }
    Ok(())
}

/// Returns the keys no collector owns yet.
fn check_values(
    batch: &CollectionBatch,
    rules: &ContentRules<'_>,
) -> Result<Vec<MetricKey>, Rejection> {
    let mut seen = BTreeSet::new();
    let mut new_keys = Vec::new();
    for value in &batch.canonical {
        let selector = value.key.series_selector();
        value
            .validate()
            .map_err(|error| Rejection::invalid(format!("{selector}: {error}")))?;
        if value.sample_kind.namespace() != rules.namespace {
            return Err(Rejection::invalid(format!(
                "{selector}: {:?} value does not belong to the {:?} namespace",
                value.sample_kind, rules.namespace
            )));
        }
        let descriptor = rules
            .descriptors
            .get(value.key.metric_id.as_str())
            .ok_or_else(|| Rejection::invalid(format!("{selector}: unknown metric id")))?;
        if value.unit != descriptor.unit {
            return Err(Rejection::invalid(format!(
                "{selector}: unit {} does not match catalog unit {}",
                value.unit, descriptor.unit
            )));
        }
        if !seen.insert(&value.key) {
            return Err(Rejection::invalid(format!(
                "{selector}: key appears twice in the batch"
            )));
        }
        match rules.key_owners.get(&value.key) {
            Some(owner) if *owner != batch.collector_id => {
                return Err(Rejection::invalid(format!(
                    "{selector}: key is owned by collector {owner}"
                )));
            }
            Some(_) => {}
            None => new_keys.push(value.key.clone()),
        }
    }
    Ok(new_keys)
}

fn check_explanations(batch: &CollectionBatch, rules: &ContentRules<'_>) -> Result<(), Rejection> {
    for explanation in &batch.explanations {
        let selector = explanation.key.series_selector();
        if rules
            .descriptors
            .get(explanation.key.metric_id.as_str())
            .is_none()
        {
            return Err(Rejection::invalid(format!(
                "{selector}: explanation for unknown metric id"
            )));
        }
        if explanation.candidates.len() > MAX_CANDIDATE_IDS {
            return Err(Rejection::invalid(format!(
                "{selector}: too many candidates in explanation"
            )));
        }
    }
    Ok(())
}

fn as_len(limit: u32) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

fn check_process_table(batch: &CollectionBatch, rules: &ContentRules<'_>) -> Result<(), Rejection> {
    let Some(table) = &batch.process_table else {
        return Ok(());
    };
    if table.rows.len() > as_len(rules.limits.max_processes) {
        return Err(Rejection::invalid(format!(
            "process table has {} rows (limit {})",
            table.rows.len(),
            rules.limits.max_processes
        )));
    }
    let links: usize = table.rows.iter().map(|row| row.gpu.len()).sum();
    if links > as_len(rules.limits.max_process_gpu_links) {
        return Err(Rejection::invalid(format!(
            "process table has {links} GPU links (limit {})",
            rules.limits.max_process_gpu_links
        )));
    }
    Ok(())
}

/// Validates every value, explanation and the process table; returns the
/// keys no collector owns yet.
pub(crate) fn check_contents(
    batch: &CollectionBatch,
    rules: &ContentRules<'_>,
) -> Result<Vec<MetricKey>, Rejection> {
    check_bounds(batch)?;
    let new_keys = check_values(batch, rules)?;
    check_explanations(batch, rules)?;
    check_process_table(batch, rules)?;
    Ok(new_keys)
}
