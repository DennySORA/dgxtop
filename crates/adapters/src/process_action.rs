//! Ending one process: the only code that can signal a user's process.
//!
//! The pidfd is opened before anything is checked, and everything is
//! checked before the one signal goes to that descriptor, never to a PID.
//! The start time tells whether the PID still names the process the user
//! saw: it was that process's when the row was drawn, so if the start time
//! matches after the open, the descriptor holds the very same process.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use dgxtop_core::action::{Refusal, Signal, StopOutcome, StopRequest};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, pidfd_open, pidfd_send_signal};

const INIT_PID: i32 = 1;

/// Sends the signal of `request` if its rules allow it and its target is
/// still the process that was drawn, then waits up to `watch` for the exit.
///
/// `report` hears of the signal at once, and of the exit once it is known.
pub fn stop(request: &StopRequest, watch: Duration, mut report: impl FnMut(StopOutcome)) {
    match send(request) {
        Err(refusal) => report(StopOutcome::Refused(refusal)),
        Ok(pidfd) => {
            report(StopOutcome::Sent);
            report(if exits_within(pidfd.as_fd(), watch) {
                StopOutcome::Exited
            } else {
                StopOutcome::StillRunning
            });
        }
    }
}

/// Checks the target and signals it; the descriptor watches its exit.
fn send(request: &StopRequest) -> Result<OwnedFd, Refusal> {
    let StopRequest {
        target,
        signal,
        stopping,
        actor,
    } = request;
    if let Some(refusal) = stopping.refusal(*signal) {
        return Err(refusal);
    }
    if actor.uid.is_none() && !actor.any_user {
        return Err(Refusal::RootSession);
    }
    if target.host_id != actor.host_id || target.boot_id != actor.boot_id {
        return Err(Refusal::OtherHost);
    }
    if target.pid_namespace != actor.pid_namespace {
        return Err(Refusal::OtherNamespace);
    }
    let pid = target.pid.get();
    if pid == INIT_PID {
        return Err(Refusal::Init);
    }
    if pid == actor.pid {
        return Err(Refusal::Dgxtop);
    }
    let pidfd = open(pid)?;
    let stat = Stat::read(pid)?;
    if stat.start_time_ticks != target.start_time_ticks {
        return Err(Refusal::IdentityChanged);
    }
    if stat.parent_pid == actor.pid {
        return Err(Refusal::Dgxtop);
    }
    // A process that ended and waits for its parent still takes signals.
    if exits_within(pidfd.as_fd(), Duration::ZERO) {
        return Err(Refusal::Exited);
    }
    if !actor.any_user {
        let [real, effective] = uids(pid)?;
        if Some(real) != actor.uid || Some(effective) != actor.uid {
            return Err(Refusal::OtherUser);
        }
        // The PID is numbered in dgxtop's own namespace, so the descriptor
        // names the target wherever it lives; one in a namespace of its
        // own is a container's.
        if pid_namespace(pid)? != actor.pid_namespace.as_str() {
            return Err(Refusal::OtherNamespace);
        }
    }
    let signal = match signal {
        Signal::Sigterm => rustix::process::Signal::TERM,
        Signal::Sigkill => rustix::process::Signal::KILL,
    };
    match pidfd_send_signal(&pidfd, signal) {
        Ok(()) => Ok(pidfd),
        Err(Errno::SRCH) => Err(Refusal::Exited),
        Err(Errno::PERM) => Err(Refusal::Denied),
        Err(error) => Err(Refusal::Errno(error.raw_os_error())),
    }
}

fn open(pid: i32) -> Result<OwnedFd, Refusal> {
    // `ProcessKey` holds no PID below 1, which would name a process group.
    let pid = Pid::from_raw(pid).ok_or(Refusal::Exited)?;
    pidfd_open(pid, PidfdFlags::empty()).map_err(|error| match error {
        Errno::SRCH => Refusal::Exited,
        Errno::NOSYS | Errno::INVAL => Refusal::PidfdUnsupported,
        other => Refusal::Errno(other.raw_os_error()),
    })
}

/// Whether the process of `pidfd` ends within `watch`: the kernel makes the
/// descriptor readable the moment it does.
fn exits_within(pidfd: BorrowedFd<'_>, watch: Duration) -> bool {
    let deadline = Instant::now() + watch;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let timeout = PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX);
        match poll(&mut [PollFd::new(pidfd, PollFlags::POLLIN)], timeout) {
            Ok(ready) if ready > 0 => return true,
            // The timeout is cut to whole milliseconds, and a signal to
            // dgxtop itself ends the wait early.
            Ok(_) | Err(nix::errno::Errno::EINTR) if !left.is_zero() => {}
            Ok(_) | Err(_) => return false,
        }
    }
}

/// What `/proc/<pid>/stat` says of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stat {
    parent_pid: i32,
    start_time_ticks: u64,
}

impl Stat {
    fn read(pid: i32) -> Result<Self, Refusal> {
        let text = read(pid, "stat")?;
        Self::parse(&text).ok_or(Refusal::Unreadable("stat"))
    }

    /// The command name may hold spaces and parentheses, so the fields are
    /// counted after the last one: the state, the parent's PID (field 4)
    /// and, nineteen after the state, the start time (field 22).
    fn parse(text: &str) -> Option<Self> {
        let (_, fields) = text.rsplit_once(')')?;
        let mut fields = fields.split_ascii_whitespace().skip(1);
        Some(Self {
            parent_pid: fields.next()?.parse().ok()?,
            start_time_ticks: fields.nth(17)?.parse().ok()?,
        })
    }
}

/// The real and the effective user of the process.
fn uids(pid: i32) -> Result<[u32; 2], Refusal> {
    parse_uids(&read(pid, "status")?).ok_or(Refusal::Unreadable("status"))
}

fn parse_uids(status: &str) -> Option<[u32; 2]> {
    let mut fields = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_ascii_whitespace();
    Some([fields.next()?.parse().ok()?, fields.next()?.parse().ok()?])
}

/// The process's own PID namespace, e.g. `pid:[4026531836]`.
fn pid_namespace(pid: i32) -> Result<String, Refusal> {
    let link = std::fs::read_link(format!("/proc/{pid}/ns/pid"))
        .map_err(|error| unreadable("ns/pid", &error))?;
    link.into_os_string()
        .into_string()
        .map_err(|_not_text| Refusal::Unreadable("ns/pid"))
}

fn read(pid: i32, file: &'static str) -> Result<String, Refusal> {
    std::fs::read_to_string(format!("/proc/{pid}/{file}")).map_err(|error| unreadable(file, &error))
}

fn unreadable(file: &'static str, error: &std::io::Error) -> Refusal {
    let gone = error.kind() == std::io::ErrorKind::NotFound
        || error.raw_os_error() == Some(Errno::SRCH.raw_os_error());
    if gone {
        Refusal::Exited
    } else {
        Refusal::Unreadable(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_is_read_after_the_last_parenthesis() {
        let stat = "4242 (my (odd) proc) S 77 4242 4242 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 90100 1000000 200 0 1 1";
        assert_eq!(
            Stat::parse(stat),
            Some(Stat {
                parent_pid: 77,
                start_time_ticks: 90_100
            })
        );
        for broken in ["", "1 (x) S 1 2", ") 1 (x", &stat.replace("90100", "nan")] {
            assert_eq!(Stat::parse(broken), None, "{broken}");
        }
    }

    #[test]
    fn the_users_come_from_the_uid_line() {
        let status = "Name:\tsleep\nUid:\t1000\t1001\t1002\t1003\nGid:\t5\t5\t5\t5\n";
        assert_eq!(parse_uids(status), Some([1000, 1001]));
        assert_eq!(parse_uids("Name:\tx\n"), None);
        assert_eq!(parse_uids("Uid:\tabc\t1\n"), None);
    }
}
