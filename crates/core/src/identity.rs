//! Who and what a value is about: the host and its boot, the parts of it
//! values are read of, one series of values, and one process.
//!
//! None of them is a row number or a place in a list, so nothing changes its
//! meaning when something else comes or goes.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::metric::Metric;

macro_rules! text_id {
    ($($(#[$meta:meta])* $name:ident;)+) => {
        $(
            $(#[$meta])*
            ///
            /// Cloning it shares the text.
            #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
            #[serde(transparent)]
            pub struct $name(Arc<str>);

            impl $name {
                #[must_use]
                pub fn as_str(&self) -> &str {
                    &self.0
                }
            }

            impl From<&str> for $name {
                fn from(text: &str) -> Self {
                    Self(Arc::from(text))
                }
            }

            impl From<String> for $name {
                fn from(text: String) -> Self {
                    Self(Arc::from(text))
                }
            }

            impl fmt::Debug for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    fmt::Debug::fmt(self.as_str(), formatter)
                }
            }

            impl fmt::Display for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str(self.as_str())
                }
            }
        )+
    };
}

text_id! {
    /// The host: a hash of its machine id.
    HostId;
    /// One boot of the host (`/proc/sys/kernel/random/boot_id`).
    BootId;
    /// The PID namespace dgxtop sees processes in, `pid:[4026531836]`.
    PidNamespace;
    /// A part of the host values are read of, `gpu:GPU-<uuid>` or
    /// `cpu.package.0` ([`crate::entity`] spells them).
    EntityId;
    /// What of the entity a value is about, `package:0` or `cluster:0p`.
    Scope;
    /// Where a value is read, `adapter:device:channel`.
    SourceId;
}

/// One series of values: a metric of one scope of one entity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Series {
    pub metric: Metric,
    pub entity: EntityId,
    pub scope: Scope,
}

impl Series {
    #[must_use]
    pub fn new(metric: Metric, entity: impl Into<EntityId>, scope: impl Into<Scope>) -> Self {
        Self {
            metric,
            entity: entity.into(),
            scope: scope.into(),
        }
    }

    /// The same entity and scope of another metric.
    #[must_use]
    pub fn of(&self, metric: Metric) -> Self {
        Self {
            metric,
            entity: self.entity.clone(),
            scope: self.scope.clone(),
        }
    }
}

/// A process id must be a positive 32-bit number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("a pid is within 1..=2147483647")]
pub struct NoPid;

/// The id of a process, never zero and never a process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct Pid(i32);

impl Pid {
    /// # Errors
    ///
    /// Returns `NoPid` for zero, a negative number or one past `i32::MAX`.
    pub fn new(value: i64) -> Result<Self, NoPid> {
        i32::try_from(value)
            .ok()
            .filter(|pid| *pid > 0)
            .map(Self)
            .ok_or(NoPid)
    }

    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }
}

impl TryFrom<i64> for Pid {
    type Error = NoPid;
    fn try_from(value: i64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Pid> for i64 {
    fn from(value: Pid) -> Self {
        Self::from(value.0)
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// One process. The kernel hands a PID out again, so what tells two apart
/// is the PID with the time it started, in one boot and one PID namespace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessKey {
    pub host_id: HostId,
    pub boot_id: BootId,
    pub pid_namespace: PidNamespace,
    pub pid: Pid,
    #[serde(with = "crate::wire::u64_decimal")]
    pub start_time_ticks: u64,
}

impl ProcessKey {
    /// What tells this process from a later one with its PID, in one line.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "pid {} · start {} · ns {}",
            self.pid, self.start_time_ticks, self.pid_namespace
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pid_is_a_positive_number_of_32_bits() {
        for wrong in [0, -1, i64::from(i32::MAX) + 1] {
            assert_eq!(Pid::new(wrong), Err(NoPid));
        }
        assert_eq!(Pid::new(i64::from(i32::MAX)).unwrap().get(), i32::MAX);
        assert_eq!(Pid::new(1).unwrap().get(), 1);
    }

    /// The history files hold keys in this form.
    #[test]
    fn a_process_key_reads_back_from_its_json() {
        let process = ProcessKey {
            host_id: "h".into(),
            boot_id: "b".into(),
            pid_namespace: "pid:[4026531836]".into(),
            pid: Pid::new(7).unwrap(),
            start_time_ticks: u64::MAX,
        };
        let json = serde_json::to_value(&process).unwrap();
        assert_eq!(json["host_id"], "h");
        assert_eq!(json["pid_namespace"], "pid:[4026531836]");
        assert_eq!(json["pid"], 7);
        assert_eq!(json["start_time_ticks"], "18446744073709551615");
        assert_eq!(serde_json::from_value::<ProcessKey>(json).unwrap(), process);
        let without_pid = serde_json::json!({
            "host_id": "h", "boot_id": "b", "pid_namespace": "n", "pid": 0, "start_time_ticks": "1"
        });
        assert!(serde_json::from_value::<ProcessKey>(without_pid).is_err());
    }
}
