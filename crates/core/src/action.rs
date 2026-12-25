//! Ending a process from the process table: the signals, the rules a
//! signal obeys and what became of it. Beside them, how well a store on
//! disk is kept.
//!
//! The rules are checked where the signal is sent, right before it. The one
//! that holds for every process ([`Stopping`]) is also asked before the
//! question is, so nobody answers a question whose answer changes nothing.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::identity::{BootId, HostId, PidNamespace, ProcessKey};

/// Signals the product may send. Nothing else is representable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Signal {
    #[serde(rename = "SIGTERM")]
    Sigterm,
    #[serde(rename = "SIGKILL")]
    Sigkill,
}

impl Signal {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sigterm => "SIGTERM",
            Self::Sigkill => "SIGKILL",
        }
    }
}

/// How far the user may go to end a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stopping {
    /// Not at all: this dgxtop only reads.
    Never,
    /// Ask it to end (SIGTERM).
    Ask,
    /// Or end it at once (SIGKILL).
    Force,
}

impl Stopping {
    /// Why no process at all may be sent `signal`, if none may.
    #[must_use]
    pub const fn refusal(self, signal: Signal) -> Option<Refusal> {
        match (self, signal) {
            (Self::Never, _) => Some(Refusal::ReadOnly),
            (Self::Ask, Signal::Sigkill) => Some(Refusal::ForceNotAllowed),
            (Self::Ask, Signal::Sigterm) | (Self::Force, _) => None,
        }
    }
}

/// Who sends a signal: this dgxtop, on this host, for one user or for all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub host_id: HostId,
    pub boot_id: BootId,
    pub pid_namespace: PidNamespace,
    /// dgxtop's own PID: it and its children are never a target.
    pub pid: i32,
    /// The user whose processes alone may be signaled ([`acting_uid`]).
    pub uid: Option<u32>,
    /// Every user's processes may be signaled, those in containers
    /// included (`--any-user`): the kernel decides alone.
    pub any_user: bool,
}

/// The user a process running as `euid` acts for: itself, or in a root
/// session started with sudo the user who ran it (`sudo_uid`). Root by
/// itself acts for nobody.
#[must_use]
pub fn acting_uid(euid: u32, sudo_uid: Option<u32>) -> Option<u32> {
    const ROOT: u32 = 0;
    if euid == ROOT {
        sudo_uid.filter(|uid| *uid != ROOT)
    } else {
        Some(euid)
    }
}

/// One process to end, as the user answered for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopRequest {
    pub target: ProcessKey,
    pub signal: Signal,
    pub stopping: Stopping,
    pub actor: Actor,
}

/// What became of a [`StopRequest`]: one `Sent` or `Refused`, and after a
/// `Sent` how the wait for the exit ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOutcome {
    /// The signal left; the process may still be running.
    Sent,
    Exited,
    /// It did not exit while it was watched.
    StillRunning,
    /// Nothing was sent.
    Refused(Refusal),
}

/// A step of the stop of `target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopReport {
    pub target: ProcessKey,
    pub signal: Signal,
    pub outcome: StopOutcome,
}

/// Why no signal was sent, in the words the user reads.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    #[error("read-only: no process may be ended")]
    ReadOnly,
    #[error("the settings allow SIGTERM only")]
    ForceNotAllowed,
    #[error("root sessions may not send process signals unless started with sudo by a user")]
    RootSession,
    #[error("target belongs to another host or boot")]
    OtherHost,
    #[error("target is in another pid namespace")]
    OtherNamespace,
    #[error("PID 1 is protected")]
    Init,
    #[error("protected target (dgxtop itself or one of its child processes)")]
    Dgxtop,
    #[error("target belongs to another user")]
    OtherUser,
    #[error("process already exited")]
    Exited,
    /// The PID was given to a new process since the row was drawn.
    #[error("the process identity changed; not sent")]
    IdentityChanged,
    #[error("the kernel refused the signal; not sent")]
    Denied,
    #[error("pidfd is not supported by this kernel")]
    PidfdUnsupported,
    #[error("signal failed with errno {0}; not sent")]
    Errno(i32),
    #[error("cannot read {0} of the process; not sent")]
    Unreadable(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_refuse_before_anything_is_asked() {
        use Refusal::{ForceNotAllowed, ReadOnly};
        for (stopping, term, kill) in [
            (Stopping::Never, Some(ReadOnly), Some(ReadOnly)),
            (Stopping::Ask, None, Some(ForceNotAllowed)),
            (Stopping::Force, None, None),
        ] {
            assert_eq!(stopping.refusal(Signal::Sigterm), term);
            assert_eq!(stopping.refusal(Signal::Sigkill), kill);
        }
    }

    /// Under sudo the user who ran it acts; root by itself, or through a
    /// sudo root ran, acts for nobody.
    #[test]
    fn root_acts_only_for_the_user_who_ran_sudo() {
        assert_eq!(acting_uid(1000, None), Some(1000));
        assert_eq!(acting_uid(1000, Some(1001)), Some(1000));
        assert_eq!(acting_uid(0, Some(1000)), Some(1000));
        assert_eq!(acting_uid(0, Some(0)), None);
        assert_eq!(acting_uid(0, None), None);
    }
}
