//! The request to stop, which waits behind no command.

use std::sync::{Arc, OnceLock};

use crossbeam_channel::{Receiver, Sender, bounded};
use dgxtop_core::text::sanitize_display;

/// Longest reason kept.
const MAX_REASON_BYTES: usize = 256;

/// Stops the Manager from any thread; clones stop the same one.
#[derive(Debug, Clone)]
pub struct ShutdownTrigger(Arc<Request>);

#[derive(Debug)]
struct Request {
    /// The first one asked for.
    reason: OnceLock<String>,
    wake: Sender<()>,
}

impl ShutdownTrigger {
    /// The trigger, and what the Manager sleeps on beside its other inputs.
    pub(crate) fn new() -> (Self, Receiver<()>) {
        let (wake, woken) = bounded(1);
        let request = Request {
            reason: OnceLock::new(),
            wake,
        };
        (Self(Arc::new(request)), woken)
    }

    /// Asks the Manager to stop, without waiting for it.
    pub fn trigger(&self, reason: &str) {
        let reason = || sanitize_display(reason, MAX_REASON_BYTES);
        self.0.reason.get_or_init(reason);
        self.wake();
    }

    #[must_use]
    pub fn is_triggered(&self) -> bool {
        self.reason().is_some()
    }

    /// Why, once it is asked for.
    pub(crate) fn reason(&self) -> Option<&str> {
        self.0.reason.get().map(String::as_str)
    }

    /// Has the Manager look around. One that will do so anyway is not asked
    /// twice.
    pub(crate) fn wake(&self) {
        self.0.wake.try_send(()).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_reason_counts_and_wakes() {
        let (trigger, woken) = ShutdownTrigger::new();
        assert!(!trigger.is_triggered());
        trigger.trigger("signal\u{1b}[2J SIGTERM");
        trigger.trigger("second");
        assert_eq!(trigger.reason(), Some("signal SIGTERM"));
        // However often it was asked, one look answers all.
        assert_eq!(woken.try_iter().count(), 1);
    }
}
