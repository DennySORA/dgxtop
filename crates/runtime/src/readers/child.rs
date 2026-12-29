//! A process of its own for one adapter: how it is started, asked and
//! ended.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dgxtop_core::event::power::Frame;
use dgxtop_core::reading::AdapterId;
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use super::serve::{Answer, Numbered, Question};

/// The option this program is started with to be the process of an adapter,
/// named after it.
pub const CHILD_OPTION: &str = "--adapter-host";
/// The fast NVML sampler runs independently of device and process discovery.
pub const POWER_HOST: &str = "power-nvml";
/// The running program, even where its file has been replaced since: both
/// ends of the pipes are then the same.
const THIS_PROGRAM: &str = "/proc/self/exe";
/// What a pipe holds at once.
const PIPE_BYTES: usize = 64 * 1024;
/// No answer comes near this; one that passes it is no answer.
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;
/// A killed process is gone within this, or the kernel holds it.
const GONE_WITHIN: Duration = Duration::from_secs(1);
const GONE_CHECK: Duration = Duration::from_millis(2);

/// Why there is no answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Silence {
    /// Not in time; it may still come.
    Late,
    /// The process ended.
    Ended,
    /// None will come, and why.
    Broken(String),
    /// The kernel does not let the last process go, so no other starts.
    Held,
}

/// The process of an adapter, while there is one.
///
/// A reader waits for its answers; whoever ends dgxtop ends the process
/// meanwhile.
#[derive(Debug, Default)]
pub(super) struct Process(Mutex<Option<Child>>);

impl Process {
    /// The lock guards a plain value that no panic leaves half changed.
    fn child(&self) -> MutexGuard<'_, Option<Child>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts this program as the process of `adapter`.
    pub(super) fn start(&self, adapter: AdapterId) -> io::Result<Pipes> {
        self.spawn(adapter.name())
    }

    fn spawn(&self, name: &str) -> io::Result<Pipes> {
        let mut child = Command::new(THIS_PROGRAM)
            .arg0("dgxtop")
            .args([CHILD_OPTION, name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // Ctrl-C in the terminal is for dgxtop alone.
            .process_group(0)
            .spawn()?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        *self.child() = Some(child);
        let (questions, answers) = pipes.ok_or_else(|| io::Error::other("a pipe is missing"))?;
        Ok(Pipes::new(questions.into(), answers.into()))
    }

    pub(super) fn pid(&self) -> Option<i32> {
        let child = self.child();
        child
            .as_ref()
            .and_then(|child| i32::try_from(child.id()).ok())
    }

    /// Ends it: it only reads, so it has nothing to finish.
    pub(super) fn kill(&self) {
        if let Some(child) = &mut *self.child() {
            // The only failure is a process that ended by itself.
            child.kill().unwrap_or_default();
        }
    }

    /// How the last one ended; `None` while the kernel does not let it go.
    pub(super) fn ending(&self) -> Option<String> {
        let mut child = self.child();
        let how = match child.as_mut().map(Child::try_wait) {
            Some(Ok(status)) => status?.to_string(),
            Some(Err(error)) => error.to_string(),
            None => String::new(),
        };
        *child = None;
        drop(child);
        Some(how)
    }

    /// Kills it and waits a moment for its end: how it was, as
    /// [`Self::ending`].
    pub(super) fn end(&self) -> Option<String> {
        self.kill();
        let patience = Instant::now() + GONE_WITHIN;
        loop {
            let ending = self.ending();
            if ending.is_some() || Instant::now() >= patience {
                return ending;
            }
            thread::sleep(GONE_CHECK);
        }
    }
}

/// Fast power readings go over their own pipe so a slow query on either
/// NVML reader cannot hold the other one up. Only one request is in flight.
#[derive(Debug, Default)]
pub struct PowerChild {
    process: Process,
    pipes: Option<Pipes>,
    pending: bool,
}

impl PowerChild {
    /// Starts the child on demand. A timeout leaves the request in flight,
    /// so the caller can check for shutdown before waiting again.
    ///
    /// # Errors
    ///
    /// Returns an error if the process cannot run or its reply is invalid.
    pub fn read_until(&mut self, deadline: Instant) -> io::Result<Option<Frame>> {
        if self.pipes.is_none() && self.process.ending().is_none() {
            return Err(io::Error::other("driver still holds the previous reader"));
        }
        let pipes = match &mut self.pipes {
            Some(pipes) => pipes,
            None => self.pipes.insert(self.process.spawn(POWER_HOST)?),
        };
        if !self.pending {
            pipes.questions.write_all(b"\n")?;
            self.pending = true;
        }
        let line = match pipes.next_line(deadline) {
            Ok(line) => line,
            Err(Silence::Late) => return Ok(None),
            Err(Silence::Broken(why)) => return Err(io::Error::other(why)),
            Err(Silence::Ended | Silence::Held) => {
                return Err(io::Error::other("power reader stopped responding"));
            }
        };
        self.pending = false;
        serde_json::from_slice(&line)
            .map(Some)
            .map_err(io::Error::other)
    }

    /// Stop asking the GPU. A process stuck in the kernel retains its slot
    /// until reaped, so restarts cannot accumulate hung children.
    pub fn stop(&mut self) {
        if self.pipes.take().is_some() {
            self.pending = false;
            self.process.end();
        }
    }
}

impl Drop for PowerChild {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The two pipes to a process.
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
    fn new(questions: OwnedFd, answers: OwnedFd) -> Self {
        Self {
            questions: File::from(questions),
            answers: BufReader::with_capacity(PIPE_BYTES, File::from(answers)),
            line: Vec::new(),
            number: 0,
        }
    }

    /// Asks and waits until `deadline`. What arrives goes to `heard`: also
    /// the answers to earlier questions, which took longer than those could
    /// wait and are true all the same.
    ///
    /// Writing the question never blocks: a process that takes none is
    /// ended after a few of them, long before they fill the pipe.
    pub(super) fn ask(
        &mut self,
        question: &Question,
        deadline: Instant,
        heard: &mut Vec<Answer>,
    ) -> Result<(), Silence> {
        self.number += 1;
        let number = self.number;
        let mut line = serde_json::to_vec(&Numbered {
            number,
            what: question,
        })
        .map_err(|error| nonsense(&error))?;
        line.push(b'\n');
        self.questions
            .write_all(&line)
            .map_err(|_closed| Silence::Ended)?;
        loop {
            let line = self.next_line(deadline)?;
            let answer: Numbered<Result<Answer, String>> =
                serde_json::from_slice(&line).map_err(|error| nonsense(&error))?;
            if answer.number > number {
                return Err(nonsense(&"it answers what nobody asked"));
            }
            heard.push(answer.what.map_err(Silence::Broken)?);
            if answer.number == number {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Silence::Late);
            }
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
    Silence::Broken(format!("its answer makes no sense: {what}"))
}

#[cfg(test)]
mod tests {
    use std::io::{PipeReader, PipeWriter};

    use dgxtop_core::reading::{ReadGroup, Readings};

    use super::*;

    /// The pipes to a process, and the ends it has of them.
    fn pipes() -> (Pipes, PipeWriter, PipeReader) {
        let (asked, questions) = io::pipe().unwrap();
        let (answers, said) = io::pipe().unwrap();
        (Pipes::new(questions.into(), answers.into()), said, asked)
    }

    fn answer(number: u64) -> Vec<u8> {
        let readings = vec![Readings::new(ReadGroup::Capacity, number)];
        let what: Result<Answer, String> = Ok(Answer::Read(readings));
        let mut line = serde_json::to_vec(&Numbered { number, what }).unwrap();
        line.push(b'\n');
        line
    }

    fn ask(pipes: &mut Pipes, patience_ms: u64) -> (Result<(), Silence>, Vec<u64>) {
        let deadline = Instant::now() + Duration::from_millis(patience_ms);
        let mut heard = Vec::new();
        let result = pipes.ask(&Question::Discover, deadline, &mut heard);
        let numbers = heard.into_iter().filter_map(|answer| match answer {
            Answer::Read(readings) => Some(readings[0].at_ns),
            Answer::Found(_) => None,
        });
        (result, numbers.collect())
    }

    #[test]
    fn a_late_answer_is_heard_with_the_next_one() {
        let (mut pipes, mut said, _asked) = pipes();
        assert_eq!(ask(&mut pipes, 0), (Err(Silence::Late), vec![]));
        let first = answer(1);
        let (start, rest) = first.split_at(10);
        said.write_all(start).unwrap();
        assert_eq!(ask(&mut pipes, 5), (Err(Silence::Late), vec![]));
        said.write_all(rest).unwrap();
        assert_eq!(ask(&mut pipes, 5), (Err(Silence::Late), vec![1]));
        said.write_all(&[answer(3), answer(4)].concat()).unwrap();
        assert_eq!(ask(&mut pipes, 20_000), (Ok(()), vec![3, 4]));
        drop(said);
        assert_eq!(ask(&mut pipes, 20_000), (Err(Silence::Ended), vec![]));
    }

    #[test]
    fn what_makes_no_sense_is_the_end() {
        let broken = |said: &[u8]| {
            let (mut pipes, mut process, _asked) = pipes();
            process.write_all(said).unwrap();
            match ask(&mut pipes, 20_000).0 {
                Err(Silence::Broken(why)) => why,
                other => panic!("{other:?}"),
            }
        };
        assert!(broken(b"hello\n").contains("makes no sense"));
        assert!(broken(&answer(2)).contains("what nobody asked"));
        let died = br#"{"number":1,"what":{"Err":"panicked: no such GPU"}}"#.as_slice();
        assert_eq!(broken(&[died, b"\n"].concat()), "panicked: no such GPU");
    }

    #[test]
    fn an_answer_without_end_is_cut() {
        let (mut pipes, mut process, _asked) = pipes();
        let writer = thread::spawn(move || while process.write_all(&[b' '; 4_096]).is_ok() {});
        let (result, _) = ask(&mut pipes, 60_000);
        drop(pipes);
        writer.join().unwrap();
        assert_eq!(result, Err(nonsense(&"an answer without end")));
    }

    #[test]
    fn without_a_process_nothing_is_left_to_end() {
        let process = Process::default();
        assert_eq!(process.pid(), None);
        assert_eq!(process.end(), Some(String::new()));
    }
}
