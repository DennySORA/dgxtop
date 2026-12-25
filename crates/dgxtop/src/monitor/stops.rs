//! Ending processes. One thread sends every signal the moment it is asked
//! for and watches all the exits together, so a signal waits for no process
//! that takes its time to exit.

use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use dgxtop_adapters::process_action::{Signaled, signal};
use dgxtop_core::action::{StopOutcome, StopReport, StopRequest};
use dgxtop_core::ports::ControlCompletion;

/// How long an exit is watched before the process is told as still running.
pub(super) const EXIT_WATCH: Duration = Duration::from_secs(10);
/// How often the exits are looked at.
const LOOK: Duration = Duration::from_millis(20);

/// Ends what `requests` ask for and tells `reports` what became of it,
/// until nobody can ask any more. An exit that is watched then is let go.
pub(super) fn end_processes(
    requests: &Receiver<StopRequest>,
    reports: &Sender<ControlCompletion>,
    watch: Duration,
) {
    let mut watched: Vec<Watched> = Vec::new();
    loop {
        let next = if watched.is_empty() {
            requests.recv().map_err(RecvTimeoutError::from)
        } else {
            requests.recv_timeout(LOOK)
        };
        match next {
            Ok(request) => watched.extend(end(request, reports, watch)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        watched.retain(|one| {
            let outcome = one.outcome();
            if let Some(outcome) = outcome.clone() {
                tell(reports, &one.request, outcome);
            }
            outcome.is_none()
        });
    }
}

/// A process that was sent its signal and has not ended yet.
struct Watched {
    request: StopRequest,
    process: Signaled,
    until: Instant,
}

impl Watched {
    /// What became of it, once that is known.
    fn outcome(&self) -> Option<StopOutcome> {
        if self.process.has_exited() {
            Some(StopOutcome::Exited)
        } else {
            (Instant::now() >= self.until).then_some(StopOutcome::StillRunning)
        }
    }
}

fn end(
    request: StopRequest,
    reports: &Sender<ControlCompletion>,
    watch: Duration,
) -> Option<Watched> {
    let signaled = signal(&request);
    let until = Instant::now() + watch;
    let (outcome, process) = match signaled {
        Ok(process) => (StopOutcome::Sent, Some(process)),
        Err(refusal) => (StopOutcome::Refused(refusal), None),
    };
    tell(reports, &request, outcome);
    process.map(|process| Watched {
        request,
        process,
        until,
    })
}

fn tell(reports: &Sender<ControlCompletion>, request: &StopRequest, outcome: StopOutcome) {
    let report = StopReport {
        target: request.target.clone(),
        signal: request.signal,
        outcome,
    };
    // After the quit nobody is left to tell.
    reports
        .send(ControlCompletion::Stop(report))
        .unwrap_or_default();
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::thread;

    use crossbeam_channel::{bounded, unbounded};
    use dgxtop_core::action::{Actor, Refusal, Signal, Stopping};
    use dgxtop_core::identity::{Pid, ProcessKey};
    use dgxtop_runtime::host::{effective_uid, this_host};

    use super::*;

    /// A shell started here that waits on its standard input; it ends with
    /// the test.
    struct Shell(Child);

    impl Shell {
        fn start(script: &str) -> Self {
            let mut child = Command::new("sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            // It says when its trap is set.
            let mut ready = [0u8; 1];
            child
                .stdout
                .as_mut()
                .unwrap()
                .read_exact(&mut ready)
                .unwrap();
            Self(child)
        }

        fn pid(&self) -> i32 {
            i32::try_from(self.0.id()).unwrap()
        }

        fn request(&self) -> StopRequest {
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.pid())).unwrap();
            let host = this_host().unwrap();
            StopRequest {
                target: ProcessKey {
                    host_id: host.id.clone(),
                    boot_id: host.boot.clone(),
                    pid_namespace: host.pid_namespace.clone(),
                    pid: Pid::new(i64::from(self.pid())).unwrap(),
                    start_time_ticks: stat.split(' ').nth(21).unwrap().parse().unwrap(),
                },
                signal: Signal::Sigterm,
                stopping: Stopping::Force,
                actor: Actor {
                    host_id: host.id,
                    boot_id: host.boot,
                    pid_namespace: host.pid_namespace,
                    // dgxtop's own children are protected: here it is
                    // another process.
                    pid: i32::MAX,
                    uid: Some(effective_uid()),
                    any_user: false,
                },
            }
        }
    }

    impl Drop for Shell {
        fn drop(&mut self) {
            self.0.kill().unwrap_or_default();
            self.0.wait().map_or_default(drop);
        }
    }

    const STUBBORN: &str = "trap '' TERM; echo; read -r line";
    const WILLING: &str = "echo; read -r line";

    /// A process that ignores its signal is watched for its time; the next
    /// one is ended and told meanwhile, and the quit waits for neither.
    #[test]
    fn a_signal_waits_for_no_other_process_and_the_quit_for_no_exit() {
        let (stubborn, willing) = (Shell::start(STUBBORN), Shell::start(WILLING));
        let (reports, told) = unbounded();
        let (stop, requests) = bounded(2);
        let thread = thread::spawn(move || end_processes(&requests, &reports, EXIT_WATCH));
        let mut gone = willing.request();
        gone.target.start_time_ticks += 1;
        let next = || match told.recv_timeout(Duration::from_secs(5)) {
            Ok(ControlCompletion::Stop(report)) => (report.target.pid.get(), report.outcome),
            other => panic!("no report: {other:?}"),
        };
        stop.send(stubborn.request()).unwrap();
        assert_eq!(next(), (stubborn.pid(), StopOutcome::Sent));
        stop.send(gone).unwrap();
        let refused = StopOutcome::Refused(Refusal::IdentityChanged);
        assert_eq!(next(), (willing.pid(), refused));
        stop.send(willing.request()).unwrap();
        assert_eq!(next(), (willing.pid(), StopOutcome::Sent));
        assert_eq!(next(), (willing.pid(), StopOutcome::Exited));
        drop(stop);
        thread.join().unwrap();
        assert!(told.is_empty(), "nothing is known of the stubborn one");
    }

    #[test]
    fn a_process_that_does_not_exit_in_time_is_told_as_running() {
        let stubborn = Shell::start(STUBBORN);
        let (reports, told) = unbounded();
        let (stop, requests) = bounded(1);
        let watch = Duration::from_millis(50);
        let thread = thread::spawn(move || end_processes(&requests, &reports, watch));
        stop.send(stubborn.request()).unwrap();
        let outcomes = told.iter().take(2).map(|told| match told {
            ControlCompletion::Stop(report) => report.outcome,
            other @ ControlCompletion::SettingsSaved(_) => panic!("{other:?}"),
        });
        let outcomes: Vec<StopOutcome> = outcomes.collect();
        assert_eq!(outcomes, [StopOutcome::Sent, StopOutcome::StillRunning]);
        drop(stop);
        thread.join().unwrap();
    }
}
