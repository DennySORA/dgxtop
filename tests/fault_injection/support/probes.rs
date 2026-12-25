//! Process-level probes shared by every scenario: the suite-wide serial
//! lock and bounded polling.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Poll step of [`wait_until`].
const POLL_STEP: Duration = Duration::from_millis(5);

/// Serializes the scenarios: they bound times, so two of them must never
/// overlap.
pub fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Polls `condition` until it holds; panics with `what` after `timeout`.
pub fn wait_until(what: &str, timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "timed out after {timeout:?} waiting for {what}"
        );
        std::thread::sleep(POLL_STEP);
    }
}

pub fn own_pid() -> i32 {
    i32::try_from(std::process::id()).expect("pid fits i32")
}
