//! Asking an adapter, and the child process that does it for a reader.

use std::io::{BufRead, Write};

use dgxtop_core::isolated::isolated;
use dgxtop_core::ports::{AdapterJob, TelemetryPort};
use nix::sys::prctl::{set_name, set_pdeathsig};
use nix::sys::signal::Signal;

use super::wire::{Answer, Numbered};

/// Asks `adapter`; a panic inside it is its own end, not its caller's.
pub(super) fn ask(adapter: &mut dyn TelemetryPort, job: &AdapterJob) -> Answer {
    isolated(|| match job {
        AdapterJob::Read(plan) => Answer::Batch(adapter.read(plan)),
        AdapterJob::Discover(request) => Answer::Catalog(adapter.discover(request)),
    })
    .unwrap_or_else(|panic| Answer::Failed(format!("panicked: {panic}")))
}

/// What a child process does first.
///
/// The closed pipe ends a child that waits for a question; one that hangs in
/// a read is ended by the kernel, together with the thread that started it.
/// Where that is refused, the pipe is left.
pub fn become_child() {
    set_pdeathsig(Signal::SIGKILL).unwrap_or_default();
    // Started through /proc/self/exe, it would be listed as `exe`.
    set_name(c"dgxtop").unwrap_or_default();
}

/// Builds an adapter and answers the questions of the reader at the other
/// end, until the pipe closes or makes no sense.
pub fn serve(
    build: impl FnOnce() -> Result<Box<dyn TelemetryPort>, String>,
    questions: impl BufRead,
    mut answers: impl Write,
) {
    let mut adapter = isolated(build).flatten();
    for line in questions.lines() {
        let Some(Numbered { number, what: job }) = line
            .ok()
            .and_then(|line| serde_json::from_str::<Numbered<AdapterJob>>(&line).ok())
        else {
            return;
        };
        let what = match &mut adapter {
            Ok(adapter) => ask(adapter.as_mut(), &job),
            Err(why) => Answer::Failed(why.clone()),
        };
        let Ok(mut line) = serde_json::to_vec(&Numbered { number, what }) else {
            return;
        };
        line.push(b'\n');
        if answers
            .write_all(&line)
            .and_then(|()| answers.flush())
            .is_err()
        {
            return;
        }
    }
}
