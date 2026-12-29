//! The Manager: the one thread that knows everything. It puts together what
//! the readers hand over, keeps the histories, does what the user asks for
//! and gives the screen what it shows.
//!
//! It touches no file and waits for nobody: whatever takes time is done by
//! another thread, which tells it in the [`Inbox`]. Between two beats it
//! sleeps.

use std::sync::Arc;

use crossbeam_channel::{Receiver, Select, Sender, bounded};
use dgxtop_core::action::{Actor, StopRequest};
use dgxtop_core::clock::{TimeProvider, ms_to_ns, until};
use dgxtop_core::commands::{About, Command};
use dgxtop_core::config::Settings;
use dgxtop_core::entity::Entity;
use dgxtop_core::event::EventsView;
use dgxtop_core::event::figures::Moment as Figures;
use dgxtop_core::ports::{ControlCompletion, LogLevel, Logger};
use dgxtop_core::process_model::ProcessHistoryModel;
use dgxtop_core::reading::AdapterId;
use dgxtop_core::schedule::{Delivery, Schedule};
use dgxtop_core::snapshot::Host;
use dgxtop_core::users::UserNames;
use dgxtop_core::view::Severity;
use dgxtop_history::History;
use dgxtop_state::{Drawn, Trends};

use crate::black_box::{BlackBox, unix_ms};
use crate::history::{HistoryCharts, Present};
use crate::presentation::{Cells, Moment, charts, power_and_heat, run_request, view_model};
use crate::session::{Session, SessionHandle};
use crate::settings::{RunSettings, StartSettings};
use crate::shutdown::ShutdownTrigger;
use crate::telemetry::Telemetry;
use crate::watch::Watches;

/// What waits for the Manager at most, of the readers and of the workers.
const INBOX: usize = 64;
/// Items of one kind taken before the others have their turn.
const TURN: usize = 16;
/// Without anything new the ages on the screen still grow.
const AGE_FRAME_NS: u64 = ms_to_ns(1_100);

/// Where the readers and the workers leave what the Manager is to know. It
/// is made before the Manager, so they can start first.
#[derive(Debug)]
pub struct Inbox {
    deliveries: (Sender<Delivery>, Receiver<Delivery>),
    completions: (Sender<ControlCompletion>, Receiver<ControlCompletion>),
}

impl Default for Inbox {
    fn default() -> Self {
        Self {
            deliveries: bounded(INBOX),
            completions: bounded(INBOX),
        }
    }
}

impl Inbox {
    /// For the readers.
    #[must_use]
    pub fn deliveries(&self) -> Sender<Delivery> {
        self.deliveries.0.clone()
    }

    /// For those who save the settings and end processes.
    #[must_use]
    pub fn completions(&self) -> Sender<ControlCompletion> {
        self.completions.0.clone()
    }
}

/// What this run is about.
#[derive(Debug, Clone)]
pub struct ManagerSetup {
    pub host: Host,
    /// Those that have a reader.
    pub adapters: Vec<AdapterId>,
    pub settings: StartSettings,
    /// Who ends the processes the user asks to end.
    pub actor: Actor,
    /// The host's users, by whom a process is named (D-138).
    pub users: UserNames,
    /// Local time's offset from UTC, seconds east.
    pub utc_offset_s: i32,
}

/// What the Manager works with.
pub struct ManagerPorts {
    pub clock: Arc<dyn TimeProvider>,
    pub logger: Arc<dyn Logger>,
    pub inbox: Inbox,
    /// What the readers read.
    pub schedule: Arc<Schedule>,
    pub history: History,
    /// Has the followed processes looked at, after each new process table;
    /// `None` where they are not on this host (a replay).
    pub probe: Option<Sender<()>>,
    /// Takes the settings to save; `None` in a run that saves none.
    pub settings: Option<Sender<Settings>>,
    /// Ends processes.
    pub stops: Sender<StopRequest>,
    /// Writes down what the machine does; `None` for a recording.
    pub black_box: Option<Sender<Figures>>,
    /// Writes the package about the machine's errors; `None` for a
    /// recording.
    pub export: Option<Sender<()>>,
}

impl std::fmt::Debug for ManagerPorts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagerPorts")
            .finish_non_exhaustive()
    }
}

/// Construct it with [`Manager::new`], take its [`Manager::session`], then
/// call [`Manager::run`] on a thread of its own.
pub struct Manager {
    clock: Arc<dyn TimeProvider>,
    logger: Arc<dyn Logger>,
    inbox: Inbox,
    commands: Receiver<Command>,
    woken: Receiver<()>,
    shutdown: ShutdownTrigger,
    handle: SessionHandle,
    frame: Frame,
    probe: Option<Sender<()>>,
    /// The runs as the screen shows them.
    runs: Arc<ProcessHistoryModel>,
    charts: HistoryCharts,
    watches: Watches,
    black_box: BlackBox,
    events: Arc<EventsView>,
    power: Option<Arc<dgxtop_core::event::power::Trace>>,
    users: UserNames,
    utc_offset_s: i32,
    pub(crate) session: Session,
    pub(crate) telemetry: Telemetry,
    /// The last minutes of what the live charts draw.
    trends: Trends,
    pub(crate) history: History,
    pub(crate) settings: RunSettings,
    pub(crate) actor: Actor,
    pub(crate) stops: Sender<StopRequest>,
    pub(crate) export: Option<Sender<()>>,
}

/// The model the screen has.
#[derive(Debug, Default)]
struct Frame {
    /// Counts them.
    revision: u64,
    built_ns: u64,
    /// The columns it was built for.
    columns: u16,
    /// Something it shows has changed.
    is_outdated: bool,
}

impl std::fmt::Debug for Manager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Manager").finish_non_exhaustive()
    }
}

impl Manager {
    #[must_use]
    pub fn new(setup: ManagerSetup, ports: ManagerPorts) -> Self {
        let (shutdown, woken) = ShutdownTrigger::new();
        let (session, handle, commands) = Session::open(shutdown.clone());
        let settings = RunSettings::new(setup.settings, setup.actor.any_user, ports.settings);
        let charts = HistoryCharts::new(ports.history.clone(), setup.utc_offset_s);
        let manager = Self {
            trends: Trends::new(ports.schedule.grid()),
            telemetry: Telemetry::new(setup.host, &setup.adapters, ports.schedule),
            clock: ports.clock,
            logger: ports.logger,
            inbox: ports.inbox,
            commands,
            woken,
            shutdown,
            handle,
            frame: Frame {
                is_outdated: true,
                ..Frame::default()
            },
            probe: ports.probe,
            runs: Arc::default(),
            charts,
            watches: Watches::default(),
            black_box: BlackBox::new(ports.black_box),
            events: Arc::default(),
            power: None,
            users: setup.users,
            utc_offset_s: setup.utc_offset_s,
            session,
            history: ports.history,
            settings,
            actor: setup.actor,
            stops: ports.stops,
            export: ports.export,
        };
        if let Some(trouble) = manager.settings.trouble() {
            let trouble = trouble.to_owned();
            manager.tell(About::Setting, Severity::Warning, trouble);
        }
        manager
    }

    /// The screen's end: what it asks for goes in, what it shows comes out.
    #[must_use]
    pub fn session(&self) -> SessionHandle {
        self.handle.clone()
    }

    /// Stops the Manager from another thread, such as one that waits for a
    /// signal.
    #[must_use]
    pub fn shutdown_trigger(&self) -> ShutdownTrigger {
        self.shutdown.clone()
    }

    /// Works on the calling thread until the shutdown is asked for.
    pub fn run(mut self) {
        while self.turn() {
            self.wait();
        }
    }

    /// Does what there is to do; whether there will be more.
    pub(crate) fn turn(&mut self) -> bool {
        if self.shutdown.is_triggered() {
            self.shut_down();
            return false;
        }
        for _ in 0..TURN {
            let Ok(completion) = self.inbox.completions.1.try_recv() else {
                break;
            };
            self.on_completion(completion);
        }
        for _ in 0..TURN {
            let Ok(command) = self.commands.try_recv() else {
                break;
            };
            self.on_command(command);
        }
        let now_ns = self.clock.now_boot_ns();
        for _ in 0..TURN {
            let Ok(delivery) = self.inbox.deliveries.1.try_recv() else {
                break;
            };
            self.frame.is_outdated |= self.telemetry.take(delivery, now_ns);
        }
        if self.telemetry.settles_at().is_some_and(|at| at <= now_ns) {
            self.settle(now_ns);
        }
        if self.next_frame_ns() <= now_ns {
            self.publish(now_ns);
        }
        true
    }

    /// Sleeps until something arrives or is due. What is left over from the
    /// last turn is there already.
    fn wait(&self) {
        let due = [self.telemetry.settles_at(), Some(self.next_frame_ns())];
        let next_ns = due.into_iter().flatten().min().unwrap_or(0);
        let mut select = Select::new();
        select.recv(&self.inbox.completions.1);
        select.recv(&self.commands);
        select.recv(&self.inbox.deliveries.1);
        select.recv(&self.woken);
        let timeout = until(self.clock.now_boot_ns(), next_ns);
        select.ready_timeout(timeout).unwrap_or_default();
        self.woken.try_recv().unwrap_or_default();
    }

    /// What was asked before still happens: `F9`, `y`, `q` pressed at once
    /// ends the process. Nothing is waited for: what is not on disk yet
    /// belongs to the threads that keep the histories and the settings.
    fn shut_down(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            self.on_command(command);
        }
        self.session.end();
        let reason = self.shutdown.reason().unwrap_or_default();
        let line = format!("shutdown started: {reason}");
        self.logger.log(LogLevel::Info, "manager", &line);
    }

    /// Everything that was read together becomes one state of the host.
    fn settle(&mut self, now_ns: u64) {
        self.telemetry.settle(now_ns);
        let snapshot = self.telemetry.state().snapshot();
        self.trends.record(snapshot, now_ns);
        self.watches.observe(snapshot, now_ns);
        let utc_ms = unix_ms(self.clock.now_utc_ns());
        let (schedule, readers) = (self.telemetry.schedule(), self.telemetry.readers());
        self.black_box
            .observe(snapshot, schedule, readers, now_ns, utc_ms);
        self.charts.outdate();
        if self.history.record(snapshot)
            && let Some(probe) = &self.probe
        {
            // One still at work is asked again after the next table.
            probe.try_send(()).unwrap_or_default();
        }
        self.recall();
        self.frame.is_outdated = true;
    }

    /// The live charts begin with what was recorded before (D-174).
    fn recall(&mut self) {
        let snapshot = self.telemetry.state().snapshot();
        let mut pages = None;
        self.trends.recall(|drawn, window| {
            let pages = pages.get_or_insert_with(|| self.history.open());
            let bars = match drawn {
                Drawn::Series(series) => pages.bars(series, window),
                Drawn::Held(process, gpu) => {
                    let label = snapshot.entity(gpu).map(Entity::gpu_label);
                    pages.held_by(process, &label.unwrap_or_default(), window)
                }
            };
            (!pages.is_waiting()).then_some(bars)
        });
    }

    // ----- the screen -------------------------------------------------------

    pub(crate) fn take_power(&mut self, power: Arc<dgxtop_core::event::power::Trace>) {
        self.power = Some(power);
        self.frame.is_outdated = true;
    }

    pub(crate) fn take_events(&mut self, events: Arc<EventsView>) {
        self.events = events;
        self.frame.is_outdated = true;
    }

    /// The screen shows something that is no longer so.
    pub(crate) const fn outdate_frame(&mut self) {
        self.frame.is_outdated = true;
    }

    fn next_frame_ns(&self) -> u64 {
        if self.frame.is_outdated || self.frame.columns != self.session.columns() {
            0
        } else {
            self.frame.built_ns + AGE_FRAME_NS
        }
    }

    fn publish(&mut self, now_ns: u64) {
        self.follow_runs();
        self.frame = Frame {
            revision: self.frame.revision + 1,
            built_ns: now_ns,
            columns: self.session.columns(),
            is_outdated: false,
        };
        let columns = self.frame.columns;
        let (snapshot, trends) = (self.telemetry.state().snapshot(), &self.trends);
        let cells = Cells {
            snapshot,
            trends,
            now_ns,
        };
        let session = self.session.state();
        let interval_ms = self.settings.current().interval_ms;
        let present = Present::of(&*self.clock, interval_ms);
        let history = self.charts.view(session, columns, &present, |shown| {
            charts(&cells, session.view, shown)
        });
        let asked = run_request(session, columns, &present);
        let opened_run = self.charts.run(asked.as_ref(), &present, |gpus| {
            power_and_heat(&cells, gpus)
        });
        let model = view_model(&Moment {
            revision: self.frame.revision,
            now_ns,
            present,
            snapshot,
            trends,
            readers: self.telemetry.readers(),
            watched: &self.watches.told(),
            session,
            columns,
            settings: &self.settings,
            history: history.as_ref(),
            disk_history: &self.history.disk(),
            processes: &self.runs,
            opened_run,
            events: &self.events,
            power: self.power.as_ref(),
            users: &self.users,
            utc_offset_s: self.utc_offset_s,
        });
        self.session.publish(model);
    }

    /// Takes over what the Process History knows now. Its runs are followed
    /// also when they leave their GPU.
    fn follow_runs(&mut self) {
        let runs = self.history.runs();
        if Arc::ptr_eq(&runs, &self.runs) {
            return;
        }
        let live = runs.runs.iter().filter(|run| run.info.is_live());
        let live = live.map(|run| run.info.key.pid).collect();
        self.telemetry.follow_runs(live);
        self.runs = runs;
    }
}

impl Drop for Manager {
    /// Also while a panic unwinds the thread: the screen stops and gives
    /// the terminal back instead of showing what is no longer true.
    fn drop(&mut self) {
        self.session.end();
    }
}
