//! The reader's side of a child process: its two pipes, the wait for an
//! answer until a deadline, and its end.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use dgxtop_core::ports::{AdapterFailure, AdapterJob};
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use super::reader::Silence;
use super::wire::{Answer, Numbered};

/// What a pipe holds at once.
const PIPE_BYTES: usize = 64 * 1024;
/// No answer comes near this; one that passes it is no answer.
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// A started child: the two pipes and the process behind them.
pub struct StartedChild {
    pub questions: OwnedFd,
    pub answers: OwnedFd,
    pub process: Box<dyn ChildProcess>,
}

impl std::fmt::Debug for StartedChild {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StartedChild")
            .field("pid", &self.process.pid())
            .finish_non_exhaustive()
    }
}

/// The process of a child. A trait because only a stand-in can show what
/// happens with one the kernel does not let die.
pub trait ChildProcess: Send {
    fn pid(&self) -> Option<i32>;
    /// SIGKILL: a child only reads, so it has nothing to finish.
    fn kill(&mut self);
    /// How it ended, once the kernel has let it go.
    fn ended(&mut self) -> Option<String>;
}

impl ChildProcess for Child {
    fn pid(&self) -> Option<i32> {
        i32::try_from(self.id()).ok()
    }

    fn kill(&mut self) {
        // The only failure is a child that ended by itself.
        Self::kill(self).unwrap_or_default();
    }

    fn ended(&mut self) -> Option<String> {
        match self.try_wait() {
            Ok(status) => status.map(|status| status.to_string()),
            Err(error) => Some(error.to_string()),
        }
    }
}

/// Starts `command` as the child of a reader.
///
/// # Errors
///
/// Returns the operating system's error when it does not start.
pub fn start_child(mut command: Command) -> io::Result<StartedChild> {
    let mut process = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Ctrl-C in the terminal is for dgxtop alone.
        .process_group(0)
        .spawn()?;
    match (process.stdin.take(), process.stdout.take()) {
        (Some(questions), Some(answers)) => Ok(StartedChild {
            questions: questions.into(),
            answers: answers.into(),
            process: Box::new(process),
        }),
        _ => Err(io::Error::other("a pipe is missing")),
    }
}

/// The two pipes of a child.
#[derive(Debug)]
pub(super) struct Pipes {
    questions: File,
    answers: BufReader<File>,
    /// The part of an answer that has arrived.
    line: Vec<u8>,
    /// The number of the last question.
    number: u64,
}

impl Pipes {
    pub(super) fn new(questions: OwnedFd, answers: OwnedFd) -> Self {
        Self {
            questions: File::from(questions),
            answers: BufReader::with_capacity(PIPE_BYTES, File::from(answers)),
            line: Vec::new(),
            number: 0,
        }
    }

    /// Asks and waits until `deadline`. Answers to earlier questions that
    /// arrive meanwhile are thrown away.
    ///
    /// Writing the question never blocks: a child that takes none is killed
    /// after a few of them, long before they fill the pipe.
    pub(super) fn ask(&mut self, job: &AdapterJob, deadline: Instant) -> Result<Answer, Silence> {
        self.number += 1;
        let number = self.number;
        let mut question = serde_json::to_vec(&Numbered { number, what: job })
            .map_err(|error| nonsense(&error))?;
        question.push(b'\n');
        self.questions
            .write_all(&question)
            .map_err(|_closed| Silence::Ended)?;
        loop {
            let line = self.next_line(deadline)?;
            let answer: Numbered<Answer> =
                serde_json::from_slice(&line).map_err(|error| nonsense(&error))?;
            if answer.number < number {
                // Old answers without end do not hold the thread either.
                if Instant::now() >= deadline {
                    return Err(Silence::Late);
                }
                continue;
            }
            if answer.number > number || !answer.what.fits(job) {
                return Err(nonsense(&"it answers what nobody asked"));
            }
            return Ok(answer.what);
        }
    }

    fn next_line(&mut self, deadline: Instant) -> Result<Vec<u8>, Silence> {
        loop {
            if self.answers.buffer().is_empty() {
                self.wait_until(deadline)?;
            }
            let mut arrived = self.answers.fill_buf().map_err(|_broken| Silence::Ended)?;
            let taken = arrived
                .read_until(b'\n', &mut self.line)
                .map_err(|_broken| Silence::Ended)?;
            if taken == 0 {
                return Err(Silence::Ended);
            }
            self.answers.consume(taken);
            if self.line.last() == Some(&b'\n') {
                return Ok(std::mem::take(&mut self.line));
            }
            if self.line.len() > MAX_ANSWER_BYTES {
                return Err(nonsense(&"an answer without end"));
            }
        }
    }

    /// Waits until something can be read or the pipe is closed.
    fn wait_until(&self, deadline: Instant) -> Result<(), Silence> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            // Rounded up: polls of 0 ms would spin through the last one.
            let timeout = PollTimeout::try_from(left.as_nanos().div_ceil(1_000_000))
                .unwrap_or(PollTimeout::MAX);
            let mut pipe = [PollFd::new(
                self.answers.get_ref().as_fd(),
                PollFlags::POLLIN,
            )];
            match poll(&mut pipe, timeout) {
                Ok(0) if left.is_zero() => return Err(Silence::Late),
                Ok(0) | Err(Errno::EINTR) => {}
                Ok(_) => return Ok(()),
                Err(_broken) => return Err(Silence::Ended),
            }
        }
    }
}

fn nonsense(what: &impl std::fmt::Display) -> Silence {
    Silence::Broken(
        AdapterFailure::Protocol,
        format!("its answer makes no sense: {what}"),
    )
}
