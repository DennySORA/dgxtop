//! Worker threads behind a bounded queue.
//!
//! The threads are started once and never per job. A full queue refuses a
//! job, so its caller never waits. A job that panics ends alone. Stopping
//! waits a bounded time: a thread that is still busy is left behind.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{
    Receiver, RecvTimeoutError, SendTimeoutError, Sender, TrySendError, bounded, select,
};
use dgxtop_core::errors::InfraError;
use dgxtop_core::isolated::isolated;
use dgxtop_core::ports::{Dispatch, DispatchError};

/// The handle of a pool or an actor: every clone sends to the same threads.
pub struct PoolHandle<J> {
    shared: Arc<Shared<J>>,
}

struct Shared<J> {
    name: String,
    jobs: Sender<J>,
    stopped: Arc<AtomicBool>,
    /// Dropped to wake and end the idle workers.
    running: Mutex<Option<Sender<()>>>,
    /// Disconnected once every worker has ended.
    ended: Receiver<()>,
}

impl<J> Clone for PoolHandle<J> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<J> std::fmt::Debug for PoolHandle<J> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PoolHandle")
            .field("name", &self.shared.name)
            .finish_non_exhaustive()
    }
}

impl<J: Send> Dispatch<J> for PoolHandle<J> {
    fn try_dispatch(&self, job: J) -> Result<(), DispatchError> {
        if self.is_stopped() {
            return Err(DispatchError::Closed);
        }
        self.shared.jobs.try_send(job).map_err(|error| match error {
            TrySendError::Full(_) => DispatchError::Busy,
            TrySendError::Disconnected(_) => DispatchError::Closed,
        })
    }
}

impl<J: Send> PoolHandle<J> {
    /// Like [`Dispatch::try_dispatch`], but waits up to `timeout` for room:
    /// for a worker handing its result to an actor that never waits on it,
    /// so a momentarily full queue does not lose the result. Never for the
    /// Manager, which must not block.
    ///
    /// # Errors
    ///
    /// Returns a `DispatchError` when the worker is busy or closed, or its
    /// queue is full.
    pub fn dispatch_within(&self, job: J, timeout: Duration) -> Result<(), DispatchError> {
        if self.is_stopped() {
            return Err(DispatchError::Closed);
        }
        self.shared
            .jobs
            .send_timeout(job, timeout)
            .map_err(|error| match error {
                SendTimeoutError::Timeout(_) => DispatchError::Busy,
                SendTimeoutError::Disconnected(_) => DispatchError::Closed,
            })
    }
}

impl<J> PoolHandle<J> {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.shared.name
    }

    fn is_stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::Acquire)
    }

    /// Takes no more jobs, drops the waiting ones and ends the idle workers.
    pub fn close(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        self.shared
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// [`Self::close`], then waits for the workers at most `timeout`;
    /// whether all have ended.
    #[must_use = "a worker that is still busy may have to be told of"]
    pub fn stop(&self, timeout: Duration) -> bool {
        self.close();
        self.shared.ended.recv_timeout(timeout) != Err(RecvTimeoutError::Timeout)
    }
}

/// Starts `threads` workers that share one queue of `capacity` jobs.
///
/// # Errors
///
/// Returns an `InfraError` when the system starts no thread.
pub fn spawn_pool<J: Send + 'static>(
    name: &str,
    threads: usize,
    capacity: usize,
    handler: impl Fn(J) + Send + Sync + 'static,
) -> Result<PoolHandle<J>, InfraError> {
    let handler = Arc::new(handler);
    let workers = (0..threads.max(1))
        .map(|_| {
            let handler = Arc::clone(&handler);
            move |job: J| handler(job)
        })
        .collect();
    spawn_workers(name, capacity, workers)
}

/// Starts one worker that owns `state` and applies `handler` to each job.
/// After a job that panicked the state is as the handler left it.
///
/// # Errors
///
/// Returns an `InfraError` when the system starts no thread.
pub fn spawn_actor<S, J, H>(
    name: &str,
    capacity: usize,
    mut state: S,
    mut handler: H,
) -> Result<PoolHandle<J>, InfraError>
where
    S: Send + 'static,
    J: Send + 'static,
    H: FnMut(&mut S, J) + Send + 'static,
{
    spawn_workers(name, capacity, vec![move |job: J| handler(&mut state, job)])
}

fn spawn_workers<J, W>(
    name: &str,
    capacity: usize,
    workers: Vec<W>,
) -> Result<PoolHandle<J>, InfraError>
where
    J: Send + 'static,
    W: FnMut(J) + Send + 'static,
{
    let (jobs, waiting) = bounded(capacity.max(1));
    let (running, stop) = bounded::<()>(0);
    let (alive, ended) = bounded::<()>(0);
    let stopped = Arc::new(AtomicBool::new(false));
    for (index, mut work) in workers.into_iter().enumerate() {
        let (waiting, stop) = (waiting.clone(), stop.clone());
        let (stopped, alive) = (Arc::clone(&stopped), alive.clone());
        thread::Builder::new()
            .name(format!("{name}-{index}"))
            .spawn(move || {
                let _alive = alive;
                while let Some(job) = next_job(&waiting, &stop, &stopped) {
                    // The panic hook has told of it.
                    isolated(|| work(job)).unwrap_or_default();
                }
            })
            .map_err(|error| InfraError::from_io("queues.spawn_worker", &error))?;
    }
    Ok(PoolHandle {
        shared: Arc::new(Shared {
            name: name.to_owned(),
            jobs,
            stopped,
            running: Mutex::new(Some(running)),
            ended,
        }),
    })
}

/// Waits for a job; `None` once the pool is stopped or has no handle left.
fn next_job<J>(waiting: &Receiver<J>, stop: &Receiver<()>, stopped: &AtomicBool) -> Option<J> {
    let job = select! {
        recv(stop) -> _ => None,
        recv(waiting) -> job => job.ok(),
    };
    job.filter(|_| !stopped.load(Ordering::Acquire))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(5);

    /// An actor whose jobs start when it says so and end when they are let.
    fn gated(capacity: usize) -> (PoolHandle<u32>, Receiver<u32>, Sender<()>) {
        let (started, starts) = bounded(16);
        let (release, gate) = bounded(16);
        let actor = spawn_actor("gated", capacity, (), move |(): &mut (), job| {
            started.send(job).unwrap();
            gate.recv().unwrap();
        })
        .unwrap();
        (actor, starts, release)
    }

    #[test]
    fn a_full_queue_refuses_and_a_stopped_pool_is_closed() {
        let (actor, starts, release) = gated(1);
        actor.try_dispatch(1).unwrap();
        assert_eq!(starts.recv_timeout(LONG), Ok(1));
        actor.dispatch_within(2, Duration::ZERO).unwrap();
        assert_eq!(actor.try_dispatch(3), Err(DispatchError::Busy));
        let soon = Duration::from_millis(5);
        assert_eq!(actor.dispatch_within(3, soon), Err(DispatchError::Busy));
        release.send(()).unwrap();
        // Room as soon as the worker takes the next job.
        actor.dispatch_within(3, LONG).unwrap();
        release.send(()).unwrap();
        release.send(()).unwrap();
        assert_eq!(starts.recv_timeout(LONG), Ok(2));
        assert_eq!(starts.recv_timeout(LONG), Ok(3));
        assert!(actor.stop(LONG));
        assert_eq!(actor.try_dispatch(4), Err(DispatchError::Closed));
        assert_eq!(actor.dispatch_within(4, LONG), Err(DispatchError::Closed));
    }

    #[test]
    fn stopping_drops_what_waits_and_never_hangs_on_a_stuck_job() {
        let (actor, starts, release) = gated(4);
        actor.try_dispatch(1).unwrap();
        assert_eq!(starts.recv_timeout(LONG), Ok(1));
        actor.try_dispatch(2).unwrap();
        assert!(!actor.stop(Duration::from_millis(20)), "one job is stuck");
        release.send(()).unwrap();
        assert!(actor.stop(LONG));
        assert!(starts.try_recv().is_err(), "the waiting job never ran");
    }

    #[test]
    fn a_panic_ends_its_job_alone_and_every_worker_of_a_pool_works() {
        let (results, sums) = bounded(16);
        let actor = spawn_actor("actor", 8, 0u32, move |total: &mut u32, job: u32| {
            assert!(job != 99, "poison job");
            *total += job;
            results.send(*total).unwrap();
        })
        .unwrap();
        for job in [1, 99, 2] {
            actor.try_dispatch(job).unwrap();
        }
        assert_eq!(sums.recv_timeout(LONG), Ok(1));
        assert_eq!(sums.recv_timeout(LONG), Ok(3));

        let (started, starts) = bounded(3);
        let (release, gate) = bounded::<()>(0);
        let pool = spawn_pool("pool", 3, 3, move |job: u32| {
            started.send(job).unwrap();
            gate.recv().unwrap_or_default();
        })
        .unwrap();
        for job in 0..3 {
            pool.try_dispatch(job).unwrap();
        }
        for _ in 0..3 {
            starts.recv_timeout(LONG).expect("all three run at once");
        }
        drop(release);
        assert!(pool.stop(LONG));
    }
}
