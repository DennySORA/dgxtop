//! One thread per adapter.
//!
//! The thread takes the Manager's question, asks its adapter, sends the
//! answer and says how the adapter stands. Most adapters are plain reads of
//! /proc and /sys and run in the thread itself. A driver or a dead mount can
//! hang in the kernel or take its whole process along: such an adapter runs
//! in a child process that is killed and started again when it breaks.

mod child;
mod reader;
mod serve;
mod wire;

use std::io;
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Sender, TrySendError, bounded};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::AdapterId;
use dgxtop_core::ports::{
    AdapterJob, Dispatch, DispatchError, IngestionCompletion, Logger, TelemetryPort,
};
use dgxtop_core::view::{HostState, HostStatus};

use self::reader::{Reader, Shared};

pub use self::child::{ChildProcess, StartedChild, start_child};
pub use self::serve::{become_child, serve};

/// Builds an adapter in the thread of its reader.
pub type BuildAdapter = Box<dyn Fn() -> Result<Box<dyn TelemetryPort>, String> + Send>;
/// Starts the child process that runs an adapter.
pub type StartChild = Box<dyn Fn() -> io::Result<StartedChild> + Send>;

/// Where an adapter runs. Either is called again after the adapter broke.
pub enum Source {
    Thread(BuildAdapter),
    Child(StartChild),
}

impl std::fmt::Debug for Source {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Thread(_) => "Thread",
            Self::Child(_) => "Child",
        })
    }
}

/// The readers of a run. Their threads end with the last clone.
#[derive(Debug, Clone)]
pub struct Readers {
    handles: Arc<[Handle]>,
    completions: Sender<IngestionCompletion>,
}

#[derive(Debug)]
struct Handle {
    adapter_id: AdapterId,
    jobs: Sender<AdapterJob>,
    shared: Arc<Shared>,
}

impl Readers {
    /// Starts the threads, and with them the adapters, all at once.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it starts no thread.
    pub fn start(
        sources: Vec<(AdapterId, Source)>,
        completions: Sender<IngestionCompletion>,
        clock: &Arc<dyn TimeProvider>,
        logger: &Arc<dyn Logger>,
    ) -> io::Result<Self> {
        let handles = sources
            .into_iter()
            .map(|(adapter_id, source)| {
                // One question may wait while the thread still sends the
                // answer to the last one.
                let (jobs, questions) = bounded(1);
                let shared = Arc::new(Shared::new(&adapter_id));
                let reader = Reader {
                    adapter_id: adapter_id.clone(),
                    source,
                    jobs: questions,
                    shared: Arc::clone(&shared),
                    completions: completions.clone(),
                    clock: Arc::clone(clock),
                    logger: Arc::clone(logger),
                };
                thread::Builder::new()
                    .name(format!("read-{adapter_id}"))
                    .spawn(move || reader.run())?;
                Ok(Handle {
                    adapter_id,
                    jobs,
                    shared,
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            handles,
            completions,
        })
    }

    #[must_use]
    pub fn statuses(&self) -> Vec<HostStatus> {
        self.handles
            .iter()
            .map(|handle| handle.shared.status())
            .collect()
    }

    /// Kills the children. They only read, so they have nothing to finish
    /// and nobody waits for them.
    pub fn stop(&self) {
        for handle in &*self.handles {
            handle.shared.stop();
        }
    }
}

impl Dispatch<AdapterJob> for Readers {
    fn try_dispatch(&self, job: AdapterJob) -> Result<(), DispatchError> {
        let adapter_id = match &job {
            AdapterJob::Read(plan) => &plan.adapter_id,
            AdapterJob::Discover(request) => &request.adapter_id,
        };
        let handle = self
            .handles
            .iter()
            .find(|handle| handle.adapter_id == *adapter_id)
            .ok_or(DispatchError::Closed)?;
        handle.jobs.try_send(job).map_err(|error| match error {
            TrySendError::Disconnected(_) => DispatchError::Closed,
            TrySendError::Full(_) => {
                // The thread has not taken the last question, long after
                // its deadline: it hangs in a read and cannot say so itself.
                let status = handle.shared.change(|status| {
                    status.state = HostState::Degraded;
                    status.detail = Some("still busy with an earlier question".to_owned());
                });
                if let Some(status) = status {
                    self.completions
                        .try_send(IngestionCompletion::HostStatus(status))
                        .unwrap_or_default();
                }
                DispatchError::Busy
            }
        })
    }
}
