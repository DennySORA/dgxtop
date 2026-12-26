//! A recording, played in place of a host.
//!
//! One JSON file holds what the adapters of the recorded host found and,
//! beat by beat, what they read: `{ "format": "dgxtop-recording/1",
//! "host": …, "catalog": …, "cycles": [[…], …] }`.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::Pid;
use dgxtop_core::reading::{Adapter, Catalog, ReadGroup, Readings, Sample, SampleKind};
use dgxtop_core::snapshot::Host;
use serde::Deserialize;
use thiserror::Error;

/// Why a file cannot be played.
#[derive(Debug, Error)]
pub enum RecordingError {
    #[error("it cannot be opened: {0}")]
    Unreadable(#[from] io::Error),
    #[error("it is no recording: {0}")]
    Unknown(#[from] serde_json::Error),
    #[error("it holds no cycle")]
    Empty,
    #[error("a {group:?} reading of cycle {cycle} names source {place}, which is no source of it")]
    Misplaced {
        cycle: usize,
        group: ReadGroup,
        place: u32,
    },
}

/// What there was to know of a host over some beats.
#[derive(Debug, Clone, Deserialize)]
pub struct Recording {
    #[serde(rename = "format")]
    _format: Format,
    host: Host,
    catalog: Catalog,
    /// What was read in each beat, one after the other.
    cycles: Vec<Vec<Readings>>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
enum Format {
    #[serde(rename = "dgxtop-recording/1")]
    First,
}

impl Recording {
    /// # Errors
    ///
    /// Returns why the file at `path` cannot be played.
    pub fn read(path: &Path) -> Result<Self, RecordingError> {
        let file = BufReader::new(File::open(path)?);
        let mut recording: Self = serde_json::from_reader(file)?;
        recording.host.is_replay = true;
        for source in &mut recording.catalog.sources {
            source.kind = SampleKind::Replay;
        }
        recording.check()?;
        Ok(recording)
    }

    /// The recorded host.
    #[must_use]
    pub fn host(&self) -> Host {
        self.host.clone()
    }

    fn check(&self) -> Result<(), RecordingError> {
        if self.cycles.is_empty() {
            return Err(RecordingError::Empty);
        }
        for (cycle, readings) in self.cycles.iter().enumerate() {
            for readings in readings {
                let group = readings.group;
                let is_misplaced = |place: &u32| {
                    let source = usize::try_from(*place).ok();
                    let source = source.and_then(|place| self.catalog.sources.get(place));
                    source.is_none_or(|source| source.group != group)
                };
                let mut places = readings.values.iter().map(|reading| reading.source);
                if let Some(place) = places.find(is_misplaced) {
                    return Err(RecordingError::Misplaced {
                        cycle,
                        group,
                        place,
                    });
                }
            }
        }
        Ok(())
    }
}

/// Plays a recording again and again, a cycle in each beat. Its counters
/// keep growing: when it begins anew they go on from where they were.
pub struct Replay {
    clock: Arc<dyn TimeProvider>,
    /// What is still to be told: the catalog, once.
    catalog: Option<Catalog>,
    cycles: Vec<Vec<Readings>>,
    /// What each counter grows by from one beginning to the next.
    growth: HashMap<Counter, u64>,
    /// How often the cycles were played, and which of them is now; `None`
    /// before the first.
    position: Option<(u64, usize)>,
}

impl fmt::Debug for Replay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Replay");
        let debug = debug.field("position", &self.position);
        debug.finish_non_exhaustive()
    }
}

impl Replay {
    #[must_use]
    pub fn new(recording: Recording, clock: Arc<dyn TimeProvider>) -> Self {
        let mut cycles = recording.cycles;
        let mut laps: HashMap<Counter, Lap> = HashMap::new();
        for readings in cycles.iter_mut().flatten() {
            for_each_counter(readings, |counter, count, modulus| {
                laps.entry(counter).or_default().go_on(*count, modulus);
            });
        }
        let growth = |(counter, lap): (Counter, Lap)| (counter, lap.growth());
        Self {
            clock,
            catalog: Some(recording.catalog),
            cycles,
            growth: laps.into_iter().map(growth).collect(),
            position: None,
        }
    }

    const fn advance(&mut self) {
        self.position = Some(match self.position {
            None => (0, 0),
            Some((played, cycle)) if cycle + 1 < self.cycles.len() => (played, cycle + 1),
            Some((played, _)) => (played + 1, 0),
        });
    }
}

impl Adapter for Replay {
    fn discover(&mut self) -> Option<Catalog> {
        self.catalog.take()
    }

    /// The first group of a beat begins the next cycle. The processes are
    /// the recorded ones, whoever asks.
    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        if group == ReadGroup::Cpu {
            self.advance();
        }
        let (played, cycle) = self.position.unwrap_or_default();
        let mut of_cycle = self.cycles.get(cycle).into_iter().flatten();
        let recorded = of_cycle.find(|readings| readings.group == group);
        let mut readings = recorded.cloned().unwrap_or_else(|| Readings::new(group, 0));
        readings.at_ns = self.clock.now_boot_ns();
        // The moments between two beats were told on the clock of another
        // boot.
        readings.earlier.clear();
        for_each_counter(&mut readings, |counter, count, modulus| {
            let growth = self.growth.get(&counter).copied().unwrap_or(0);
            let grown = count.saturating_add(growth.saturating_mul(played));
            *count = modulus.map_or(grown, |modulus| grown.checked_rem(modulus).unwrap_or(0));
        });
        readings
    }
}

/// Which of the numbers of a recording that only grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Counter {
    /// The one a source counts, or the part of its two.
    Source(u32),
    /// The other of the two.
    Whole(u32),
    /// The ticks of a process and of its descendants.
    Process(Pid, u64),
    Descendants(Pid, u64),
}

/// Hands `each` every counter of `readings`, and where it begins again at
/// zero if it does.
fn for_each_counter(readings: &mut Readings, mut each: impl FnMut(Counter, &mut u64, Option<u64>)) {
    for reading in &mut readings.values {
        let source = reading.source;
        match &mut reading.sample {
            Ok(Sample::Count(count)) => each(Counter::Source(source), count, None),
            Ok(Sample::Energy { counted, modulus }) => {
                each(Counter::Source(source), counted, Some(*modulus));
            }
            Ok(Sample::Share { part, whole }) => {
                each(Counter::Source(source), part, None);
                each(Counter::Whole(source), whole, None);
            }
            Ok(Sample::Level(_)) | Err(_) => {}
        }
    }
    for process in &mut readings.processes {
        let (pid, start) = (process.pid, process.start_ticks);
        each(Counter::Process(pid, start), &mut process.cpu_ticks, None);
        let descendants = process.descendants.as_mut();
        if let Some(ticks) = descendants.and_then(|below| below.cpu_ticks.as_mut()) {
            each(Counter::Descendants(pid, start), ticks, None);
        }
    }
}

/// How far a counter goes while the recording is played once.
#[derive(Debug, Clone, Copy, Default)]
struct Lap {
    last: Option<u64>,
    steps: u64,
    grown: u64,
}

impl Lap {
    const fn go_on(&mut self, count: u64, modulus: Option<u64>) {
        let Some(last) = self.last.replace(count) else {
            return;
        };
        let step = match (count.checked_sub(last), modulus) {
            (Some(step), _) => step,
            (None, Some(modulus)) => modulus.saturating_sub(last).saturating_add(count),
            // It was reset, and nothing says how far it had come.
            (None, None) => 0,
        };
        self.steps += 1;
        self.grown = self.grown.saturating_add(step);
    }

    /// With one more step like the others, from the last cycle to the first.
    fn growth(self) -> u64 {
        let step = self.grown.checked_div(self.steps).unwrap_or(0);
        self.grown.saturating_add(step)
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::metric::Scalar;
    use dgxtop_core::reading::{AdapterId, Missing};
    use dgxtop_core::testing::FakeClock;
    use serde_json::{Value, json};

    use super::*;
    use crate::files::tests::Tree;

    const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/replay/demo.json");

    fn source(metric: &str, group: &str) -> Value {
        json!({
            "id": metric,
            "series": { "metric": metric, "entity": "host", "scope": "host" },
            "group": group, "rank": 0, "quality": "verified", "kind": "measured",
        })
    }

    /// A recording of what the sources of these kinds gave, cycle by cycle.
    fn document(cycles: &Value) -> Value {
        json!({
            "format": "dgxtop-recording/1",
            "host": {
                "id": "a", "boot": "b", "pid_namespace": "pid:[1]", "name": "spark",
                "kernel": null,
            },
            "catalog": { "entities": [], "sources": [
                source("cpu.utilization.user", "cpu"),
                source("memory.used", "memory"),
                source("cpu.power.package", "energy"),
                source("network.rx.bytes_per_second", "interfaces"),
            ] },
            "cycles": cycles,
        })
    }

    fn read(name: &str, document: &str) -> Result<Recording, RecordingError> {
        let tree = Tree::new(&format!("replay-{name}"));
        tree.write("/recording.json", document);
        Recording::read(&tree.root().place("/recording.json"))
    }

    fn cycle(readings: &[(&str, u32, Value)]) -> Value {
        let readings = readings.iter().map(|(group, source, sample)| {
            let values = json!([{ "source": source, "sample": sample }]);
            json!({ "group": group, "at_ns": 0, "values": values })
        });
        readings.collect()
    }

    fn samples(replay: &mut Replay, group: ReadGroup) -> Vec<Result<Sample, Missing>> {
        let readings = replay.read(group, &[]);
        readings.values.iter().map(|it| it.sample).collect()
    }

    #[test]
    fn the_cpus_reading_begins_the_next_cycle() {
        let share = |part: u64| json!({ "Ok": { "share": { "part": part, "whole": 100 * part } } });
        let level = |bytes: u64| json!({ "Ok": { "level": bytes } });
        let cycles = json!([
            cycle(&[("cpu", 0, share(1)), ("memory", 1, level(7))]),
            cycle(&[
                ("cpu", 0, share(2)),
                ("memory", 1, json!({ "Err": "failed" }))
            ]),
        ]);
        let recording = read("cycles", &document(&cycles).to_string()).unwrap();
        assert!(recording.host().is_replay);
        assert_eq!(recording.host().name, "spark");
        let clock = FakeClock::new(500);
        let mut replay = Replay::new(recording, clock.clone());
        let found = replay.discover().unwrap();
        let kinds = found.sources.iter().map(|source| source.kind);
        assert_eq!(kinds.collect::<Vec<_>>(), [SampleKind::Replay; 4]);
        assert_eq!(replay.discover(), None);
        let first = Ok(Sample::Level(Scalar::Whole(7)));
        let memory = [[first], [first], [Err(Missing::Failed)], [first]];
        for (nth, memory) in memory.into_iter().enumerate() {
            // Whatever is asked twice within a beat is of the same cycle.
            if nth != 1 {
                assert_eq!(samples(&mut replay, ReadGroup::Cpu).len(), 1);
            }
            assert_eq!(samples(&mut replay, ReadGroup::Memory), memory);
        }
        clock.advance_ns(1);
        let readings = replay.read(ReadGroup::Gpu, &[]);
        assert_eq!(readings, Readings::new(ReadGroup::Gpu, 501), "not recorded");
    }

    #[test]
    fn counters_go_on_when_the_recording_begins_anew() {
        let beat = |nth: u64| {
            let share = json!({ "share": { "part": 10 * nth, "whole": 100 * nth } });
            // It passed its end between the first two beats.
            let energy = json!({ "energy": { "counted": (90 + 20 * nth) % 100, "modulus": 100 } });
            let mut cycle = cycle(&[
                ("cpu", 0, json!({ "Ok": share })),
                ("energy", 2, json!({ "Ok": energy })),
                (
                    "interfaces",
                    3,
                    json!({ "Ok": { "count": 1_000 + 5 * nth } }),
                ),
                ("process", 0, Value::Null),
            ]);
            cycle[3] = json!({ "group": "process", "at_ns": 0, "values": [], "processes": [{
                "pid": 42, "start_ticks": 9, "name": "a", "command": "", "uid": null,
                "state": "R", "cpu_ticks": 7 * nth, "rss_bytes": 5,
                "descendants": { "processes": 1, "cpu_ticks": 3 * nth, "rss_bytes": 1 },
            }] });
            cycle
        };
        let cycles: Value = (0..3).map(beat).collect();
        let recording = read("counters", &document(&cycles).to_string()).unwrap();
        let mut replay = Replay::new(recording, FakeClock::new(0));
        for nth in 0..10 {
            let share = Sample::Share {
                part: 10 * nth,
                whole: 100 * nth,
            };
            assert_eq!(samples(&mut replay, ReadGroup::Cpu), [Ok(share)]);
            let energy = Sample::Energy {
                counted: (90 + 20 * nth) % 100,
                modulus: 100,
            };
            assert_eq!(samples(&mut replay, ReadGroup::Energy), [Ok(energy)]);
            let received = Sample::Count(1_000 + 5 * nth);
            assert_eq!(samples(&mut replay, ReadGroup::Interfaces), [Ok(received)]);
            let process = replay.read(ReadGroup::Process, &[]).processes.remove(0);
            assert_eq!((process.cpu_ticks, process.rss_bytes), (7 * nth, Some(5)));
            let below = process.descendants.unwrap();
            assert_eq!((below.cpu_ticks, below.processes), (Some(3 * nth), 1));
        }
    }

    #[test]
    fn a_counter_that_was_reset_goes_on_too() {
        let mut lap = Lap::default();
        assert_eq!(lap.growth(), 0);
        for count in [100, 110, 4, 14] {
            lap.go_on(count, None);
        }
        // Ten and ten, and a mean step of six to the first one again.
        assert_eq!(lap.growth(), 26);
    }

    #[test]
    fn what_cannot_be_played_says_why() {
        let sample = json!({ "Ok": { "count": 1 } });
        let cycles = json!([cycle(&[("cpu", 1, sample.clone())])]);
        let none = document(&json!([]));
        let mut older = none.clone();
        older["format"] = "dgxtop-replay-fixture/1".into();
        for (document, why) in [
            ("[]".to_owned(), "it is no recording: "),
            (
                older.to_string(),
                "it is no recording: unknown variant `dgxtop-replay-fixture/1`",
            ),
            (none.to_string(), "it holds no cycle"),
            (
                document(&cycles).to_string(),
                "a Cpu reading of cycle 0 names source 1",
            ),
        ] {
            let error = read("broken", &document).unwrap_err().to_string();
            assert!(error.starts_with(why), "{error}");
        }
        let beyond = json!([
            cycle(&[("cpu", 0, sample.clone())]),
            cycle(&[("cpu", 9, sample)])
        ]);
        let error = read("beyond", &document(&beyond).to_string()).unwrap_err();
        assert!(matches!(
            error,
            RecordingError::Misplaced {
                cycle: 1,
                place: 9,
                ..
            }
        ));
        let error = Recording::read(Path::new("/none")).unwrap_err();
        assert!(matches!(error, RecordingError::Unreadable(_)));
    }

    /// The recording this repository holds shows every panel something.
    #[test]
    fn the_demo_plays_whole() {
        let recording = Recording::read(Path::new(DEMO)).unwrap();
        let mut replay = Replay::new(recording, FakeClock::new(1));
        let found = replay.discover().unwrap();
        for nth in 0..61 {
            let mut told = 0;
            for group in AdapterId::Replay.groups() {
                let readings = replay.read(*group, &[]);
                told += readings.values.len();
                let of_group = |it: &&dgxtop_core::reading::Source| it.group == *group;
                let expected = found.sources.iter().filter(of_group).count();
                assert!(readings.values.len() <= expected, "{group:?}");
                if *group == ReadGroup::Process {
                    assert_eq!(readings.processes.len(), 2);
                }
            }
            assert!(told + 1 >= found.sources.len(), "cycle {nth}: {told}");
        }
    }
}
