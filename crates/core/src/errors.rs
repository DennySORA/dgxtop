//! What went wrong below dgxtop: files, databases, drivers, the system.

use thiserror::Error;

use crate::text::sanitize_message;

/// `ENOSPC`, which has no words of its own in [`std::io::Error`]'s kinds that
/// tell it from a quota.
const NO_SPACE_LEFT: i32 = 28;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InfraError {
    #[error("io error during {operation}: {message}")]
    Io {
        operation: &'static str,
        message: String,
    },
    #[error("disk full during {operation}")]
    DiskFull { operation: &'static str },
    #[error("database error: {0}")]
    Database(String),
    #[error("resource unavailable: {0}")]
    Unavailable(String),
}

impl InfraError {
    /// An I/O error; a full disk is told as one.
    #[must_use]
    pub fn from_io(operation: &'static str, error: &std::io::Error) -> Self {
        if error.raw_os_error() == Some(NO_SPACE_LEFT) {
            return Self::DiskFull { operation };
        }
        Self::Io {
            operation,
            message: sanitize_message(&error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_told_as_one() {
        let full = std::io::Error::from_raw_os_error(NO_SPACE_LEFT);
        assert_eq!(
            InfraError::from_io("archive.write", &full).to_string(),
            "disk full during archive.write"
        );
        let other = std::io::Error::other("bad\u{1b}[31m driver");
        assert_eq!(
            InfraError::from_io("archive.write", &other).to_string(),
            "io error during archive.write: bad driver"
        );
    }
}
