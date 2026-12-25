//! A thread beside the screen, which ends by itself when nobody needs it
//! any more, and how the end of dgxtop waits for that.

use std::convert::Infallible;
use std::io;
use std::thread;
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, bounded};

pub(super) struct Worker {
    name: &'static str,
    /// Closed when it has ended: nothing is ever sent.
    ended: Receiver<Infallible>,
}

impl Worker {
    /// Does `work` on a thread called `name`.
    pub(super) fn start(
        name: &'static str,
        work: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        let (running, ended) = bounded(0);
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _running: Sender<Infallible> = running;
                work();
            })?;
        Ok(Self { name, ended })
    }

    pub(super) const fn name(&self) -> &'static str {
        self.name
    }

    /// Whether it has ended, waiting for that `until` at the latest.
    pub(super) fn has_ended(&self, until: Instant) -> bool {
        self.ended
            .recv_deadline(until)
            .is_err_and(|error| error.is_disconnected())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_worker_is_waited_for_and_not_for_ever() {
        let (stop, stopped) = bounded::<()>(0);
        let worker = Worker::start("test", move || {
            stopped.recv().unwrap_or_default();
            panic!("however it ends");
        })
        .unwrap();
        assert!(!worker.has_ended(Instant::now() + Duration::from_millis(20)));
        drop(stop);
        assert!(worker.has_ended(Instant::now() + Duration::from_secs(20)));
        assert!(worker.has_ended(Instant::now()));
    }
}
