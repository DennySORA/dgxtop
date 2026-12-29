//! Fast local recorder. Neither the screen's refresh rate, the journal nor
//! a blocked GPU call controls the CPU sampling clock.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use dgxtop_adapters::power::{BoardReader, HostReader};
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::power::{Frame, Trace, WINDOW_MS};
use dgxtop_core::ports::{ControlCompletion, LogLevel};
use dgxtop_core::schedule::Schedule;
use dgxtop_history::events::Recorder;
use dgxtop_manager::Inbox;
use dgxtop_runtime::host::this_host;
use dgxtop_store::paths::StatePaths;
use dgxtop_store::power::Ring;

use super::Beside;
use crate::cli::Cli;
use crate::failure::{Failure, print};

const POLL: Duration = Duration::from_millis(50);
const FLUSH: Duration = Duration::from_millis(100);
const REFRESH: Duration = Duration::from_secs(1);

pub fn print_power(cli: &Cli) -> Result<ExitCode, Failure> {
    let dir = crate::startup::paths(cli)?.state_dir;
    let boot = this_host()?.boot.as_str().replace('-', "");
    let trace = Ring::read_recent(&dir, &boot)?;
    Ok(print(&format!("{}\n", trace.text())))
}

/// Only the event worker decides when a previous boot is safe to release.
pub(super) struct Bridge {
    archive: Option<(PathBuf, String)>,
    batches: Receiver<Vec<Frame>>,
    pending: Vec<Frame>,
}

impl Bridge {
    pub(super) fn recover(&self, recorder: &mut Recorder) -> std::io::Result<Option<Ring>> {
        let Some((dir, boot)) = &self.archive else {
            return Ok(None);
        };
        let ring = Ring::open(dir, boot)?;
        let mut traces = ring.previous()?;
        traces.push(ring.recent()?);
        recorder.recover_power(traces);
        Ok(Some(ring))
    }

    pub(super) fn observe(&mut self, recorder: &mut Recorder, moment: &mut Moment) {
        self.pending.extend(self.batches.try_iter().flatten());
        self.pending.sort_by_key(|f| f.at_ms);
        let count = self.pending.partition_point(|f| f.at_ms <= moment.at_ms);
        recorder.watch_power(moment, &self.pending[..count]);
        self.pending.drain(..count);
    }
}

pub(super) fn start(
    beside: &mut Beside,
    schedule: &Arc<Schedule>,
    inbox: &Inbox,
    paths: Option<&StatePaths>,
    boot: &str,
) -> Result<Bridge, Failure> {
    let boot = boot.replace('-', "");
    let dir = paths.map(|p| p.state_dir.clone());
    let archive = dir.clone().map(|path| (path, boot.clone()));
    let (out, input) = bounded(1_200);
    let (updates, batches) = bounded(600);
    let (plan, clock, cpu) = (Arc::clone(schedule), Arc::clone(&beside.clock), out.clone());
    beside.helper("power-cpu", move || {
        let mut reader = HostReader::new(clock);
        sample(&plan, &cpu, || reader.read());
    })?;
    let (plan, clock, board) = (Arc::clone(schedule), Arc::clone(&beside.clock), out.clone());
    beside.helper("power-board", move || {
        let mut reader = BoardReader::new(clock);
        sample(&plan, &board, || reader.read());
    })?;
    let plan = Arc::clone(schedule);
    beside.helper("power-gpu", move || crate::fast_gpu::run(&plan, &out))?;
    let logger = Arc::clone(&beside.logger);
    let completions = inbox.completions();
    beside.helper("power-file", move || {
        let mut window = Trace {
            boot,
            frames: Vec::new(),
        };
        let ring = dir.map(|path| Ring::open(&path, &window.boot)).transpose();
        let mut issue = None;
        let mut ring = ring.unwrap_or_else(|error| {
            issue = Some(format!("Fast readings only in memory: {error}"));
            logger.log(LogLevel::Warn, "power", &error.to_string());
            None
        });
        let mut refresh = Instant::now();
        let mut behind = false;
        while let Some(mut frames) = batch(&input) {
            if let Some(file) = &mut ring {
                let trouble = file
                    .append(&frames)
                    .err()
                    .map(|e| format!("Power write failed: {e}"));
                if let Some(text) = trouble.as_ref().filter(|_| trouble != issue) {
                    logger.log(LogLevel::Warn, "power", text);
                }
                issue = trouble;
            }
            if let Some(first) = frames.first_mut() {
                first.issues.extend(issue.iter().cloned());
            }
            // The journal needs only changes and the board's extrema. Keep
            // the complete sample stream independent of that slower path.
            let changes = frames
                .iter()
                .filter(|f| !f.limits.is_empty() || !f.rails.is_empty());
            if updates.try_send(changes.cloned().collect()).is_err() {
                if !behind {
                    logger.log(
                        LogLevel::Warn,
                        "power",
                        "journal behind; fast readings still recorded",
                    );
                }
                behind = true;
            } else {
                behind = false;
            }
            if let (Some(prev), Some(now)) = (window.frames.last(), frames.last())
                && now.at_ms < prev.at_ms
            {
                window.frames.clear();
                if let Some(first) = frames.first_mut() {
                    first
                        .issues
                        .push("Clock moved back · starting a new trace".to_owned());
                }
            }
            window.frames.extend(frames);
            if Instant::now() >= refresh {
                refresh = Instant::now() + REFRESH;
                window.frames.sort_by_key(|f| f.at_ms);
                if let Some(last) = window.frames.last() {
                    let start = last.at_ms.saturating_sub(WINDOW_MS);
                    window.frames.retain(|f| f.at_ms >= start);
                }
                let latest = ControlCompletion::Power(Arc::new(window.clone()));
                completions.try_send(latest).unwrap_or_default();
            }
        }
    })?;
    Ok(Bridge {
        archive,
        batches,
        pending: Vec::new(),
    })
}

fn batch(input: &Receiver<Frame>) -> Option<Vec<Frame>> {
    let deadline = Instant::now() + FLUSH;
    let mut frames = vec![input.recv().ok()?];
    while Instant::now() < deadline {
        match input.recv_deadline(deadline) {
            Ok(frame) => frames.push(frame),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    frames.sort_by_key(|f| f.at_ms);
    Some(frames)
}

fn sample(schedule: &Schedule, out: &Sender<Frame>, mut read: impl FnMut() -> Frame) {
    let mut due = Instant::now();
    let mut missed = 0_u64;
    loop {
        let plan = schedule.look(0);
        if plan.is_stopped {
            return;
        }
        if Instant::now() < due {
            schedule.wait(plan.edition, due.saturating_duration_since(Instant::now()));
            continue;
        }
        let mut frame = read();
        if missed > 0 {
            frame
                .issues
                .push(format!("Host power: {missed} skipped polls"));
        }
        match out.try_send(frame) {
            Ok(()) => missed = 0,
            Err(TrySendError::Disconnected(_)) => return,
            Err(TrySendError::Full(_)) => missed = missed.saturating_add(1),
        }
        due = (due + POLL).max(Instant::now());
    }
}
