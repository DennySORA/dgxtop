//! The two ends of the screen's session: the handle the screen holds and
//! what the Manager keeps to answer it.
//!
//! Commands and results cross on bounded channels and neither end ever
//! waits: a full command queue refuses the next command. Of the projections
//! only the newest waits to be taken. Asking to stop goes past the queue.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use dgxtop_core::commands::{Command, CommandResult};
use dgxtop_core::ports::{DispatchError, SessionPort, Wake};
use dgxtop_core::view::{ProjectionSlot, ViewModel};

use crate::shutdown::ShutdownSignal;

/// Commands waiting for the control thread at most.
const COMMAND_QUEUE: usize = 128;
/// Results waiting for the screen at most; it takes them with every look.
const RESULT_QUEUE: usize = 128;
/// Viewport assumed until the screen reports its size, and in a terminal that
/// knows none.
const DEFAULT_VIEWPORT: (u16, u16) = (80, 24);

/// What both ends see.
#[derive(Default)]
struct Shared {
    projection: ProjectionSlot,
    viewport: Viewport,
    shutdown_requested: AtomicBool,
    /// How the screen is told that something arrived; nothing until it says
    /// how (a headless run never does).
    frontend: OnceLock<Arc<dyn Wake>>,
}

/// Columns and rows of the terminal, written as one; zero while unknown.
#[derive(Default)]
struct Viewport(AtomicU32);

impl Viewport {
    fn store(&self, (columns, rows): (u16, u16)) {
        let packed = (u32::from(columns) << 16) | u32::from(rows);
        self.0.store(packed, Ordering::Release);
    }

    fn load(&self) -> (u16, u16) {
        let packed = self.0.load(Ordering::Acquire);
        let half = |value: u32| u16::try_from(value & 0xFFFF).unwrap_or(u16::MAX);
        match (half(packed >> 16), half(packed)) {
            (0, _) | (_, 0) => DEFAULT_VIEWPORT,
            known => known,
        }
    }
}

/// The Manager's end.
pub(crate) struct Session {
    shared: Arc<Shared>,
    results: Sender<CommandResult>,
}

impl Session {
    /// Both ends and the queue the control thread takes commands from.
    pub(crate) fn open(shutdown: Arc<ShutdownSignal>) -> (Self, SessionHandle, Receiver<Command>) {
        let (command_sender, commands) = bounded(COMMAND_QUEUE);
        let (result_sender, results) = bounded(RESULT_QUEUE);
        let shared = Arc::new(Shared::default());
        let session = Self {
            shared: Arc::clone(&shared),
            results: result_sender,
        };
        let handle = SessionHandle {
            shared,
            commands: command_sender,
            results,
            shutdown,
        };
        (session, handle, commands)
    }

    /// Tells the screen what became of a command. A screen that takes none
    /// loses the ones past the queue: the oldest say it first.
    pub(crate) fn tell(&self, result: CommandResult) {
        self.results.try_send(result).unwrap_or_default();
        self.wake();
    }

    pub(crate) fn publish(&self, projection: Arc<ViewModel>) {
        self.shared.projection.publish(projection);
        self.wake();
    }

    /// Drops the pending projection so a replacement never needs room for
    /// both at once (its bytes are released before the next reservation).
    pub(crate) fn discard_pending_projection(&self) {
        drop(self.shared.projection.take());
    }

    /// Columns and rows of the terminal.
    pub(crate) fn viewport(&self) -> (u16, u16) {
        self.shared.viewport.load()
    }

    /// The Manager stops, and the screen with it.
    pub(crate) fn end(&self) {
        self.shared
            .shutdown_requested
            .store(true, Ordering::Release);
        self.wake();
    }

    fn wake(&self) {
        if let Some(frontend) = self.shared.frontend.get() {
            frontend.wake();
        }
    }
}

/// The screen's end; clones are the same session.
#[derive(Clone)]
pub struct SessionHandle {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    results: Receiver<CommandResult>,
    shutdown: Arc<ShutdownSignal>,
}

impl fmt::Debug for SessionHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionHandle")
            .finish_non_exhaustive()
    }
}

impl SessionPort for SessionHandle {
    fn wake_with(&self, wake: Arc<dyn Wake>) {
        // What arrived before is found by the screen's first look.
        self.shared.frontend.get_or_init(|| wake);
    }

    fn submit(&self, command: Command) -> Result<(), DispatchError> {
        self.commands
            .try_send(command)
            .map_err(|error| match error {
                TrySendError::Full(_) => DispatchError::Busy,
                TrySendError::Disconnected(_) => DispatchError::Closed,
            })
    }

    fn take_projection(&self) -> Option<Arc<ViewModel>> {
        self.shared.projection.take()
    }

    fn drain_results(&self, max: usize) -> Vec<CommandResult> {
        self.results.try_iter().take(max).collect()
    }

    fn request_shutdown(&self, reason: &str) {
        self.shutdown.request(reason);
    }

    fn shutdown_requested(&self) -> bool {
        self.shared.shutdown_requested.load(Ordering::Acquire)
    }

    fn set_viewport(&self, columns: u16, rows: u16) {
        self.shared.viewport.store((columns, rows));
        // The control thread sleeps until its next deadline, which is not
        // what a resized screen waits for.
        self.shutdown.wake();
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::commands::About;
    use dgxtop_core::view::{BannerLevel, SessionState};

    use super::*;

    struct Fixture {
        session: Session,
        handle: SessionHandle,
        commands: Receiver<Command>,
        control_wake: Receiver<()>,
        shutdown: Arc<ShutdownSignal>,
    }

    fn fixture() -> Fixture {
        let (wake, control_wake) = bounded(1);
        let shutdown = Arc::new(ShutdownSignal::new(wake));
        let (session, handle, commands) = Session::open(Arc::clone(&shutdown));
        Fixture {
            session,
            handle,
            commands,
            control_wake,
            shutdown,
        }
    }

    fn show() -> Command {
        Command::Show(SessionState::default())
    }

    fn told(text: String) -> CommandResult {
        CommandResult {
            about: About::Setting,
            level: BannerLevel::Info,
            text,
        }
    }

    /// Neither end waits for the other: a full queue refuses the next
    /// command, and results nobody takes are bounded.
    #[test]
    fn a_full_queue_refuses_and_never_blocks() {
        let fixture = fixture();
        for _ in 0..COMMAND_QUEUE {
            fixture.handle.submit(show()).unwrap();
        }
        assert_eq!(fixture.handle.submit(show()), Err(DispatchError::Busy));
        assert_eq!(fixture.commands.try_iter().count(), COMMAND_QUEUE);
        for index in 0..=RESULT_QUEUE {
            fixture.session.tell(told(index.to_string()));
        }
        assert_eq!(fixture.handle.drain_results(1), [told("0".to_owned())]);
        assert_eq!(
            fixture.handle.drain_results(usize::MAX).len(),
            RESULT_QUEUE - 1
        );
        drop(fixture.commands);
        assert_eq!(fixture.handle.submit(show()), Err(DispatchError::Closed));
    }

    /// The control thread sleeps until its next deadline, so a resize wakes
    /// it; that asks for no stop.
    #[test]
    fn a_resize_wakes_the_control_thread() {
        let fixture = fixture();
        assert_eq!(fixture.session.viewport(), DEFAULT_VIEWPORT);
        assert!(fixture.control_wake.try_recv().is_err());
        fixture.handle.set_viewport(0, 0);
        assert_eq!(fixture.session.viewport(), DEFAULT_VIEWPORT);
        fixture.handle.set_viewport(132, 43);
        assert_eq!(fixture.session.viewport(), (132, 43));
        assert!(fixture.control_wake.try_recv().is_ok());
        assert!(!fixture.shutdown.is_requested());
    }

    /// Asking to stop never waits behind commands.
    #[test]
    fn a_stop_goes_past_a_full_queue() {
        let fixture = fixture();
        while fixture.handle.submit(show()).is_ok() {}
        fixture.handle.request_shutdown("user");
        assert!(fixture.shutdown.is_requested());
        assert!(fixture.control_wake.try_recv().is_ok());
        fixture.handle.request_shutdown("again");
        assert_eq!(fixture.shutdown.reason(), "user");
        assert!(!fixture.handle.shutdown_requested());
        fixture.session.end();
        assert!(fixture.handle.shutdown_requested());
    }

    /// The screen is woken for everything it takes: a result, a projection
    /// and the Manager's stop.
    #[test]
    fn whatever_arrives_wakes_the_screen() {
        struct Counter(AtomicU32);
        impl Wake for Counter {
            fn wake(&self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let fixture = fixture();
        let counter = Arc::new(Counter(AtomicU32::new(0)));
        fixture.session.tell(told("before".to_owned()));
        fixture
            .handle
            .wake_with(Arc::clone(&counter) as Arc<dyn Wake>);
        let model = crate::test_support::empty_model(7);
        fixture.session.tell(told("after".to_owned()));
        fixture.session.publish(Arc::new(model));
        fixture.session.end();
        assert_eq!(counter.0.load(Ordering::Relaxed), 3);
        assert_eq!(fixture.handle.take_projection().unwrap().frame_revision, 7);
        assert!(fixture.handle.take_projection().is_none());
    }
}
