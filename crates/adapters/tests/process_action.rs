//! Signals to real processes: only ever to children these tests started,
//! each killed and reaped by its guard even when an assertion fails.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::io::{BufRead, BufReader};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use dgxtop_adapters::process_action::stop;
use dgxtop_core::action::{ActionRules, Actor, Refusal, Signal, StopOutcome, StopRequest};
use dgxtop_core::identity::{BootId, HostId, Pid, PidNamespace, ProcessKey};

/// Long enough for a child to end on a busy machine.
const WATCH: Duration = Duration::from_secs(10);
const SIGTERM: i32 = 15;
const SIGKILL: i32 = 9;

struct Disposable(Child);

impl Disposable {
    /// A shell that runs `script` once it said it is ready.
    fn run(script: &str) -> Self {
        let mut child = Command::new("sh")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "ready\n");
        Self(child)
    }

    fn sleeping() -> Self {
        Self::run("echo ready; exec sleep 60")
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.0.id()).unwrap()
    }

    fn is_alive(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }

    /// The signal that ended it.
    fn ended_by(&mut self) -> Option<i32> {
        self.0.wait().unwrap().signal()
    }
}

impl Drop for Disposable {
    fn drop(&mut self) {
        // Does nothing once the child was reaped, so no stray signal can
        // reach a process that got its PID.
        self.0.kill().unwrap_or_default();
        self.0.wait().unwrap_or_default();
    }
}

fn own_pid() -> i32 {
    i32::try_from(std::process::id()).unwrap()
}

fn namespace() -> PidNamespace {
    let link = std::fs::read_link("/proc/self/ns/pid").unwrap();
    PidNamespace::new(link.to_str().unwrap()).unwrap()
}

/// Field 22 of `/proc/<pid>/stat`; the children's names hold no spaces.
fn start_time_ticks(pid: i32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    stat.split(' ').nth(21).unwrap().parse().unwrap()
}

/// SIGTERM to `pid` by its own user; dgxtop is another process than this
/// one, whose children would be protected.
fn request(pid: i32) -> StopRequest {
    let host_id = HostId::new("test-host").unwrap();
    let boot_id = BootId::new("test-boot").unwrap();
    StopRequest {
        target: ProcessKey {
            host_id: host_id.clone(),
            boot_id: boot_id.clone(),
            pid_namespace: namespace(),
            pid: Pid::new(i64::from(pid)).unwrap(),
            start_time_ticks: start_time_ticks(pid),
        },
        signal: Signal::Sigterm,
        rules: ActionRules {
            enabled: true,
            read_only: false,
            allow_force: true,
        },
        actor: Actor {
            host_id,
            boot_id,
            pid_namespace: namespace(),
            pid: i32::MAX,
            uid: Some(nix::unistd::geteuid().as_raw()),
            any_user: false,
        },
    }
}

fn outcomes(request: &StopRequest, watch: Duration) -> Vec<StopOutcome> {
    let mut outcomes = Vec::new();
    stop(request, watch, |outcome| outcomes.push(outcome));
    outcomes
}

#[test]
fn the_process_that_was_drawn_is_signaled_and_its_exit_seen() {
    let mut child = Disposable::sleeping();
    assert_eq!(
        outcomes(&request(child.pid()), WATCH),
        [StopOutcome::Sent, StopOutcome::Exited]
    );
    assert_eq!(child.ended_by(), Some(SIGTERM));
}

#[test]
fn a_process_that_ignores_sigterm_is_told_running_and_sigkill_ends_it() {
    let mut child = Disposable::run("trap '' TERM; echo ready; exec sleep 60");
    let mut request = request(child.pid());
    assert_eq!(
        outcomes(&request, Duration::from_millis(100)),
        [StopOutcome::Sent, StopOutcome::StillRunning]
    );
    assert!(child.is_alive());
    request.signal = Signal::Sigkill;
    assert_eq!(
        outcomes(&request, WATCH),
        [StopOutcome::Sent, StopOutcome::Exited]
    );
    assert_eq!(child.ended_by(), Some(SIGKILL));
}

/// Nothing is sent to a process the user did not mean, may not end or that
/// is protected, whatever the reason.
#[test]
fn a_refused_target_gets_no_signal() {
    type Change = fn(&mut StopRequest);
    let refused: [(&str, Change, Refusal); 14] = [
        (
            "its PID was given to a new process",
            |request| request.target.start_time_ticks += 1,
            Refusal::IdentityChanged,
        ),
        (
            "another user's",
            |request| request.actor.uid = request.actor.uid.map(|uid| uid + 1),
            Refusal::OtherUser,
        ),
        (
            "root by itself",
            |request| request.actor.uid = None,
            Refusal::RootSession,
        ),
        (
            "dgxtop",
            |request| request.actor.pid = request.target.pid.get(),
            Refusal::Dgxtop,
        ),
        (
            "a child of dgxtop",
            |request| request.actor.pid = own_pid(),
            Refusal::Dgxtop,
        ),
        (
            "a child of dgxtop, whoever may be signaled",
            |request| {
                request.actor.pid = own_pid();
                request.actor.any_user = true;
            },
            Refusal::Dgxtop,
        ),
        (
            "PID 1, whoever may be signaled",
            |request| {
                request.target.pid = Pid::new(1).unwrap();
                request.actor.any_user = true;
            },
            Refusal::Init,
        ),
        (
            "of another host",
            |request| request.target.host_id = HostId::new("other-host").unwrap(),
            Refusal::OtherHost,
        ),
        (
            "of an earlier boot",
            |request| request.target.boot_id = BootId::new("other-boot").unwrap(),
            Refusal::OtherHost,
        ),
        (
            "its PID is numbered elsewhere",
            |request| request.target.pid_namespace = PidNamespace::new("pid:[1]").unwrap(),
            Refusal::OtherNamespace,
        ),
        ("in a container", in_a_container, Refusal::OtherNamespace),
        (
            "actions are off",
            |request| request.rules.enabled = false,
            Refusal::Disabled,
        ),
        (
            "read-only",
            |request| request.rules.read_only = true,
            Refusal::ReadOnly,
        ),
        (
            "SIGKILL is not allowed",
            |request| {
                request.signal = Signal::Sigkill;
                request.rules.allow_force = false;
            },
            Refusal::ForceNotAllowed,
        ),
    ];
    let mut child = Disposable::sleeping();
    for (why, change, refusal) in refused {
        let mut request = request(child.pid());
        change(&mut request);
        assert_eq!(
            outcomes(&request, WATCH),
            [StopOutcome::Refused(refusal)],
            "{why}"
        );
    }
    std::thread::sleep(Duration::from_millis(50));
    assert!(child.is_alive());
}

/// The child as a container's process: numbered where dgxtop runs, living
/// in a namespace of its own.
fn in_a_container(request: &mut StopRequest) {
    let dgxtops = PidNamespace::new("pid:[1]").unwrap();
    request.target.pid_namespace = dgxtops.clone();
    request.actor.pid_namespace = dgxtops;
}

/// `--any-user` reaches a container's process and another user's, as far as
/// the kernel lets dgxtop.
#[test]
fn any_user_reaches_containers_and_other_users() {
    let mut child = Disposable::sleeping();
    let mut request = request(child.pid());
    in_a_container(&mut request);
    request.actor.uid = None;
    request.actor.any_user = true;
    assert_eq!(
        outcomes(&request, WATCH),
        [StopOutcome::Sent, StopOutcome::Exited]
    );
    assert_eq!(child.ended_by(), Some(SIGTERM));
}

#[test]
fn a_process_that_ended_is_told_as_exited() {
    let mut child = Disposable::sleeping();
    let request = request(child.pid());
    child.0.kill().unwrap();
    // Not reaped yet: its PID still names it, and would take a signal.
    while !std::fs::read_to_string(format!("/proc/{}/stat", child.pid()))
        .unwrap()
        .contains(") Z ")
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    let exited = [StopOutcome::Refused(Refusal::Exited)];
    assert_eq!(outcomes(&request, WATCH), exited);
    assert_eq!(child.ended_by(), Some(SIGKILL));
    assert_eq!(outcomes(&request, WATCH), exited);
}
