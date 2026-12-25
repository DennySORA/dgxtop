//! Ending processes: a thread for each, so a signal waits for nothing, not
//! even for another process that takes its time to exit.

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded};
use dgxtop_core::action::{StopReport, StopRequest};
use dgxtop_core::ports::{ControlCompletion, Dispatch, DispatchError};

/// Processes ended at the same time: more than anybody confirms before the
/// first of them is gone.
const MAX_STOPS: usize = 8;
/// How long an exit is watched before the process is told as still running.
const EXIT_WATCH: Duration = Duration::from_secs(10);

/// Where the Manager sends the processes to end.
pub(super) struct Stops {
    reports: Sender<ControlCompletion>,
    /// A clone is held by every thread as long as it runs.
    running: Arc<()>,
    /// A clone is held by every thread until its signal is out.
    unsent: Sender<()>,
}

impl Stops {
    pub(super) fn new(reports: Sender<ControlCompletion>) -> (Self, UnsentSignals) {
        // Nothing is sent on it: it tells when its last sender is dropped.
        let (unsent, all_sent) = bounded(0);
        let stops = Self {
            reports,
            running: Arc::new(()),
            unsent,
        };
        (stops, UnsentSignals(all_sent))
    }
}

impl Dispatch<StopRequest> for Stops {
    fn try_dispatch(&self, request: StopRequest) -> Result<(), DispatchError> {
        // One of the counted is `self.running`.
        if Arc::strong_count(&self.running) > MAX_STOPS {
            return Err(DispatchError::Busy);
        }
        let running = Arc::clone(&self.running);
        let reports = self.reports.clone();
        let mut unsent = Some(self.unsent.clone());
        std::thread::Builder::new()
            .name("dgxtop-stop".to_owned())
            .spawn(move || {
                dgxtop_adapters::process_action::stop(&request, EXIT_WATCH, |outcome| {
                    drop(unsent.take());
                    let report = StopReport {
                        target: request.target.clone(),
                        signal: request.signal,
                        outcome,
                    };
                    // After the quit nobody is left to tell.
                    reports
                        .send(ControlCompletion::Stop(report))
                        .unwrap_or_default();
                });
                drop(running);
            })
            .map(drop)
            .map_err(|_no_thread| DispatchError::Busy)
    }
}

/// The signals asked for that are not out yet.
pub(super) struct UnsentSignals(Receiver<()>);

impl UnsentSignals {
    /// Waits up to `timeout` until every signal asked for is out, once the
    /// Manager dropped its [`Stops`]; exits still watched are not waited
    /// for, their threads end with the program.
    pub(super) fn wait(&self, timeout: Duration) {
        self.0.recv_timeout(timeout).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    use dgxtop_core::action::{ActionRules, Actor, Signal, StopOutcome};
    use dgxtop_core::identity::{Pid, ProcessKey};
    use dgxtop_core::testing::{boot_id, host_id};
    use dgxtop_runtime::clock::{current_euid, pid_namespace_of};

    use super::*;

    /// A shell started here, waiting on its standard input; ended when the
    /// test ends.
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
            std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut ready).unwrap();
            Self(child)
        }

        fn request(&self) -> StopRequest {
            let pid = self.0.id();
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            let (_, fields) = stat.rsplit_once(')').unwrap();
            let own = i32::try_from(std::process::id()).unwrap();
            let actor = Actor {
                host_id: host_id("here"),
                boot_id: boot_id("now"),
                pid_namespace: pid_namespace_of(own).unwrap(),
                // Its own children are protected from dgxtop: the test
                // plays a user whose dgxtop is another process.
                pid: i32::MAX,
                uid: Some(current_euid()),
                any_user: false,
            };
            StopRequest {
                target: ProcessKey {
                    host_id: actor.host_id.clone(),
                    boot_id: actor.boot_id.clone(),
                    pid_namespace: actor.pid_namespace.clone(),
                    pid: Pid::new(i64::from(pid)).unwrap(),
                    start_time_ticks: fields
                        .split_ascii_whitespace()
                        .nth(19)
                        .unwrap()
                        .parse()
                        .unwrap(),
                },
                signal: Signal::Sigterm,
                rules: ActionRules {
                    enabled: true,
                    read_only: false,
                    allow_force: true,
                },
                actor,
            }
        }
    }

    impl Drop for Shell {
        fn drop(&mut self) {
            self.0.kill().unwrap_or_default();
            self.0.wait().map_or_default(drop);
        }
    }

    fn outcomes(reports: &Receiver<ControlCompletion>, count: usize) -> Vec<(i32, StopOutcome)> {
        (0..count)
            .map(|_| match reports.recv_timeout(Duration::from_secs(5)) {
                Ok(ControlCompletion::Stop(report)) => (report.target.pid.get(), report.outcome),
                other => panic!("no report: {other:?}"),
            })
            .collect()
    }

    /// A process that ignores the signal is watched for seconds; the next
    /// one is ended and told meanwhile, and a quit waits for neither.
    #[test]
    fn a_stop_waits_neither_for_another_nor_the_quit_for_an_exit() {
        let stubborn = Shell::start("trap '' TERM; echo; read -r line");
        let willing = Shell::start("echo; read -r line");
        let (reports, received) = crossbeam_channel::unbounded();
        let (stops, unsent) = Stops::new(reports);
        let started = Instant::now();
        let first = stubborn.request();
        let second = willing.request();
        let (stubborn_pid, willing_pid) = (first.target.pid.get(), second.target.pid.get());
        stops.try_dispatch(first).unwrap();
        assert_eq!(
            outcomes(&received, 1),
            vec![(stubborn_pid, StopOutcome::Sent)]
        );
        stops.try_dispatch(second).unwrap();
        assert_eq!(
            outcomes(&received, 2),
            vec![
                (willing_pid, StopOutcome::Sent),
                (willing_pid, StopOutcome::Exited)
            ]
        );
        drop(stops);
        unsent.wait(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// More processes at once than are watched at a time are refused, not
    /// queued behind the ones that take their time.
    #[test]
    fn one_stop_too_many_is_busy() {
        let (stops, _unsent) = Stops::new(crossbeam_channel::unbounded().0);
        let held: Vec<_> = (0..MAX_STOPS).map(|_| Arc::clone(&stops.running)).collect();
        let shell = Shell::start("echo; read -r line");
        assert!(matches!(
            stops.try_dispatch(shell.request()),
            Err(DispatchError::Busy)
        ));
        drop(held);
        assert!(stops.try_dispatch(shell.request()).is_ok());
    }
}
