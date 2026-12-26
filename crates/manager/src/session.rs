//! The two ends of the screen's session: the handle the screen holds, and
//! what the Manager keeps to answer it.
//!
//! Commands and results cross on bounded channels and neither end ever
//! waits: a full command queue refuses the next command. Of the models only
//! the newest waits to be taken. The request to stop goes past the queue.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use dgxtop_core::bars::Stretch;
use dgxtop_core::commands::{Command, CommandResult, MAX_FILTER_BYTES};
use dgxtop_core::ports::{Refused, SessionPort, Wake};
use dgxtop_core::text::sanitize_display;
use dgxtop_core::view::{ProjectionSlot, SessionState, ViewModel};

use crate::shutdown::ShutdownTrigger;

/// Commands waiting for the Manager at most.
const COMMAND_QUEUE: usize = 128;
/// Results waiting for the screen at most; it takes them with every look.
const RESULT_QUEUE: usize = 128;
/// Columns assumed until the screen tells them, and of a terminal that knows
/// none.
const DEFAULT_COLUMNS: u16 = 80;

/// What both ends see.
#[derive(Default)]
struct Shared {
    model: ProjectionSlot,
    /// Zero while unknown.
    columns: AtomicU16,
    has_ended: AtomicBool,
    /// How the screen is told that something arrived; nothing until it says
    /// how.
    screen: OnceLock<Arc<dyn Wake>>,
}

/// The Manager's end, and what the screen asked to see.
pub(crate) struct Session {
    shared: Arc<Shared>,
    results: Sender<CommandResult>,
    state: SessionState,
}

impl Session {
    /// Both ends and the queue the Manager takes commands from.
    pub(crate) fn open(shutdown: ShutdownTrigger) -> (Self, SessionHandle, Receiver<Command>) {
        let (command_sender, commands) = bounded(COMMAND_QUEUE);
        let (result_sender, results) = bounded(RESULT_QUEUE);
        let shared = Arc::new(Shared::default());
        let session = Self {
            shared: Arc::clone(&shared),
            results: result_sender,
            state: SessionState::default(),
        };
        let handle = SessionHandle {
            shared,
            commands: command_sender,
            results,
            shutdown,
        };
        (session, handle, commands)
    }

    pub(crate) const fn state(&self) -> &SessionState {
        &self.state
    }

    /// Shows what the user asked for.
    pub(crate) fn show(&mut self, asked: SessionState) {
        self.state = SessionState {
            filter: sanitize_display(&asked.filter, MAX_FILTER_BYTES),
            charts: Stretch {
                bar: asked.charts.bar.of_the_machine(),
                ..asked.charts
            },
            ..asked
        };
    }

    /// Tells the screen what became of a command. One that takes none loses
    /// those past the queue: the oldest say it first.
    pub(crate) fn tell(&self, result: CommandResult) {
        self.results.try_send(result).unwrap_or_default();
        self.wake();
    }

    pub(crate) fn publish(&self, model: ViewModel) {
        self.shared.model.publish(Arc::new(model));
        self.wake();
    }

    /// Of the terminal.
    pub(crate) fn columns(&self) -> u16 {
        match self.shared.columns.load(Ordering::Acquire) {
            0 => DEFAULT_COLUMNS,
            columns => columns,
        }
    }

    /// The Manager stops, and the screen with it.
    pub(crate) fn end(&self) {
        self.shared.has_ended.store(true, Ordering::Release);
        self.wake();
    }

    fn wake(&self) {
        if let Some(screen) = self.shared.screen.get() {
            screen.wake();
        }
    }
}

/// The screen's end; clones are the same session.
#[derive(Clone)]
pub struct SessionHandle {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    results: Receiver<CommandResult>,
    shutdown: ShutdownTrigger,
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
        self.shared.screen.get_or_init(|| wake);
    }

    fn submit(&self, command: Command) -> Result<(), Refused> {
        let sent = self.commands.try_send(command);
        sent.map_err(|error| match error {
            TrySendError::Full(_) => Refused::Busy,
            TrySendError::Disconnected(_) => Refused::Stopped,
        })
    }

    fn take_model(&self) -> Option<Arc<ViewModel>> {
        self.shared.model.take()
    }

    fn drain_results(&self, max: usize) -> Vec<CommandResult> {
        self.results.try_iter().take(max).collect()
    }

    fn request_shutdown(&self, reason: &str) {
        self.shutdown.trigger(reason);
    }

    fn shutdown_requested(&self) -> bool {
        self.shared.has_ended.load(Ordering::Acquire)
    }

    fn set_columns(&self, columns: u16) {
        self.shared.columns.store(columns, Ordering::Release);
        // A resized screen does not wait for the next readings.
        self.shutdown.wake();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use dgxtop_core::bars::BarSize;
    use dgxtop_core::commands::{About, ViewKind};
    use dgxtop_core::view::BannerLevel;

    use super::*;
    use crate::presentation::testkit::Stage;
    use crate::presentation::view_model;

    fn told(text: &str) -> CommandResult {
        CommandResult {
            about: About::Setting,
            level: BannerLevel::Info,
            text: text.to_owned(),
        }
    }

    /// Neither end waits for the other, and one that is gone is told apart
    /// from one that is busy.
    #[test]
    fn a_full_queue_refuses_and_never_blocks() {
        let (shutdown, _woken) = ShutdownTrigger::new();
        let (session, handle, commands) = Session::open(shutdown);
        let show = || Command::Show(SessionState::default());
        for _ in 0..COMMAND_QUEUE {
            handle.submit(show()).unwrap();
        }
        assert_eq!(handle.submit(show()), Err(Refused::Busy));
        drop(commands);
        assert_eq!(handle.submit(show()), Err(Refused::Stopped));

        for _ in 0..RESULT_QUEUE {
            session.tell(told("first"));
        }
        session.tell(told("lost"));
        let results = handle.drain_results(usize::MAX);
        assert_eq!(results, vec![told("first"); RESULT_QUEUE]);
    }

    #[derive(Default)]
    struct Wakes(AtomicUsize);

    impl Wake for Wakes {
        fn wake(&self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whatever there is for the screen ends its wait, and what the screen
    /// needs of the Manager ends the Manager's.
    #[test]
    fn each_end_wakes_the_other() {
        let (shutdown, woken) = ShutdownTrigger::new();
        let (session, handle, _commands) = Session::open(shutdown.clone());
        let wakes = Arc::new(Wakes::default());
        session.tell(told("before the screen listens"));
        handle.wake_with(Arc::clone(&wakes) as Arc<dyn Wake>);
        assert_eq!(handle.drain_results(8).len(), 1);

        session.publish(view_model(&Stage::new().moment()));
        session.tell(told("done"));
        assert!(!handle.shutdown_requested());
        session.end();
        assert!(handle.shutdown_requested());
        assert_eq!(wakes.0.load(Ordering::Relaxed), 3);
        assert!(handle.take_model().is_some());
        assert!(handle.take_model().is_none());

        assert_eq!(session.columns(), DEFAULT_COLUMNS);
        handle.set_columns(213);
        assert!(woken.try_recv().is_ok());
        assert_eq!(session.columns(), 213);
        handle.request_shutdown("quit");
        assert!(woken.try_recv().is_ok());
        assert_eq!(shutdown.reason(), Some("quit"));
    }

    /// What the user asks for shows cleaned of what a terminal would act on.
    #[test]
    fn what_was_asked_for_shows() {
        let (shutdown, _woken) = ShutdownTrigger::new();
        let (mut session, _handle, _commands) = Session::open(shutdown);
        let of = |bar| Stretch {
            bar,
            until_s: Some(7),
        };
        session.show(SessionState {
            view: ViewKind::History,
            filter: "Comfy\u{1b}[31m".to_owned(),
            charts: of(BarSize::Auto),
            run: of(BarSize::EighteenHours),
            ..SessionState::default()
        });
        let state = session.state();
        assert_eq!((state.view, &*state.filter), (ViewKind::History, "Comfy"));
        assert_eq!(state.charts, of(BarSize::OneMinute), "never auto");
        assert_eq!(state.run, of(BarSize::EighteenHours));
    }
}
