//! Readers whose adapters answer, hang, crash and lie. In a process of its
//! own: the children it starts would inherit what other tests have open.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::io::{BufReader, PipeReader, Write, pipe};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use dgxtop_core::clock::{TimeProvider, ms_to_ns};
use dgxtop_core::observation::{
    AdapterManifest, CatalogDelta, DiscoverRequest, ObservationBatch, ReadPlan,
};
use dgxtop_core::ports::{
    AdapterFailure, AdapterJob, Dispatch, DispatchError, IngestionCompletion, Logger, TelemetryPort,
};
use dgxtop_core::testing::{
    MemoryLogger, ObservationBuilder, adapter_id, batch_of, metric_key, read_group,
};
use dgxtop_core::view::{HostState, HostStatus};
use dgxtop_runtime::clock::BootClock;
use dgxtop_runtime::readers::{ChildProcess, Readers, Source, StartedChild, serve, start_child};
use serde_json::json;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);
/// A question nobody lets expire.
const PATIENT_MS: u64 = 10_000;
/// No JSON number of a double: the wire has to carry it whole.
const BIG: u64 = u64::MAX - 1;

/// An adapter that does in each read what the test says.
struct Scripted<F>(F);

impl<F: FnMut(&ReadPlan) + Send> TelemetryPort for Scripted<F> {
    fn manifest(&self) -> &AdapterManifest {
        unreachable!("no reader asks for it")
    }

    fn discover(&mut self, request: &DiscoverRequest) -> CatalogDelta {
        CatalogDelta {
            request_id: Some(request.request_id),
            complete: true,
            ..CatalogDelta::default()
        }
    }

    fn read(&mut self, plan: &ReadPlan) -> ObservationBatch {
        (self.0)(plan);
        reading(plan.cycle_id)
    }

    fn shutdown(&mut self) {}
}

fn scripted(read: impl FnMut(&ReadPlan) + Send + 'static) -> Box<dyn TelemetryPort> {
    Box::new(Scripted(read))
}

fn reading(cycle: u64) -> ObservationBatch {
    let key = metric_key("cpu:0", "cpu.ticks", "user");
    let record = ObservationBuilder::new(key, "fake", "fake:ticks").u64(BIG);
    batch_of("fake", "ticks", cycle, vec![record.build()])
}

/// An adapter in the reader's own thread.
fn in_thread(build: impl Fn() -> Box<dyn TelemetryPort> + Send + 'static) -> Source {
    Source::Thread(Box::new(move || Ok(build())))
}

/// The same behind the wire: the child's loop runs in a thread of the test.
fn behind_pipes(build: impl Fn() -> Box<dyn TelemetryPort> + Send + Sync + 'static) -> Source {
    let build = Arc::new(build);
    Source::Child(Box::new(move || {
        let (theirs, questions) = pipe()?;
        let (answers, their_answers) = pipe()?;
        let build = Arc::clone(&build);
        thread::spawn(move || serve(|| Ok(build()), BufReader::new(theirs), their_answers));
        Ok(StartedChild {
            questions: questions.into(),
            answers: answers.into(),
            process: Box::new(Process::default()),
        })
    }))
}

/// A process the kernel lets go when the test says so.
struct Process {
    gone: Arc<AtomicBool>,
    /// Open while the process lives: it takes questions.
    _questions: Option<PipeReader>,
}

impl Default for Process {
    fn default() -> Self {
        Self {
            gone: Arc::new(AtomicBool::new(true)),
            _questions: None,
        }
    }
}

impl ChildProcess for Process {
    fn pid(&self) -> Option<i32> {
        Some(4_000_001)
    }

    fn kill(&mut self) {}

    fn ended(&mut self) -> Option<String> {
        self.gone
            .load(Ordering::SeqCst)
            .then(|| "signal: 9 (SIGKILL)".to_owned())
    }
}

/// A real child process running `script`; `$1` answers its first question.
fn shell(script: &'static str) -> Source {
    let answer = json!({ "number": 1, "what": { "Batch": reading(1) } }).to_string();
    Source::Child(Box::new(move || {
        let mut command = Command::new("sh");
        command.args(["-c", script, "sh", &answer]);
        start_child(command)
    }))
}

struct Bench {
    readers: Readers,
    completions: Receiver<IngestionCompletion>,
    clock: Arc<dyn TimeProvider>,
    log: Arc<MemoryLogger>,
}

impl Bench {
    fn start(sources: Vec<(&str, Source)>) -> Self {
        let clock: Arc<dyn TimeProvider> = Arc::new(BootClock::new().unwrap());
        let log = Arc::new(MemoryLogger::default());
        let logger: Arc<dyn Logger> = log.clone();
        let (sender, completions) = unbounded();
        let sources = sources
            .into_iter()
            .map(|(name, source)| (adapter_id(name), source))
            .collect();
        Self {
            readers: Readers::start(sources, sender, &clock, &logger).unwrap(),
            completions,
            clock,
            log,
        }
    }

    /// Asks for a reading that is due in `patience_ms`.
    fn ask(&self, adapter: &str, cycle: u64, patience_ms: u64) -> Result<(), DispatchError> {
        self.readers.try_dispatch(AdapterJob::Read(ReadPlan {
            request_id: Uuid::new_v4(),
            adapter_id: adapter_id(adapter),
            host_generation: 1,
            catalog_revision: 1,
            config_revision: 1,
            cycle_id: cycle,
            read_group: read_group("ticks"),
            source_slots: Vec::new(),
            processes: Vec::new(),
            deadline_boot_ns: self.clock.now_boot_ns() + ms_to_ns(patience_ms),
            epoch: 1,
            page: 0,
        }))
    }

    /// The next answer: the cycle that was read, or why there is none.
    fn answer(&self) -> Result<u64, AdapterFailure> {
        loop {
            if let IngestionCompletion::Batch { result, .. } =
                self.completions.recv_timeout(WAIT).unwrap()
            {
                return result.map(|batch| {
                    let record = &batch.batch().records[0];
                    assert_eq!(record.value.as_ref().unwrap().as_u64(), Some(BIG));
                    batch.batch().cycle_id
                });
            }
        }
    }

    fn asked(&self, adapter: &str, cycle: u64, patience_ms: u64) -> Result<u64, AdapterFailure> {
        self.ask(adapter, cycle, patience_ms).unwrap();
        self.answer()
    }

    fn status(&self, adapter: &str) -> HostStatus {
        self.readers
            .statuses()
            .into_iter()
            .find(|status| status.adapter_id == adapter)
            .unwrap()
    }

    fn wait_for(&self, adapter: &str, what: impl Fn(&HostStatus) -> bool) -> HostStatus {
        let patience = Instant::now() + WAIT;
        loop {
            let status = self.status(adapter);
            if what(&status) {
                return status;
            }
            assert!(Instant::now() < patience, "{status:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Whether the process still runs: one that only waits to be asked how it
/// ended does not.
fn is_running(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "))
}

#[test]
fn an_adapter_answers_from_its_thread_and_from_behind_the_wire() {
    let bench = Bench::start(vec![
        ("near", in_thread(|| scripted(|_| ()))),
        ("far", behind_pipes(|| scripted(|_| ()))),
    ]);
    for adapter in ["near", "far"] {
        assert_eq!(bench.asked(adapter, BIG, PATIENT_MS), Ok(BIG));
        assert_eq!(bench.status(adapter).state, HostState::Healthy);

        let request_id = Uuid::new_v4();
        bench
            .readers
            .try_dispatch(AdapterJob::Discover(DiscoverRequest {
                request_id,
                adapter_id: adapter_id(adapter),
                host_generation: 1,
                catalog_revision: 1,
                config_revision: 1,
                deadline_boot_ns: bench.clock.now_boot_ns() + ms_to_ns(PATIENT_MS),
                previous_generation: 0,
                page: 0,
            }))
            .unwrap();
        let IngestionCompletion::Catalog {
            result: Ok(catalog),
            ..
        } = bench.completions.recv_timeout(WAIT).unwrap()
        else {
            panic!("no catalog");
        };
        assert_eq!(catalog.request_id, Some(request_id));
    }
    assert_eq!(bench.ask("nobody", 1, 1), Err(DispatchError::Closed));
}

#[test]
fn the_status_comes_before_the_answer_it_belongs_to() {
    let bench = Bench::start(vec![("near", in_thread(|| scripted(|_| ())))]);
    bench.ask("near", 1, PATIENT_MS).unwrap();
    let heard: Vec<_> = (0..3)
        .map(|_| bench.completions.recv_timeout(WAIT).unwrap())
        .collect();
    let [
        IngestionCompletion::HostStatus(first),
        IngestionCompletion::HostStatus(second),
        IngestionCompletion::Batch { .. },
    ] = heard.as_slice()
    else {
        panic!("{heard:?}");
    };
    assert_eq!(first.state, HostState::Starting);
    assert_eq!(second.state, HostState::Healthy);
}

#[test]
fn a_late_answer_is_thrown_away_and_a_slow_start_is_no_failure() {
    let reads = Arc::new(AtomicU32::new(0));
    let bench = Bench::start(vec![(
        "far",
        behind_pipes(move || {
            let reads = Arc::clone(&reads);
            scripted(move |_| {
                if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                    thread::sleep(Duration::from_millis(500));
                }
            })
        }),
    )]);
    // More than a child that has answered before may miss.
    for cycle in 1..=4 {
        assert_eq!(bench.asked("far", cycle, 1), Err(AdapterFailure::TimedOut));
        assert_eq!(bench.status("far").state, HostState::Starting);
    }
    assert_eq!(bench.asked("far", 5, PATIENT_MS), Ok(5));
    let status = bench.status("far");
    assert_eq!((status.state, status.generation), (HostState::Healthy, 1));
}

#[test]
fn a_child_that_falls_silent_is_killed_and_started_again() {
    let bench = Bench::start(vec![(
        "far",
        shell("read question; printf '%s\\n' \"$1\"; exec sleep 60"),
    )]);
    assert_eq!(bench.asked("far", 1, PATIENT_MS), Ok(1));
    let first = bench.status("far").pid.unwrap();
    assert!(is_running(first));

    for cycle in 2..=3 {
        assert_eq!(bench.asked("far", cycle, 1), Err(AdapterFailure::TimedOut));
        assert_eq!(bench.status("far").state, HostState::Degraded);
    }
    assert_eq!(bench.asked("far", 4, 1), Err(AdapterFailure::TimedOut));
    let broken = bench.status("far");
    assert_eq!(broken.state, HostState::CircuitOpen);
    assert!(broken.backoff_until_boot_ns.is_some());
    assert!(!is_running(first), "it still runs");
    // Nobody waits for an adapter that is not there.
    assert_eq!(
        bench.asked("far", 5, PATIENT_MS),
        Err(AdapterFailure::HostUnavailable)
    );

    let second = bench
        .wait_for("far", |status| status.generation == 2)
        .pid
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(bench.asked("far", 1, PATIENT_MS), Ok(1));
    assert_eq!(bench.status("far").state, HostState::Healthy);
    bench.readers.stop();
    let patience = Instant::now() + WAIT;
    while is_running(second) {
        assert!(Instant::now() < patience, "it outlives its reader");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_child_that_crashes_or_lies_is_reported_and_killed() {
    let refuses = "read question; echo '{\"number\":1,\"what\":{\"Failed\":\"no driver\"}}'; \
                   exec sleep 60";
    let other = "read question; echo '{\"number\":2,\"what\":{\"Failed\":\"\"}}'; exec sleep 60";
    let endless = "read question; exec tr '\\0' x < /dev/zero";
    let unavailable = AdapterFailure::HostUnavailable;
    for (script, failure, why) in [
        ("read question; exit 3", unavailable, "exit status: 3"),
        ("read question; kill -SEGV $$", unavailable, "SIGSEGV"),
        (refuses, unavailable, "no driver"),
        (
            "read question; echo hello; exec sleep 60",
            AdapterFailure::Protocol,
            "expected value",
        ),
        (other, AdapterFailure::Protocol, "nobody asked"),
        (endless, AdapterFailure::Protocol, "without end"),
    ] {
        let bench = Bench::start(vec![("far", shell(script))]);
        let pid = bench
            .wait_for("far", |status| status.pid.is_some())
            .pid
            .unwrap();
        assert_eq!(bench.asked("far", 1, PATIENT_MS), Err(failure), "{script}");
        let status = bench.status("far");
        assert_eq!(status.state, HostState::CircuitOpen, "{script}");
        let detail = status.detail.unwrap();
        assert!(detail.contains(why), "{script}: {detail}");
        assert!(!is_running(pid), "{script}: it still runs");
        let (_, _, logged) = bench.log.records().pop().unwrap();
        assert!(logged.contains(why), "{logged}");
    }
}

#[test]
fn a_program_that_does_not_start_is_reported_without_a_question() {
    let bench = Bench::start(vec![(
        "far",
        Source::Child(Box::new(|| {
            start_child(Command::new("/nonexistent/dgxtop"))
        })),
    )]);
    let status = bench.wait_for("far", |status| status.state == HostState::CircuitOpen);
    assert!(status.detail.unwrap().starts_with("cannot start"));
}

#[test]
fn a_process_the_kernel_holds_is_not_replaced_and_quitting_does_not_wait() {
    let started: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::default();
    let starts = {
        let started = Arc::clone(&started);
        move || started.lock().unwrap().len()
    };
    let source = {
        let started = Arc::clone(&started);
        Source::Child(Box::new(move || {
            let (theirs, questions) = pipe()?;
            let (answers, mut their_answers) = pipe()?;
            writeln!(their_answers, "nonsense")?;
            let gone = Arc::new(AtomicBool::new(false));
            started.lock().unwrap().push(Arc::clone(&gone));
            Ok(StartedChild {
                questions: questions.into(),
                answers: answers.into(),
                process: Box::new(Process {
                    gone,
                    _questions: Some(theirs),
                }),
            })
        }))
    };
    let bench = Bench::start(vec![("far", source)]);
    assert_eq!(
        bench.asked("far", 1, PATIENT_MS),
        Err(AdapterFailure::Protocol)
    );
    let held = bench.status("far");
    assert_eq!(held.state, HostState::Quarantined);
    assert_eq!(held.pid, Some(4_000_001), "it still is dgxtop's own");
    // Longer than the pause.
    thread::sleep(Duration::from_millis(1_500));
    assert_eq!(bench.status("far").state, HostState::Quarantined);
    assert_eq!(starts(), 1, "a second process beside the held one");

    started.lock().unwrap()[0].store(true, Ordering::SeqCst);
    bench.wait_for("far", |status| status.generation == 2);
    assert_eq!(starts(), 2);
    let quitting = Instant::now();
    bench.readers.stop();
    assert!(quitting.elapsed() < Duration::from_millis(100));
}

#[test]
fn a_thread_that_hangs_says_so_and_holds_nobody_else() {
    let (entered, enters) = unbounded();
    let (release, released) = unbounded::<()>();
    let hanging = in_thread(move || {
        let (entered, released) = (entered.clone(), released.clone());
        scripted(move |plan| {
            entered.send(plan.cycle_id).unwrap();
            released.recv().unwrap();
        })
    });
    let bench = Bench::start(vec![
        ("hangs", hanging),
        ("reads", in_thread(|| scripted(|_| ()))),
    ]);
    bench.ask("hangs", 1, PATIENT_MS).unwrap();
    assert_eq!(enters.recv_timeout(WAIT), Ok(1));
    bench.ask("hangs", 2, 1).unwrap();
    assert_eq!(bench.ask("hangs", 3, 1), Err(DispatchError::Busy));
    let status = bench.status("hangs");
    assert_eq!(status.state, HostState::Degraded);
    assert!(status.detail.unwrap().contains("still busy"));
    assert_eq!(bench.asked("reads", 7, PATIENT_MS), Ok(7));

    // Until the deadline of the second question is over.
    thread::sleep(Duration::from_millis(5));
    release.send(()).unwrap();
    assert_eq!(bench.answer(), Ok(1));
    // Nobody reads for it any more.
    assert_eq!(bench.answer(), Err(AdapterFailure::TimedOut));
    release.send(()).unwrap();
    assert_eq!(bench.asked("hangs", 4, PATIENT_MS), Ok(4));
    assert_eq!(enters.try_iter().collect::<Vec<_>>(), [4]);
    assert_eq!(bench.status("hangs").state, HostState::Healthy);
}

#[test]
fn a_panic_ends_that_adapter_alone_and_it_is_built_again() {
    let built = Arc::new(AtomicU32::new(0));
    let panics_once = in_thread(move || {
        let first = built.fetch_add(1, Ordering::SeqCst) == 0;
        scripted(move |_| assert!(!first, "a wrong turn"))
    });
    let bench = Bench::start(vec![("panics", panics_once)]);
    assert_eq!(
        bench.asked("panics", 1, PATIENT_MS),
        Err(AdapterFailure::HostUnavailable)
    );
    let detail = bench.status("panics").detail.unwrap();
    assert_eq!(detail, "panicked: a wrong turn");
    bench.wait_for("panics", |status| status.generation == 2);
    assert_eq!(bench.asked("panics", 2, PATIENT_MS), Ok(2));
}
