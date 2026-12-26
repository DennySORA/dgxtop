//! The readers with real threads and real processes of their adapters.
//!
//! A process of an adapter is this program itself, as in dgxtop: started
//! with the readers' option it serves an adapter that behaves as its name
//! asks. So the program has its own `main` instead of the test harness.

#![cfg(test)]

use std::io::{BufRead, BufReader, Write, stdout};
use std::panic::catch_unwind;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use dgxtop_core::clock::{Grid, NANOS_PER_SECOND, TimeProvider, ms_to_ns};
use dgxtop_core::entity::{Entity, EntityKind};
use dgxtop_core::identity::{Pid, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::ports::NullLogger;
use dgxtop_core::reading::{
    Adapter, AdapterId, Catalog, Missing, ReadGroup, Readings, Sample, Source,
};
use dgxtop_core::schedule::{Beat, Delivery, Schedule, Wanted};
use dgxtop_core::view::{ReaderState, ReaderStatus};
use dgxtop_runtime::clock::BootClock;
use dgxtop_runtime::readers::{CHILD_OPTION, Place, Readers, serve};

/// Longer than anything here takes.
const PATIENCE: Duration = Duration::from_secs(20);
/// More than a JSON number read as `f64` holds.
const LARGE: u64 = u64::MAX - 1;
/// Starts this program as one that is killed.
const KILLED_OPTION: &str = "--killed";

type Case = (&'static str, fn());

const CASES: [Case; 10] = [
    ("a_process_answers_and_ends_with_its_reader", healthy),
    ("a_silent_process_is_replaced", silent),
    ("a_late_answer_is_used", late),
    ("a_process_that_ends_starts_again", exits),
    ("a_process_that_talks_nonsense_is_ended", nonsense),
    ("a_panic_in_a_process_is_told", panics),
    ("an_adapter_without_a_process_is_told", nobody),
    ("the_driver_is_left_alone_while_nobody_wants_it", gpus_off),
    ("a_reader_that_hangs_holds_nobody", hangs_here),
    ("a_hanging_process_ends_with_a_killed_program", killed),
];

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [CHILD_OPTION, name] => {
            let mut known = AdapterId::LIVE.into_iter().chain([AdapterId::Replay]);
            let adapter = known.find(|adapter| adapter.name() == name);
            return serve(adapter.unwrap(), Actor::played_by);
        }
        [KILLED_OPTION] => return be_killed(),
        _ => {}
    }
    let filter = arguments.iter().find(|word| !word.starts_with('-'));
    let chosen = CASES
        .into_iter()
        .filter(|(name, _)| filter.is_none_or(|filter| name.contains(filter)));
    let mut results = Vec::new();
    thread::scope(|scope| {
        let mut running = Vec::new();
        for (name, case) in chosen {
            running.push((name, scope.spawn(move || catch_unwind(case).is_ok())));
        }
        for (name, case) in running {
            results.push((name, case.join().unwrap()));
        }
    });
    for (name, passed) in &results {
        println!("test {name} ... {}", if *passed { "ok" } else { "FAILED" });
    }
    ExitCode::from(u8::from(results.iter().any(|(_, passed)| !passed)))
}

/// An adapter that answers well for a while and then plays its part.
struct Actor {
    adapter: AdapterId,
    has_told: bool,
    /// How often it was asked to read.
    questions: u32,
}

impl Actor {
    fn played_by(adapter: AdapterId) -> Option<Box<dyn Adapter>> {
        (adapter != AdapterId::Replay).then(|| {
            Box::new(Self {
                adapter,
                has_told: false,
                questions: 0,
            }) as Box<dyn Adapter>
        })
    }

    /// What it does when it is asked again.
    fn act(&self) {
        match self.adapter {
            AdapterId::Hwmon => thread::sleep(PATIENCE * 10),
            AdapterId::Thermal if self.questions == 2 => {
                thread::sleep(Duration::from_millis(900));
            }
            AdapterId::Powercap => std::process::exit(3),
            AdapterId::Network => {
                println!("the driver says hello");
                stdout().flush().unwrap();
            }
            AdapterId::Filesystem => panic!("no such mount"),
            _ => {}
        }
    }
}

impl Adapter for Actor {
    fn discover(&mut self) -> Option<Catalog> {
        let mut catalog = Catalog::default();
        catalog
            .entities
            .push(Entity::new("gpu:GPU-a", EntityKind::Gpu, "RTX"));
        for group in self.adapter.groups() {
            let series = Series::new(Metric::MemoryTotal, "memory", "system");
            catalog.add(Source::new("a:b", series, *group));
        }
        (!std::mem::replace(&mut self.has_told, true)).then_some(catalog)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        if self.adapter.groups().first() == Some(&group) {
            self.questions += 1;
        }
        if self.questions > 1 {
            self.act();
        }
        let mut readings = Readings::new(group, BootClock.now_boot_ns());
        readings.tell(0, Ok(Sample::Level(Scalar::Whole(LARGE))));
        readings.tell(1, Err(Missing::PermissionDenied));
        readings
    }
}

/// The readers of a test, and what the engine would hear of them.
struct Rig {
    schedule: Arc<Schedule>,
    readers: Readers,
    deliveries: Receiver<Delivery>,
}

impl Rig {
    fn start(readers: Vec<(AdapterId, Place)>) -> Self {
        let wanted = Wanted {
            // The shortest one a device keeps up with.
            interval_ms: 1_000,
            gpus: true,
            gpu_details: false,
            system_details: true,
            processes: Vec::new(),
        };
        let schedule = Arc::new(Schedule::new(wanted, Grid::of(&BootClock)));
        let (sender, deliveries) = unbounded();
        let readers = Readers::start(
            readers,
            Arc::clone(&schedule),
            sender,
            Arc::new(BootClock),
            Arc::new(NullLogger),
        )
        .unwrap();
        Self {
            schedule,
            readers,
            deliveries,
        }
    }

    fn child(adapter: AdapterId) -> Self {
        Self::start(vec![(adapter, Place::Child)])
    }

    /// The first delivery `wanted` takes; the ones before it are gone.
    fn heard<T>(&self, wanted: impl Fn(Delivery) -> Option<T>) -> T {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let delivery = self.deliveries.recv_deadline(deadline).unwrap();
            if let Some(found) = wanted(delivery) {
                return found;
            }
        }
    }

    /// The next time something was read.
    fn beat(&self) -> Beat {
        self.heard(|delivery| match delivery {
            Delivery::Beat(beat) if !beat.readings.is_empty() => Some(beat),
            _ => None,
        })
    }

    /// The next word on what there is to read.
    fn catalog(&self) -> Catalog {
        self.heard(|delivery| match delivery {
            Delivery::Catalog(_, catalog) => Some(catalog),
            _ => None,
        })
    }

    fn status(&self, state: ReaderState) -> ReaderStatus {
        self.heard(|delivery| match delivery {
            Delivery::Status(status) if status.state == state => Some(status),
            _ => None,
        })
    }

    /// What the reader tells when its adapter breaks after a good start.
    fn broken(adapter: AdapterId) -> ReaderStatus {
        let rig = Self::child(adapter);
        assert_eq!(rig.beat().readings.len(), adapter.groups().len());
        let status = rig.status(ReaderState::Restarting);
        let starts_ns = status.restarts_at_ns.unwrap();
        assert!(starts_ns > status.last_answer_ns.unwrap() + NANOS_PER_SECOND);
        rig.readers.stop(PATIENCE);
        status
    }
}

fn is_there(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn healthy() {
    let own_pid = i32::try_from(std::process::id()).unwrap();
    let rig = Rig::child(AdapterId::Procfs);
    let pid = rig.status(ReaderState::Starting).pid.unwrap();
    assert_ne!(pid, own_pid);
    let sources = rig.catalog().sources.len();
    assert_eq!(sources, AdapterId::Procfs.groups().len());
    let first = rig.beat();
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm"));
    assert_eq!(name.unwrap(), "dgxtop\n", "as it is listed");
    let groups: Vec<ReadGroup> = first.readings.iter().map(|read| read.group).collect();
    assert_eq!(groups, AdapterId::Procfs.groups());
    let samples: Vec<_> = first.readings[0].values.iter().map(|v| v.sample).collect();
    let large = Sample::Level(Scalar::Whole(LARGE));
    assert_eq!(samples, [Ok(large), Err(Missing::PermissionDenied)]);
    // Levels are read again with the next full second.
    let second = rig.beat();
    assert_eq!(second.due_ns, first.next_ns);
    let grid = rig.schedule.grid();
    let full_ns = grid.latest(second.due_ns, NANOS_PER_SECOND);
    assert_eq!(second.due_ns, full_ns, "a second of the wall clock");
    assert_eq!(second.next_ns, second.due_ns + NANOS_PER_SECOND);
    rig.readers.stop(PATIENCE);
    assert!(!is_there(pid));
}

fn silent() {
    let rig = Rig::child(AdapterId::Hwmon);
    let first = rig.status(ReaderState::Healthy).pid;
    let failing = rig.status(ReaderState::Failing);
    assert_eq!((failing.pid, failing.missed), (first, 1));
    let broken = rig.status(ReaderState::Restarting);
    assert_eq!(broken.pid, None);
    assert_eq!(broken.detail.as_deref(), Some("3 answers missed in a row"));
    assert!(!is_there(first.unwrap()), "nothing is left of it");
    // It begins anew: with what there is, and then its values.
    assert_eq!(rig.catalog().sources.len(), 3);
    let healthy = rig.status(ReaderState::Healthy);
    assert_ne!(healthy.pid, first);
    // Nothing waits for the slow one.
    assert_eq!(rig.beat().readings.len(), 2);
    let hanging = healthy.pid.unwrap();
    let started = Instant::now();
    rig.readers.stop(PATIENCE);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!is_there(hanging));
}

fn late() {
    let rig = Rig::child(AdapterId::Thermal);
    let first = rig.beat();
    let pid = rig.status(ReaderState::Failing).pid;
    let healthy = rig.status(ReaderState::Healthy);
    assert_eq!((healthy.pid, healthy.missed), (pid, 0));
    // The answer that came too late, and the one to the next question.
    let beat = rig.beat();
    let at: Vec<u64> = beat.readings.iter().map(|read| read.at_ns).collect();
    assert_eq!(at.len(), 2);
    assert!(first.next_ns < at[0] && at[0] < at[1]);
    rig.readers.stop(PATIENCE);
}

fn exits() {
    let status = Rig::broken(AdapterId::Powercap);
    assert_eq!(status.detail.as_deref(), Some("it ended: exit status: 3"));
}

fn nonsense() {
    let detail = Rig::broken(AdapterId::Network).detail.unwrap();
    assert!(detail.contains("makes no sense"), "{detail}");
}

fn panics() {
    let status = Rig::broken(AdapterId::Filesystem);
    assert_eq!(status.detail.as_deref(), Some("panicked: no such mount"));
}

fn nobody() {
    let rig = Rig::child(AdapterId::Replay);
    let detail = rig.status(ReaderState::Restarting).detail.unwrap();
    assert_eq!(detail, "it cannot run in its own process");
    rig.readers.stop(PATIENCE);
}

fn gpus_off() {
    let rig = Rig::child(AdapterId::Nvml);
    let pid = rig.status(ReaderState::Healthy).pid.unwrap();
    assert_eq!(rig.beat().readings[0].group, ReadGroup::Gpu);
    rig.schedule.change(|wanted| wanted.gpus = false);
    let off = rig.status(ReaderState::Off);
    assert!(off.pid.is_none() && off.last_answer_ns.is_some());
    assert_eq!(rig.catalog(), Catalog::default());
    let last = rig.heard(|delivery| match delivery {
        Delivery::Beat(beat) => Some(beat),
        _ => None,
    });
    assert_eq!((last.next_ns, last.readings), (u64::MAX, vec![]));
    assert!(!is_there(pid));
    rig.schedule.change(|wanted| wanted.gpus = true);
    assert_eq!(rig.catalog().entities.len(), 1);
    assert_ne!(rig.status(ReaderState::Healthy).pid, Some(pid));
    assert_eq!(rig.beat().readings[0].group, ReadGroup::Gpu);
    rig.readers.stop(PATIENCE);
}

/// Hangs in its first reading until it is let go.
struct Hanging(Arc<AtomicBool>);

impl Adapter for Hanging {
    fn discover(&mut self) -> Option<Catalog> {
        let mut catalog = Catalog::default();
        let series = Series::new(Metric::MemoryTotal, "memory", "system");
        catalog.add(Source::new("a:b", series, ReadGroup::Zones));
        Some(catalog)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        while !self.0.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(5));
        }
        Readings::new(group, 0)
    }
}

fn hangs_here() {
    let let_go = Arc::new(AtomicBool::new(false));
    let hanging: Box<dyn Adapter> = Box::new(Hanging(Arc::clone(&let_go)));
    let healthy = Actor::played_by(AdapterId::Procfs).unwrap();
    let rig = Rig::start(vec![
        (AdapterId::Thermal, Place::Here(hanging)),
        (AdapterId::Procfs, Place::Here(healthy)),
    ]);
    let beats = [rig.beat(), rig.beat()];
    assert!(beats.iter().all(|beat| beat.adapter == AdapterId::Procfs));
    // The next moment of the grid, or the one after it when that comes right
    // after the first beat.
    let apart_ns = beats[1].due_ns - beats[0].due_ns;
    assert!(apart_ns < ms_to_ns(1_150), "{apart_ns}");
    let started = Instant::now();
    rig.readers.stop(Duration::from_millis(50));
    assert!(started.elapsed() < Duration::from_secs(2));
    let_go.store(true, Ordering::SeqCst);
}

/// Tells which of its processes hangs, and waits for its end.
fn be_killed() -> ExitCode {
    let rig = Rig::child(AdapterId::Hwmon);
    println!("{}", rig.status(ReaderState::Failing).pid.unwrap());
    thread::sleep(PATIENCE);
    ExitCode::FAILURE
}

/// The process does not see its pipe close: the kernel has to end it.
fn killed() {
    let mut program = Command::new(std::env::current_exe().unwrap())
        .arg(KILLED_OPTION)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut hanging = String::new();
    let mut told = BufReader::new(program.stdout.take().unwrap());
    told.read_line(&mut hanging).unwrap();
    let hanging = hanging.trim().parse().unwrap();
    assert!(is_there(hanging));
    program.kill().unwrap();
    program.wait().unwrap();
    let killed = Instant::now();
    while is_there(hanging) {
        assert!(killed.elapsed() < PATIENCE, "it hangs on");
        thread::sleep(Duration::from_millis(5));
    }
}
