//! What asks dgxtop to end from outside.

use std::io;

use nix::sys::signal::Signal;
use signal_hook::iterator::Signals;

/// `kill`, `Ctrl+C` from another terminal and a terminal that goes away.
const ENDING: [Signal; 3] = [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP];

/// From now on these signals do not end dgxtop by themselves. The first one
/// calls `end` with its name, on a thread that sleeps until then; later ones
/// do nothing.
///
/// # Errors
///
/// Returns the operating system's error when it refuses the handlers or the
/// thread.
pub fn on_termination(end: impl FnOnce(&'static str) + Send + 'static) -> io::Result<()> {
    let mut signals = Signals::new(ENDING.map(|signal| signal as i32))?;
    std::thread::Builder::new()
        .name("signals".to_owned())
        .spawn(move || {
            if let Some(number) = signals.forever().next() {
                end(Signal::try_from(number).map_or("a signal", Signal::as_str));
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    use nix::sys::signal::raise;

    use super::*;

    #[test]
    fn the_first_signal_is_told_and_none_ends_the_program() {
        let (sender, told) = channel();
        on_termination(move |name| sender.send(name).unwrap()).unwrap();
        let wait = |ms| told.recv_timeout(Duration::from_millis(ms));
        assert_eq!(wait(20), Err(RecvTimeoutError::Timeout));
        raise(Signal::SIGHUP).unwrap();
        assert_eq!(wait(5_000), Ok("SIGHUP"));
        raise(Signal::SIGTERM).unwrap();
        assert_eq!(wait(5_000), Err(RecvTimeoutError::Disconnected));
    }
}
