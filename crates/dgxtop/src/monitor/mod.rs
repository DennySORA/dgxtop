//! The monitor: the screen and everything behind it.
//!
//! The readers hand what they read to the Manager, which gives the screen
//! what it shows. A few threads beside it do what takes time: they keep the
//! history in its file, save the settings, look at the followed processes
//! and end those the user asks to end.
//!
//! ```text
//! readers ──> Manager <──> screen
//!               │ ▲
//!               ▼ │
//!    settings, stops, probe, history
//! ```

mod events;
mod power;
pub use self::power::print_power;
mod settings;
mod stops;
mod timeline;
mod worker;

use std::convert::Infallible;
use std::io::{IsTerminal as _, stdout};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use dgxtop_adapters::files::Root;
use dgxtop_adapters::procfs::ProcfsProcessProbe;
use dgxtop_core::action::{Actor, StopRequest, acting_uid};
use dgxtop_core::clock::{Grid, TimeProvider};
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::timeline::Timeline;
use dgxtop_core::isolated::isolated;
use dgxtop_core::ports::{
    ControlCompletion, HistoryStore, LogLevel, Logger, NullLogger, SessionPort,
};
use dgxtop_core::schedule::{Schedule, Wanted};
use dgxtop_core::snapshot::Host;
use dgxtop_history::History;
use dgxtop_manager::{Inbox, Manager, ManagerPorts, ManagerSetup, SessionHandle, ShutdownTrigger};
use dgxtop_runtime::clock::{BootClock, local_utc_offset_s};
use dgxtop_runtime::host::{effective_uid, sudo_uid};
use dgxtop_runtime::logger::FileLogger;
use dgxtop_runtime::readers::Readers;
use dgxtop_runtime::signals::on_termination;
use dgxtop_runtime::terminal::{NonBlockingTerminal, TtyInputGate, is_serial};
use dgxtop_store::events::EventFile;
use dgxtop_store::history::HistoryFile;
use dgxtop_store::lock::InstanceLock;
use dgxtop_store::paths::{StatePaths, ensure_private_dir};

use crate::cli::Cli;
use crate::failure::{Failure, print, warn};
use crate::package;
use crate::sources::Sources;
use crate::startup::{Kept, Start};

use self::worker::Worker;

/// The prompt is back after this at the latest, whatever hangs.
const QUIT_WITHIN: Duration = Duration::from_secs(3);
/// Of that, what the threads get that only finish what they were asked for.
const FINISH_WITHIN: Duration = Duration::from_millis(500);
/// Beside it, what the last lines of the log get.
const LOG_WITHIN: Duration = Duration::from_millis(250);
/// The terminal library can spin on a terminal that went away in the middle
/// of a read. After a signal the screen gets this long to close.
const CLOSE_WITHIN: Duration = Duration::from_secs(5);
/// Processes to end that wait for their signal at most.
const STOPS: usize = 8;
/// Moments of the black box that wait for a slow drive: over a minute.
const MOMENTS: usize = 32;

/// The first readings of a printed page are waited for this long at most,
/// what is missing of them then this long, and it is looked for so often.
const PAGE_WITHIN: Duration = Duration::from_secs(10);
const PAGE_WHOLE_WITHIN: Duration = Duration::from_secs(2);
const PAGE_LOOK: Duration = Duration::from_millis(20);

/// Runs until the user quits, a signal arrives or the terminal goes away;
/// where no screen can be drawn it prints the Overview once.
pub fn run(cli: Cli) -> Result<ExitCode, Failure> {
    let cli = Cli {
        prints_a_page: !can_draw(),
        ..cli
    };
    let monitor = Monitor::start(&cli)?;
    let shown = if cli.prints_a_page {
        monitor.print_page()
    } else {
        monitor.show().map(|()| ExitCode::SUCCESS)
    };
    monitor.end()?;
    shown
}

/// Whether the output is a terminal that can do more than write lines.
fn can_draw() -> bool {
    let term = std::env::var("TERM").unwrap_or_default();
    stdout().is_terminal() && !matches!(term.as_str(), "" | "dumb")
}

struct Monitor {
    session: SessionHandle,
    shutdown: ShutdownTrigger,
    readers: Readers,
    manager: Worker,
    /// Why the Manager broke, if it did.
    broken: Receiver<String>,
    /// They end after the Manager, when they have done what it asked for.
    helpers: Vec<Worker>,
    /// What was recorded, and who keeps it until it is closed.
    history: History,
    keeper: Worker,
    files: Option<Files>,
    timeline: Option<Arc<dyn Timeline>>,
    /// Open as long as the screen is.
    screen: Sender<Infallible>,
}

/// The files of this run that no other dgxtop may touch meanwhile.
struct Files {
    log: Arc<FileLogger>,
    _lock: InstanceLock,
}

impl Files {
    fn open(paths: &StatePaths, clock: &Arc<dyn TimeProvider>) -> Result<Self, Failure> {
        ensure_private_dir(&paths.state_dir)?;
        Ok(Self {
            _lock: InstanceLock::acquire(&paths.state_dir)?,
            log: Arc::new(FileLogger::start(&paths.log_file, Arc::clone(clock))?),
        })
    }
}

impl Monitor {
    fn start(cli: &Cli) -> Result<Self, Failure> {
        let Start { settings, kept } = Start::of(cli)?;
        let clock: Arc<dyn TimeProvider> = Arc::new(BootClock);
        let files = kept.as_ref().map(|kept| Files::open(&kept.paths, &clock));
        let files = files.transpose()?;
        let logger: Arc<dyn Logger> = match &files {
            Some(files) => Arc::clone(&files.log) as _,
            None => Arc::new(NullLogger),
        };
        if let Some(trouble) = &settings.trouble {
            logger.log(LogLevel::Warn, "settings", trouble);
        }

        // The readers find their devices while the rest is built.
        let sources = Sources::of(cli, &clock)?;
        let (host, users) = (sources.host.clone(), sources.users.clone());
        let adapters = sources.adapters();
        let in_force = settings.in_force();
        let wanted = Wanted {
            interval_ms: in_force.interval_ms,
            gpus: in_force.gpu_enabled,
            gpu_details: false,
            system_details: false,
            processes: Vec::new(),
        };
        let schedule = Arc::new(Schedule::new(wanted, Grid::of(clock.as_ref())));
        let inbox = Inbox::default();
        let readers = sources.read(&schedule, inbox.deliveries(), &clock, &logger)?;

        let mut beside = Beside::new(Arc::clone(&clock), Arc::clone(&logger));
        let on_disk = kept.as_ref().filter(|_| in_force.archive_enabled);
        let on_disk = on_disk.map(|kept| &kept.paths);
        let (history, keeper) = beside.history(&host, on_disk, inbox.completions())?;
        let probe = (!host.is_replay).then(|| beside.probe(history.clone()));
        let probe = probe.transpose()?;
        let records = !host.is_replay && !cli.prints_a_page;
        let black_box = records.then(|| beside.events(&host, on_disk, &inbox, &schedule));
        let timeline = on_disk
            .map(|paths| timeline::start(paths.events_file.clone(), &mut beside))
            .transpose()?;
        let export = kept.as_ref().filter(|_| !host.is_replay);
        let export = export.map(|kept| beside.reports(kept.paths.clone(), inbox.completions()));
        let settings_writer = kept.map(|kept| beside.settings(kept, inbox.completions()));
        let stops = beside.stops(inbox.completions())?;

        let setup = ManagerSetup {
            actor: actor(&host, cli.any_user),
            host,
            adapters,
            settings,
            users,
            utc_offset_s: local_utc_offset_s(),
        };
        let ports = ManagerPorts {
            clock,
            logger: Arc::clone(&logger),
            inbox,
            schedule,
            history: history.clone(),
            probe,
            settings: settings_writer.transpose()?,
            stops,
            black_box: black_box.transpose()?,
            export: export.transpose()?,
        };
        let manager = Manager::new(setup, ports);
        let (session, shutdown) = (manager.session(), manager.shutdown_trigger());
        let (screen, closed) = bounded(0);
        end_on_signals(shutdown.clone(), closed, logger)?;
        let (tell, broken) = bounded(1);
        let manager = Worker::start("manager", move || {
            // It takes the screen with it, which shows nothing new any more.
            if let Err(why) = isolated(|| manager.run()) {
                tell.send(why).unwrap_or_default();
            }
        })?;
        Ok(Self {
            session,
            shutdown,
            readers,
            manager,
            broken,
            helpers: beside.helpers,
            history,
            keeper,
            files,
            timeline,
            screen,
        })
    }

    /// The screen, on this thread, until it is closed.
    fn show(&self) -> Result<(), Failure> {
        dgxtop_ui::install_panic_hook();
        if let Some(files) = &self.files {
            log_panics(Arc::clone(&files.log));
        }
        let terminal = NonBlockingTerminal::from_borrowed(stdout())
            .and_then(|output| Ok((output, TtyInputGate::controlling_terminal()?)));
        let (output, input) =
            terminal.map_err(|error| Failure::from(format!("terminal unavailable: {error}")))?;
        self.session.wake_with(input.waker());
        let session = Box::new(self.session.clone());
        let terminal = dgxtop_ui::Terminal {
            output: Box::new(output),
            input: Box::new(input),
            is_serial: is_serial(stdout()),
            build: crate::version::BuildInfo::current().number,
        };
        // It gives the terminal back itself and waits for it only so long. One
        // more write here would wait for ever where nobody reads.
        dgxtop_ui::run_tui(session, terminal, self.timeline.clone())?;
        Ok(())
    }

    /// The Overview once, as text, when its readings are there.
    fn print_page(&self) -> Result<ExitCode, Failure> {
        let mut until = Instant::now() + PAGE_WITHIN;
        let mut latest = None;
        while Instant::now() < until && !self.session.shutdown_requested() {
            if let Some(model) = self.session.take_model() {
                if latest.is_none() {
                    until = until.min(Instant::now() + PAGE_WHOLE_WITHIN);
                }
                let is_whole = dgxtop_ui::is_page_read(&model);
                latest = Some(model);
                if is_whole {
                    break;
                }
            }
            thread::sleep(PAGE_LOOK);
        }
        let model = latest.ok_or("nothing could be read within 10 s")?;
        let variable = |name: &str| std::env::var(name).ok();
        Ok(print(&dgxtop_ui::page(&model, &variable)))
    }

    /// Ends everything, in time, and tells what was left behind.
    fn end(self) -> Result<(), Failure> {
        drop(self.screen);
        drop(self.timeline);
        let until = Instant::now() + QUIT_WITHIN;
        self.shutdown.trigger("the screen was closed");
        // Nothing is read any more. A reader that hangs in the kernel stays.
        drop(self.readers);
        let mut late = Vec::new();
        let mut wait = |worker: &Worker, until: Instant| {
            if !worker.has_ended(until) {
                late.push(worker.name());
            }
        };
        wait(&self.manager, until);
        let finished = until.min(Instant::now() + FINISH_WITHIN);
        for helper in &self.helpers {
            wait(helper, finished);
        }
        // Now that nothing more is recorded, the last of it is written.
        self.history.close();
        wait(&self.keeper, until);
        for name in late {
            warn(&format!("{name} was still busy at the end"));
        }
        let broken = self.broken.try_recv();
        if let Some(files) = &self.files {
            files.log.flush(LOG_WITHIN);
        }
        broken.map_or(Ok(()), |why| Err(format!("dgxtop broke: {why}").into()))
    }
}

/// The threads beside the Manager.
struct Beside {
    clock: Arc<dyn TimeProvider>,
    logger: Arc<dyn Logger>,
    helpers: Vec<Worker>,
}

impl Beside {
    const fn new(clock: Arc<dyn TimeProvider>, logger: Arc<dyn Logger>) -> Self {
        Self {
            clock,
            logger,
            helpers: Vec::new(),
        }
    }

    /// The history, kept `on_disk` or in memory alone, and the thread that
    /// keeps it.
    fn history(
        &self,
        host: &Host,
        on_disk: Option<&StatePaths>,
        completions: Sender<ControlCompletion>,
    ) -> Result<(History, Worker), Failure> {
        let (clock, logger) = (Arc::clone(&self.clock), Arc::clone(&self.logger));
        let file = on_disk.map(|paths| -> Box<dyn HistoryStore> {
            let file = paths.history_file.clone();
            Box::new(HistoryFile::new(file, host.id.clone(), Arc::clone(&logger)))
        });
        let (history, keeper) = History::new(clock, host.boot.clone(), file.is_some());
        let keeper = Worker::start("history", move || {
            keeper.run(file, &*logger, || {
                // A full queue is looked through soon, and a chart asks again.
                let read = ControlCompletion::HistoryRead;
                completions.try_send(read).unwrap_or_default();
            });
        })?;
        Ok((history, keeper))
    }

    /// Looks at the followed processes whenever it is asked to (D-76).
    fn probe(&mut self, history: History) -> Result<Sender<()>, Failure> {
        let mut probe = ProcfsProcessProbe::new(Root::host(), Arc::clone(&self.clock));
        // Each look is at whoever is followed then: one that waits is enough.
        let (ask, asked) = bounded(1);
        self.helper("process-probe", move || {
            for () in asked {
                history.take_probe(&probe.probe(&history.probe_targets()));
            }
        })?;
        Ok(ask)
    }

    /// What goes wrong with the machine, kept `on_disk` or in memory alone.
    fn events(
        &mut self,
        host: &Host,
        on_disk: Option<&StatePaths>,
        inbox: &Inbox,
        schedule: &Arc<Schedule>,
    ) -> Result<Sender<Moment>, Failure> {
        let file = on_disk.map(|paths| paths.events_file.clone());
        let file = file.map(|file| EventFile::new(file, Arc::clone(&self.logger)));
        let boot = host.boot.as_str().to_owned();
        let (completions, logger) = (inbox.completions(), Arc::clone(&self.logger));
        let (send, moments) = bounded(MOMENTS);
        let power = power::start(self, schedule, inbox, on_disk, &boot)?;
        self.helper("events", move || {
            events::record(&boot, file, &moments, &completions, &logger, power);
        })?;
        Ok(send)
    }

    /// Writes the package about the machine's errors when asked to (D-184).
    fn reports(
        &mut self,
        paths: StatePaths,
        completions: Sender<ControlCompletion>,
    ) -> Result<Sender<()>, Failure> {
        let (ask, asked) = bounded(1);
        self.helper("report", move || {
            for () in asked {
                let written = package::write(&paths);
                let written = written.map(|folder| folder.display().to_string());
                let written = ControlCompletion::Exported(written.map_err(Failure::into_words));
                completions.send(written).unwrap_or_default();
            }
        })?;
        Ok(ask)
    }

    fn settings(
        &mut self,
        kept: Kept,
        results: Sender<ControlCompletion>,
    ) -> Result<Sender<dgxtop_core::config::Settings>, Failure> {
        let (save, changes) = unbounded();
        let logger = Arc::clone(&self.logger);
        self.helper("settings", move || {
            settings::save_changes(kept.settings, &changes, &results, &*logger);
        })?;
        Ok(save)
    }

    fn stops(
        &mut self,
        reports: Sender<ControlCompletion>,
    ) -> Result<Sender<StopRequest>, Failure> {
        let (stop, requests) = bounded(STOPS);
        self.helper("stops", move || {
            stops::end_processes(&requests, &reports, stops::EXIT_WATCH);
        })?;
        Ok(stop)
    }

    fn helper(
        &mut self,
        name: &'static str,
        work: impl FnOnce() + Send + 'static,
    ) -> Result<(), Failure> {
        self.helpers.push(Worker::start(name, work)?);
        Ok(())
    }
}

/// Whose processes this dgxtop may end.
fn actor(host: &Host, any_user: bool) -> Actor {
    Actor {
        host_id: host.id.clone(),
        boot_id: host.boot.clone(),
        pid_namespace: host.pid_namespace.clone(),
        pid: std::process::id().cast_signed(),
        uid: acting_uid(effective_uid(), sudo_uid()),
        any_user,
    }
}

/// Has a signal end dgxtop as `q` does.
fn end_on_signals(
    shutdown: ShutdownTrigger,
    closed: Receiver<Infallible>,
    logger: Arc<dyn Logger>,
) -> Result<(), Failure> {
    on_termination(move |signal| {
        shutdown.trigger(signal);
        let closing = closed.recv_timeout(CLOSE_WITHIN);
        if closing.is_err_and(|error| error.is_timeout()) {
            logger.log(LogLevel::Error, "monitor", "the screen does not close");
            thread::sleep(LOG_WITHIN);
            leave_the_screen();
        }
    })?;
    Ok(())
}

/// Puts the terminal back and ends dgxtop without its screen.
#[expect(
    clippy::exit,
    reason = "the main thread hangs in the terminal, so it cannot return"
)]
fn leave_the_screen() {
    dgxtop_ui::restore_terminal();
    std::process::exit(1);
}

/// Every panic reaches the log, also one that only ended its own work and
/// that nobody sees.
fn log_panics(log: Arc<FileLogger>) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log.log(LogLevel::Error, "panic", &panic.to_string());
        previous(panic);
    }));
}
