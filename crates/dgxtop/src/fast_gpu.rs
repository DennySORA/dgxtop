//! Collect short NVML power bursts without tying the host recorder to the
//! driver. Only this worker waits for the isolated reader.

use std::io;
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, TrySendError};
use dgxtop_core::event::power::Frame;
use dgxtop_core::schedule::Schedule;
use dgxtop_runtime::readers::PowerChild;

use crate::events::now_ms;

const PERIOD: Duration = Duration::from_millis(50);
const STARTUP: Duration = Duration::from_secs(10);
const READING: Duration = Duration::from_secs(2);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

fn missing(why: impl std::fmt::Display) -> Frame {
    Frame {
        at_ms: now_ms(),
        issues: vec![format!("GPU power: {why}")],
        ..Frame::default()
    }
}

/// Poll in short slices so even a child stuck in a GPU call sees a stop
/// request promptly. The request on the pipe stays the same throughout.
fn read(
    child: &mut PowerChild,
    schedule: &Schedule,
    patience: Duration,
) -> io::Result<Option<Frame>> {
    let until = Instant::now() + patience;
    while Instant::now() < until {
        if let Some(frame) = child.read_until(until.min(Instant::now() + PERIOD))? {
            return Ok(Some(frame));
        }
        let look = schedule.look(0);
        if look.is_stopped || !look.wanted.gpus {
            return Ok(None);
        }
    }
    Err(io::Error::other("driver timed out"))
}

/// Keep one child at most. A disabled GPU setting releases the driver and a
/// slow recorder never stalls the next poll.
pub(crate) fn run(schedule: &Schedule, out: &Sender<Frame>) {
    let mut child = PowerChild::default();
    let mut patience = STARTUP;
    let mut pause = FIRST_PAUSE;
    let mut due = Instant::now();
    let mut missed = 0_u64;
    loop {
        let look = schedule.look(0);
        if look.is_stopped {
            break;
        }
        let mut frame = if !look.wanted.gpus {
            child.stop();
            patience = STARTUP;
            pause = FIRST_PAUSE;
            due = Instant::now();
            missing("disabled in settings")
        } else if Instant::now() < due {
            schedule.wait(look.edition, due.saturating_duration_since(Instant::now()));
            continue;
        } else {
            match read(&mut child, schedule, patience) {
                Ok(Some(frame)) => {
                    patience = READING;
                    pause = FIRST_PAUSE;
                    // Skip missed beats instead of replaying them in a burst.
                    due = (due + PERIOD).max(Instant::now());
                    frame
                }
                Ok(None) => continue,
                Err(why) => {
                    child.stop();
                    patience = STARTUP;
                    due = Instant::now() + pause;
                    let seconds = pause.as_secs();
                    pause = LONGEST_PAUSE.min(pause * 2);
                    missing(format_args!("{why}, retry in {seconds} s"))
                }
            }
        };
        if missed > 0 {
            frame.issues.push(format!(
                "GPU power: {missed} polls lost to recorder backlog"
            ));
        }
        match out.try_send(frame) {
            Ok(()) => missed = 0,
            Err(TrySendError::Disconnected(_)) => break,
            Err(TrySendError::Full(_)) => missed = missed.saturating_add(1),
        }
        if !look.wanted.gpus {
            schedule.wait(look.edition, FIRST_PAUSE);
        }
    }
}
