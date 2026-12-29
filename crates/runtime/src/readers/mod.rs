//! One thread per adapter, which reads at its own pace.
//!
//! The engine says what it wants in a [`Schedule`]; each reader looks at it,
//! asks its adapter whenever something of that is due and hands over what it
//! gave. Between two beats it sleeps.
//!
//! Most adapters are plain reads of `/proc` and `/sys` and work in the
//! reader's thread. A driver or a dead mount can hang in the kernel or take
//! its whole process along: such an adapter has a process of its own, which
//! is ended and started again when it breaks.

mod child;
mod reader;
mod rhythm;
mod serve;

use std::io;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::Logger;
use dgxtop_core::reading::{Adapter, AdapterId};
use dgxtop_core::schedule::{Delivery, Schedule};

use self::child::Process;
use self::reader::{Reader, Surroundings};

pub use self::child::{CHILD_OPTION, POWER_HOST, PowerChild};
pub use self::serve::{serve, serve_power};

/// Where an adapter works.
pub enum Place {
    /// In the reader's thread.
    Here(Box<dyn Adapter>),
    /// In a process of its own: this program, started with
    /// [`CHILD_OPTION`], which calls [`serve`].
    Child,
}

impl std::fmt::Debug for Place {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Here(_) => "Here",
            Self::Child => "Child",
        })
    }
}

/// The readers of a run. Dropped, they end without anybody waiting for them.
#[derive(Debug)]
pub struct Readers {
    schedule: Arc<Schedule>,
    processes: Vec<Arc<Process>>,
    /// Closed once every reader has ended.
    ended: Receiver<()>,
}

impl Readers {
    /// Starts a reader for each adapter, all at once. They read what
    /// `schedule` wants until it is stopped.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it starts no thread.
    pub fn start(
        readers: Vec<(AdapterId, Place)>,
        schedule: Arc<Schedule>,
        deliveries: Sender<Delivery>,
        clock: Arc<dyn TimeProvider>,
        logger: Arc<dyn Logger>,
    ) -> io::Result<Self> {
        let started_ns = clock.now_boot_ns();
        let around = Surroundings {
            schedule: Arc::clone(&schedule),
            deliveries,
            clock,
            logger,
            started_ns,
        };
        let (alive, ended) = bounded::<()>(0);
        // Dropped on the way out, it ends the ones that did start.
        let mut started = Self {
            schedule,
            processes: Vec::new(),
            ended,
        };
        for (adapter, place) in readers {
            let process = Arc::new(Process::default());
            started.processes.push(Arc::clone(&process));
            let reader = Reader::new(adapter, place, process, around.clone());
            let alive = alive.clone();
            thread::Builder::new()
                .name(format!("read-{}", adapter.name()))
                .spawn(move || {
                    let _alive = alive;
                    reader.run();
                })?;
        }
        Ok(started)
    }

    /// Ends the readers and the processes of their adapters, and waits for
    /// them for `patience` at most: one that hangs in the kernel is left.
    pub fn stop(self, patience: Duration) {
        self.end();
        // It is closed when the last one has ended: nothing is ever sent.
        self.ended.recv_timeout(patience).unwrap_or_default();
    }

    /// The processes only read, so they have nothing to finish. A reader
    /// that starts one just now finds the schedule stopped.
    fn end(&self) {
        self.schedule.stop();
        for process in &self.processes {
            process.kill();
        }
    }
}

impl Drop for Readers {
    fn drop(&mut self) {
        self.end();
    }
}
