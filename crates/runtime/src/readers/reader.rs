//! The thread of one reader: it keeps its adapter running, asks it and
//! tells how it stands.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::identity::AdapterId;
use dgxtop_core::isolated::isolated;
use dgxtop_core::ports::{
    AdapterFailure, AdapterJob, IngestionCompletion, LogLevel, Logger, TelemetryPort,
};
use dgxtop_core::text::sanitize_message;
use dgxtop_core::view::{HostState, HostStatus};

use super::Source;
use super::child::{ChildProcess, Pipes};
use super::serve::ask;
use super::wire::Answer;

/// Deadlines a child may miss in a row before it is killed.
const MAX_MISSED: u32 = 3;
/// A driver may take longer to start than to answer: how long a child that
/// has not answered yet may miss its deadlines.
const START_PATIENCE: Duration = Duration::from_secs(10);
/// An adapter stops reading at the deadline and sends what it has: the time
/// that may take, and less than the Manager waits after a deadline.
const ANSWER_GRACE: Duration = Duration::from_millis(100);
/// The pause before a broken adapter is started again, twice as long each
/// time until one answers.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_mins(1);
/// A killed child is gone within this, or the kernel holds it.
const GONE_WITHIN: Duration = Duration::from_secs(1);
/// How often a child that was just killed is looked at, and one the kernel
/// holds.
const GONE_CHECK: Duration = Duration::from_millis(2);
const HELD_CHECK: Duration = Duration::from_secs(1);
/// That an adapter answered once more is news this often.
const ANSWERED_NEWS_NS: u64 = 5 * NANOS_PER_SECOND;

/// Why an adapter gave no answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Silence {
    /// None before the deadline; one may still come.
    Late,
    /// The child process ended.
    Ended,
    /// None will come: what the Manager is told, and what is wrong.
    Broken(AdapterFailure, String),
}

/// Why an adapter has to be started again, and the question it left open.
struct Breakdown {
    why: Silence,
    job: Option<AdapterJob>,
}

/// What the thread of a reader and its handle both reach.
#[derive(Debug)]
pub(super) struct Shared {
    status: Mutex<Status>,
    child: Mutex<Child>,
}

#[derive(Debug)]
struct Status {
    now: HostStatus,
    told: Option<HostStatus>,
}

#[derive(Default)]
struct Child {
    process: Option<Box<dyn ChildProcess>>,
    /// dgxtop ends: none may run any more.
    stopped: bool,
}

impl std::fmt::Debug for Child {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Child")
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

/// The locks guard plain values that no panic leaves half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(super) fn new(adapter_id: &AdapterId) -> Self {
        Self {
            status: Mutex::new(Status {
                now: HostStatus {
                    adapter_id: adapter_id.to_string(),
                    state: HostState::Starting,
                    generation: 0,
                    pid: None,
                    last_success_boot_ns: None,
                    consecutive_failures: 0,
                    backoff_until_boot_ns: None,
                    detail: None,
                },
                told: None,
            }),
            child: Mutex::default(),
        }
    }

    pub(super) fn status(&self) -> HostStatus {
        lock(&self.status).now.clone()
    }

    /// Changes the status; returns it when the Manager has to hear of it.
    pub(super) fn change(&self, change: impl FnOnce(&mut HostStatus)) -> Option<HostStatus> {
        let mut status = lock(&self.status);
        change(&mut status.now);
        if status
            .told
            .as_ref()
            .is_some_and(|told| !is_news(told, &status.now))
        {
            return None;
        }
        status.told = Some(status.now.clone());
        status.told.clone()
    }

    /// Kills the child and lets none start any more.
    pub(super) fn stop(&self) {
        let mut child = lock(&self.child);
        child.stopped = true;
        if let Some(process) = &mut child.process {
            process.kill();
        }
    }

    fn is_stopped(&self) -> bool {
        lock(&self.child).stopped
    }

    /// Takes charge of a new child; one that comes too late is killed.
    fn keep(&self, mut process: Box<dyn ChildProcess>) {
        let mut child = lock(&self.child);
        if child.stopped {
            process.kill();
        }
        child.process = Some(process);
    }

    /// Kills the child, if there is one, and waits a moment for its end.
    fn end(&self) -> Option<String> {
        if let Some(process) = &mut lock(&self.child).process {
            process.kill();
        }
        let patience = Instant::now() + GONE_WITHIN;
        loop {
            let gone = self.gone();
            if gone.is_some() || Instant::now() >= patience {
                return gone;
            }
            thread::sleep(GONE_CHECK);
        }
    }

    /// How the last child ended; `None` while there still is one.
    fn gone(&self) -> Option<String> {
        let mut child = lock(&self.child);
        let how = match &mut child.process {
            Some(process) => process.ended()?,
            None => String::new(),
        };
        child.process = None;
        drop(child);
        Some(how)
    }
}

/// Every change is news, but that an adapter answered once more only now
/// and then: the Settings view shows how long ago that was.
fn is_news(told: &HostStatus, now: &HostStatus) -> bool {
    let answered = |status: &HostStatus| status.last_success_boot_ns.unwrap_or(0);
    let told_now = HostStatus {
        last_success_boot_ns: now.last_success_boot_ns,
        ..told.clone()
    };
    told_now != *now || answered(now).saturating_sub(answered(told)) >= ANSWERED_NEWS_NS
}

/// An adapter that is running.
enum Running {
    Thread(Box<dyn TelemetryPort>),
    Child(Pipes),
}

impl Running {
    fn ask(&mut self, job: &AdapterJob, deadline: Instant) -> Result<Answer, Silence> {
        let answer = match self {
            Self::Thread(adapter) => ask(adapter.as_mut(), job),
            Self::Child(pipes) => pipes.ask(job, deadline)?,
        };
        match answer {
            Answer::Failed(why) => Err(unavailable(why)),
            answer => Ok(answer),
        }
    }
}

const fn unavailable(why: String) -> Silence {
    Silence::Broken(AdapterFailure::HostUnavailable, why)
}

pub(super) struct Reader {
    pub(super) adapter_id: AdapterId,
    pub(super) source: Source,
    pub(super) jobs: Receiver<AdapterJob>,
    pub(super) shared: Arc<Shared>,
    pub(super) completions: Sender<IngestionCompletion>,
    pub(super) clock: Arc<dyn TimeProvider>,
    pub(super) logger: Arc<dyn Logger>,
}

impl Reader {
    /// Answers questions until nobody can ask any more. The kernel ends a
    /// child with the thread that started it, so this one lives as long.
    pub(super) fn run(&self) {
        let mut pause = FIRST_PAUSE;
        while let Some(breakdown) = self.live(&mut pause) {
            if !self.rest(breakdown, pause) {
                return;
            }
            pause = LONGEST_PAUSE.min(pause * 2);
        }
    }

    /// Starts the adapter and answers with it until it breaks; `None` when
    /// nobody asks any more.
    fn live(&self, pause: &mut Duration) -> Option<Breakdown> {
        let mut running = match self.start() {
            Ok(running) => running,
            Err(why) => return Some(Breakdown { why, job: None }),
        };
        let mut starts_until = Some(Instant::now() + START_PATIENCE);
        let mut missed = 0;
        while let Ok(job) = self.jobs.recv() {
            let left = self.time_left(&job);
            if left.is_zero() {
                // It waited behind a read that took too long.
                self.answer(&job, Err(AdapterFailure::TimedOut));
                continue;
            }
            let why = match running.ask(&job, Instant::now() + left + ANSWER_GRACE) {
                Ok(answer) => {
                    starts_until = None;
                    missed = 0;
                    *pause = FIRST_PAUSE;
                    self.answered();
                    self.answer(&job, Ok(answer));
                    continue;
                }
                Err(Silence::Late) => {
                    missed += 1;
                    let starts = starts_until.is_some_and(|until| Instant::now() < until);
                    if starts || missed < MAX_MISSED {
                        self.missed(starts, left);
                        self.answer(&job, Err(AdapterFailure::TimedOut));
                        continue;
                    }
                    let why = format!("no answer to {missed} questions in a row");
                    Silence::Broken(AdapterFailure::TimedOut, why)
                }
                Err(why) => why,
            };
            return Some(Breakdown {
                why,
                job: Some(job),
            });
        }
        None
    }

    fn start(&self) -> Result<Running, Silence> {
        let mut pid = None;
        let running = match &self.source {
            Source::Thread(build) => {
                Running::Thread(isolated(build).flatten().map_err(unavailable)?)
            }
            Source::Child(start) => {
                let child =
                    start().map_err(|error| unavailable(format!("cannot start: {error}")))?;
                pid = child.process.pid();
                self.shared.keep(child.process);
                Running::Child(Pipes::new(child.questions, child.answers))
            }
        };
        self.tell(|status| {
            status.state = HostState::Starting;
            status.generation += 1;
            status.pid = pid;
            status.backoff_until_boot_ns = None;
            status.detail = None;
        });
        Ok(running)
    }

    /// Ends what is left of a broken adapter and waits until it may start
    /// again: after the pause, and never beside its old process. `false`:
    /// nobody needs it any more.
    fn rest(&self, breakdown: Breakdown, pause: Duration) -> bool {
        let gone = self.shared.end();
        if self.shared.is_stopped() {
            return false;
        }
        let (failure, why) = match (breakdown.why, &gone) {
            (Silence::Broken(failure, why), _) => (failure, why),
            (_, Some(how)) => (AdapterFailure::HostUnavailable, format!("it ended: {how}")),
            (_, None) => (AdapterFailure::HostUnavailable, "it ended".to_owned()),
        };
        self.broke(sanitize_message(&why), gone.is_some(), pause);
        if let Some(job) = &breakdown.job {
            self.answer(job, Err(failure));
        }
        let mut until = Instant::now() + pause;
        loop {
            match self.jobs.recv_deadline(until) {
                Ok(job) => self.answer(&job, Err(AdapterFailure::HostUnavailable)),
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) if self.shared.is_stopped() => return false,
                Err(RecvTimeoutError::Timeout) if self.shared.gone().is_some() => return true,
                Err(RecvTimeoutError::Timeout) => until += HELD_CHECK,
            }
        }
    }

    fn broke(&self, why: String, gone: bool, pause: Duration) {
        self.logger.log(
            LogLevel::Warn,
            "readers",
            &format!(
                "{}: {why}; starts again in {} s",
                self.adapter_id,
                pause.as_secs()
            ),
        );
        let pause_ns = u64::try_from(pause.as_nanos()).unwrap_or(u64::MAX);
        let until_ns = self.clock.now_boot_ns().saturating_add(pause_ns);
        self.tell(|status| {
            status.state = if gone {
                HostState::CircuitOpen
            } else {
                HostState::Quarantined
            };
            if gone {
                status.pid = None;
            }
            status.consecutive_failures += 1;
            status.backoff_until_boot_ns = Some(until_ns);
            status.detail = Some(why);
        });
    }

    fn time_left(&self, job: &AdapterJob) -> Duration {
        let deadline_ns = match job {
            AdapterJob::Read(plan) => plan.deadline_boot_ns,
            AdapterJob::Discover(request) => request.deadline_boot_ns,
        };
        Duration::from_nanos(deadline_ns.saturating_sub(self.clock.now_boot_ns()))
    }

    /// A question was not answered in time; one that `starts` may take it.
    fn missed(&self, starts: bool, waited: Duration) {
        self.tell(|status| {
            if !starts {
                status.state = HostState::Degraded;
            }
            status.consecutive_failures += 1;
            status.detail = Some(format!("no answer within {} ms", waited.as_millis()));
        });
    }

    fn answered(&self) {
        let now_ns = self.clock.now_boot_ns();
        self.tell(|status| {
            status.state = HostState::Healthy;
            status.last_success_boot_ns = Some(now_ns);
            status.consecutive_failures = 0;
            status.detail = None;
        });
    }

    /// Sends what came of `job`, after the status that belongs to it.
    fn answer(&self, job: &AdapterJob, result: Result<Answer, AdapterFailure>) {
        self.send(match job {
            AdapterJob::Read(plan) => IngestionCompletion::Batch {
                adapter_id: plan.adapter_id.clone(),
                request_id: plan.request_id,
                host_generation: plan.host_generation,
                result: result.and_then(Answer::into_batch),
            },
            AdapterJob::Discover(request) => IngestionCompletion::Catalog {
                adapter_id: request.adapter_id.clone(),
                request_id: request.request_id,
                host_generation: request.host_generation,
                result: result.and_then(Answer::into_catalog),
            },
        });
    }

    fn tell(&self, change: impl FnOnce(&mut HostStatus)) {
        if let Some(status) = self.shared.change(change) {
            self.send(IngestionCompletion::HostStatus(status));
        }
    }

    /// Waits while the Manager's inbox is full; without a Manager nobody is
    /// left to tell.
    fn send(&self, completion: IngestionCompletion) {
        self.completions.send(completion).unwrap_or_default();
    }
}
