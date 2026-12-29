//! What a reader asks its adapter, and the process that answers for one.
//!
//! The two say one line of JSON each. Both are the same program, so nothing
//! is versioned.

use std::io::{BufRead, Write, stdin, stdout};
use std::process::ExitCode;
use std::time::Duration;

use dgxtop_core::event::power::Frame;
use dgxtop_core::identity::Pid;
use dgxtop_core::isolated::isolated;
use dgxtop_core::reading::{Adapter, AdapterId, Catalog, READ_DEADLINE_MS, ReadGroup, Readings};
use nix::sys::prctl::{set_name, set_pdeathsig};
use nix::sys::signal::Signal;
use serde::{Deserialize, Serialize};

/// For the way of an answer, beside the time to find it.
const ANSWER_GRACE: Duration = Duration::from_millis(100);

/// What a reader wants of its adapter.
#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Question {
    Discover,
    Read {
        groups: Vec<ReadGroup>,
        processes: Vec<Pid>,
    },
}

impl Question {
    /// How long its answer may take.
    pub(super) fn patience(&self) -> Duration {
        let parts = match self {
            Self::Discover => 1,
            Self::Read { groups, .. } => groups.len(),
        };
        let deadline = Duration::from_millis(u64::from(READ_DEADLINE_MS));
        deadline * u32::try_from(parts).unwrap_or(u32::MAX) + ANSWER_GRACE
    }
}

/// What an adapter says to a question.
#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Answer {
    /// What there is to read, when that changed.
    Found(Option<Catalog>),
    /// One for each group, in the order they were asked for.
    Read(Vec<Readings>),
}

/// A question or an answer with its number: the answer to a question whose
/// time ran out still comes, and must not pass for the next one's.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Numbered<T> {
    pub(super) number: u64,
    pub(super) what: T,
}

/// Asks `adapter`, or tells why it is of no use any more: a panic in it is
/// its own end, not its caller's.
pub(super) fn ask(adapter: &mut dyn Adapter, question: &Question) -> Result<Answer, String> {
    isolated(|| match question {
        Question::Discover => Answer::Found(adapter.discover()),
        Question::Read { groups, processes } => {
            let mut read = |group: &ReadGroup| adapter.read(*group, processes);
            Answer::Read(groups.iter().map(&mut read).collect())
        }
    })
    .map_err(|panic| told(&panic))
}

fn told(panic: &str) -> String {
    format!("panicked: {panic}")
}

fn prepare_child() {
    // The closed pipe ends a process that waits for a question. One that
    // hangs in a driver is ended by the kernel, together with the thread
    // that started it; where the kernel refuses that, the pipe is left.
    set_pdeathsig(Signal::SIGKILL).unwrap_or_default();
    // Started through /proc/self/exe, it would be listed as `exe`.
    set_name(c"dgxtop").unwrap_or_default();
}

fn reply(answers: &mut impl Write, value: &impl Serialize) -> bool {
    let Ok(mut line) = serde_json::to_vec(value) else {
        return false;
    };
    line.push(b'\n');
    answers.write_all(&line).is_ok() && answers.flush().is_ok()
}

/// One empty line asks for all power samples since the last request. The
/// caller creates the reader lazily, after the parent-death signal is set.
pub fn serve_power(mut sample: impl FnMut() -> Frame) -> ExitCode {
    prepare_child();
    let mut answers = stdout().lock();
    for line in stdin().lock().lines() {
        if !matches!(line, Ok(question) if question.is_empty()) || !reply(&mut answers, &sample()) {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// The process of one adapter: this program, started by a reader.
///
/// Answers the reader's questions on its standard input until that is closed.
/// `make` builds the adapter here.
pub fn serve(
    adapter: AdapterId,
    make: impl FnOnce(AdapterId) -> Option<Box<dyn Adapter>>,
) -> ExitCode {
    prepare_child();
    let mut worker = isolated(|| make(adapter))
        .map_err(|panic| told(&panic))
        .and_then(|built| built.ok_or_else(|| "it cannot run in its own process".to_owned()));
    let mut answers = stdout().lock();
    for line in stdin().lock().lines() {
        let question = line.ok().and_then(|line| serde_json::from_str(&line).ok());
        let Some(Numbered { number, what }) = question else {
            return ExitCode::FAILURE;
        };
        let what = match &mut worker {
            Ok(adapter) => ask(adapter.as_mut(), &what),
            Err(why) => Err(why.clone()),
        };
        if !reply(&mut answers, &Numbered { number, what }) {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
