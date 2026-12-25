//! What a reader and its child say to each other: one line of JSON each way.
//!
//! Both ends are the same program, so nothing is versioned and nothing is
//! checked twice.

use std::sync::Arc;

use dgxtop_core::observation::{CatalogDelta, ObservationBatch};
use dgxtop_core::ports::{AdapterFailure, AdapterJob, IngressBatch};
use serde::{Deserialize, Serialize};

/// A question or an answer with its number: an answer the reader no longer
/// waits for carries an older number than the question that is open.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Numbered<T> {
    pub(super) number: u64,
    pub(super) what: T,
}

/// What a source answered.
#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Answer {
    Batch(ObservationBatch),
    Catalog(CatalogDelta),
    /// The adapter is of no use any more: why.
    Failed(String),
}

impl Answer {
    /// Whether this can be the answer to `job`.
    pub(super) const fn fits(&self, job: &AdapterJob) -> bool {
        matches!(
            (self, job),
            (Self::Batch(_), AdapterJob::Read(_))
                | (Self::Catalog(_), AdapterJob::Discover(_))
                | (Self::Failed(_), _)
        )
    }

    pub(super) fn into_batch(self) -> Result<Arc<IngressBatch>, AdapterFailure> {
        match self {
            Self::Batch(batch) => Ok(Arc::new(IngressBatch::new(batch, None))),
            _ => Err(AdapterFailure::Protocol),
        }
    }

    pub(super) fn into_catalog(self) -> Result<CatalogDelta, AdapterFailure> {
        match self {
            Self::Catalog(delta) => Ok(delta),
            _ => Err(AdapterFailure::Protocol),
        }
    }
}
