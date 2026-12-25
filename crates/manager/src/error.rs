//! Why no Manager could be made.

use thiserror::Error;

/// Failures of [`crate::Manager::new`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ManagerError {
    /// The composition root handed over an inconsistent setup or port set.
    #[error("invalid manager setup: {0}")]
    InvalidSetup(String),
}
