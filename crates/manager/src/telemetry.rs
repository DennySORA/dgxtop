//! What the readers hand over, put together: the state, whose word it still
//! waits for, and which processes it is about.
//!
//! The readers of one beat answer within milliseconds of each other. The
//! state is made whole once for all of them, so the screen changes once: it
//! waits for whoever is still to answer, but for no longer than
//! [`PATIENCE_NS`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dgxtop_core::clock::ms_to_ns;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::{EntityId, Pid};
use dgxtop_core::reading::{AdapterId, GpuProcessList, ReadGroup};
use dgxtop_core::schedule::{Beat, Delivery, Schedule};
use dgxtop_core::snapshot::Host;
use dgxtop_core::view::{ReaderState, ReaderStatus};
use dgxtop_state::State;

/// How long the first answer of a beat waits for the others.
const PATIENCE_NS: u64 = ms_to_ns(25);
/// Processes asked about at most.
const MAX_FOLLOWED: usize = 256;

/// What dgxtop knows now, and what it has read for that.
#[derive(Debug)]
pub struct Telemetry {
    state: State,
    schedule: Arc<Schedule>,
    readers: Vec<ReaderStatus>,
    /// When each reader reads again, as far as it said so.
    next_ns: BTreeMap<AdapterId, u64>,
    followed: Followed,
    unsettled: Option<Unsettled>,
}

/// Readings the state took in that nothing was worked out from yet.
#[derive(Debug, Clone, Copy)]
struct Unsettled {
    /// The beat they are of.
    due_ns: u64,
    /// The others are waited for until then.
    until_ns: u64,
}

/// The processes the process table is about.
#[derive(Debug, Default)]
struct Followed {
    on_gpus: BTreeMap<EntityId, BTreeSet<Pid>>,
    /// The runs that go on, also those that left their GPU.
    runs: Vec<Pid>,
    asked: Vec<Pid>,
}

impl Telemetry {
    /// Nothing known yet of `host`, which `adapters` read as `schedule`
    /// says.
    #[must_use]
    pub fn new(host: Host, adapters: &[AdapterId], schedule: Arc<Schedule>) -> Self {
        Self {
            state: State::new(host, schedule.look(0).wanted.interval_ms),
            schedule,
            readers: adapters
                .iter()
                .copied()
                .map(ReaderStatus::starting)
                .collect(),
            next_ns: BTreeMap::new(),
            followed: Followed::default(),
            unsettled: None,
        }
    }

    #[must_use]
    pub const fn state(&self) -> &State {
        &self.state
    }

    pub(crate) fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    /// How each reader does.
    #[must_use]
    pub fn readers(&self) -> &[ReaderStatus] {
        &self.readers
    }

    /// Takes what a reader hands over. Returns whether the reader does
    /// better or worse than before, which nobody should wait for a beat to
    /// hear.
    pub fn take(&mut self, delivery: Delivery, now_ns: u64) -> bool {
        match delivery {
            Delivery::Catalog(adapter, catalog) => {
                self.state.set_catalog(adapter, catalog);
                let snapshot = self.state.snapshot();
                self.followed
                    .on_gpus
                    .retain(|gpu, _| snapshot.entity(gpu).is_some());
                false
            }
            Delivery::Status(status) => self.take_status(status),
            Delivery::Beat(beat) => {
                self.take_beat(beat, now_ns);
                false
            }
        }
    }

    fn take_status(&mut self, status: ReaderStatus) -> bool {
        let mut readers = self.readers.iter_mut();
        let Some(known) = readers.find(|reader| reader.adapter == status.adapter) else {
            return false;
        };
        let is_news = (known.state, &known.detail) != (status.state, &status.detail);
        *known = status;
        is_news
    }

    /// A beat without readings only says when the next one is.
    fn take_beat(&mut self, beat: Beat, now_ns: u64) {
        self.next_ns.insert(beat.adapter, beat.next_ns);
        let Some(answered_ns) = beat.readings.iter().map(|read| read.at_ns).max() else {
            return;
        };
        let mut readers = self.readers.iter_mut();
        if let Some(reader) = readers.find(|reader| reader.adapter == beat.adapter) {
            reader.last_answer_ns = Some(answered_ns);
        }
        let unsettled = self.unsettled.get_or_insert(Unsettled {
            due_ns: beat.due_ns,
            until_ns: now_ns + PATIENCE_NS,
        });
        unsettled.due_ns = unsettled.due_ns.max(beat.due_ns);
        for readings in beat.readings {
            if readings.group == ReadGroup::GpuProcess {
                self.followed.take_lists(&readings.gpu_lists);
                self.ask_about_followed();
            }
            self.state.apply(beat.adapter, readings);
        }
    }

    /// When the state is to be made whole: at once when everybody answered,
    /// `None` while there is nothing new.
    #[must_use]
    pub fn settles_at(&self) -> Option<u64> {
        let unsettled = self.unsettled?;
        let is_awaited = |reader: &ReaderStatus| {
            let next_ns = self.next_ns.get(&reader.adapter);
            matches!(reader.state, ReaderState::Starting | ReaderState::Healthy)
                && next_ns.is_none_or(|next_ns| *next_ns <= unsettled.due_ns)
        };
        let has_all = !self.readers.iter().any(is_awaited);
        Some(if has_all { 0 } else { unsettled.until_ns })
    }

    /// Works out what follows from everything read so far.
    pub fn settle(&mut self, now_ns: u64) {
        self.unsettled = None;
        self.state.settle(now_ns);
    }

    /// Whether everything there is to read was read, and often enough for a
    /// rate: what a single look at the host waits for. A reader in trouble
    /// has nothing to add.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        let is_done = |reader: &ReaderStatus| match reader.state {
            ReaderState::Starting => false,
            ReaderState::Healthy => self.state.is_complete(reader.adapter),
            _ => true,
        };
        self.unsettled.is_none() && self.readers.iter().all(is_done)
    }

    // ----- what is read -----------------------------------------------------

    /// Everything is read every `interval_ms` from now on, and the GPUs or
    /// not.
    pub fn read_every(&mut self, interval_ms: u32, gpus: bool) {
        self.state.set_interval(interval_ms);
        self.schedule.change(|wanted| {
            wanted.interval_ms = interval_ms;
            wanted.gpus = gpus;
        });
    }

    /// Somebody looks at `view`: what only it shows is read too, what only
    /// the one before showed no more.
    pub fn show(&self, view: ViewKind) {
        self.schedule.change(|wanted| {
            wanted.gpu_details = view == ViewKind::GpuDetail;
            wanted.system_details = view == ViewKind::System;
        });
    }

    /// Has the processes read again, now: one of them ended.
    pub fn look_at_processes(&self) {
        for group in [ReadGroup::Process, ReadGroup::GpuProcess] {
            self.schedule.nudge(group);
        }
    }

    /// Follows `runs` beside what the GPUs list.
    pub fn follow_runs(&mut self, runs: Vec<Pid>) {
        self.followed.runs = runs;
        self.ask_about_followed();
    }

    /// Asks about a process that is new at once: its row and its run wait
    /// for no beat.
    fn ask_about_followed(&mut self) {
        let followed = self.followed.pids();
        if followed == self.followed.asked {
            return;
        }
        let asked = &self.followed.asked;
        let has_new = followed.iter().any(|pid| !asked.contains(pid));
        self.schedule
            .change(|wanted| wanted.processes.clone_from(&followed));
        self.followed.asked = followed;
        if has_new {
            self.schedule.nudge(ReadGroup::Process);
            // The beat waits for its word on them.
            self.next_ns.remove(&AdapterId::Procfs);
        }
    }
}

impl Followed {
    /// A list that could not be read says nothing about who is on the GPU.
    fn take_lists(&mut self, lists: &[GpuProcessList]) {
        for list in lists {
            if let Ok(processes) = &list.processes {
                let pids = processes.iter().map(|process| process.pid).collect();
                self.on_gpus.insert(list.gpu.clone(), pids);
            }
        }
    }

    fn pids(&self) -> Vec<Pid> {
        let mut pids = BTreeSet::new();
        for pid in self.on_gpus.values().flatten().chain(&self.runs) {
            if pids.len() == MAX_FOLLOWED {
                break;
            }
            pids.insert(*pid);
        }
        pids.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::clock::Grid;
    use dgxtop_core::entity::{CPU, Entity, EntityKind, SCOPE_HOST, attributes};
    use dgxtop_core::identity::Series;
    use dgxtop_core::metric::{Metric, Scalar};
    use dgxtop_core::process_table::GpuUsageKind;
    use dgxtop_core::reading::{Catalog, GpuProcess, Missing, Readings, Sample, Source};
    use dgxtop_core::schedule::Wanted;
    use dgxtop_core::testing;

    use super::*;

    const MS: u64 = ms_to_ns(1);
    const SECOND: u64 = 1_000 * MS;
    const GPU: &str = "gpu:GPU-a";

    fn telemetry(adapters: &[AdapterId]) -> Telemetry {
        let wanted = Wanted {
            interval_ms: 1_000,
            gpus: true,
            gpu_details: false,
            system_details: false,
            processes: Vec::new(),
        };
        let schedule = Arc::new(Schedule::new(wanted, Grid::default()));
        let mut telemetry = Telemetry::new(testing::host(), adapters, schedule);
        for adapter in adapters {
            telemetry.take(status(*adapter, ReaderState::Healthy), 0);
        }
        telemetry
    }

    fn status(adapter: AdapterId, state: ReaderState) -> Delivery {
        Delivery::Status(ReaderStatus {
            state,
            ..ReaderStatus::starting(adapter)
        })
    }

    fn beat(adapter: AdapterId, due_ns: u64, readings: Vec<Readings>) -> Delivery {
        Delivery::Beat(Beat {
            adapter,
            due_ns,
            next_ns: due_ns + SECOND,
            readings,
        })
    }

    /// Something `adapter` read in the beat of `second`.
    fn read(adapter: AdapterId, second: u64) -> Delivery {
        let due_ns = second * SECOND;
        beat(
            adapter,
            due_ns,
            vec![Readings::new(adapter.groups()[0], due_ns)],
        )
    }

    /// What the GPU's driver lists.
    fn list(second: u64, pids: Result<&[i64], Missing>) -> Delivery {
        let due_ns = second * SECOND;
        let mut readings = Readings::new(ReadGroup::GpuProcess, due_ns);
        readings.gpu_lists = vec![GpuProcessList {
            gpu: GPU.into(),
            processes: pids.map(|pids| {
                let process = |pid: &i64| GpuProcess {
                    pid: Pid::new(*pid).unwrap(),
                    usage: GpuUsageKind::Compute,
                    memory_bytes: None,
                    utilization_percent: None,
                    encoder_percent: None,
                    decoder_percent: None,
                };
                pids.iter().map(process).collect()
            }),
        }];
        beat(AdapterId::Nvml, due_ns, vec![readings])
    }

    fn asked(telemetry: &Telemetry) -> Vec<i32> {
        let wanted = telemetry.schedule.look(0).wanted;
        wanted.processes.iter().map(|pid| pid.get()).collect()
    }

    fn pids(numbers: &[i64]) -> Vec<Pid> {
        numbers.iter().map(|pid| Pid::new(*pid).unwrap()).collect()
    }

    /// The state is made whole when everybody answered for the beat, or
    /// after a moment without the one that is late, whose word then counts
    /// at once.
    #[test]
    fn a_beat_waits_for_its_readers_and_not_for_long() {
        use AdapterId::{Hwmon, Nvml, Procfs};
        let mut telemetry = telemetry(&[Procfs, Hwmon, Nvml]);
        assert_eq!(telemetry.settles_at(), None);
        for (adapter, next_ns) in [(Procfs, 1), (Nvml, 1), (Hwmon, 5)] {
            let next_ns = next_ns * SECOND;
            let announced = Beat {
                adapter,
                due_ns: 0,
                next_ns,
                readings: Vec::new(),
            };
            telemetry.take(Delivery::Beat(announced), 0);
        }
        assert_eq!(telemetry.settles_at(), None, "nothing was read");

        // Hwmon has its turn later.
        telemetry.take(read(Procfs, 1), SECOND + MS);
        assert_eq!(telemetry.settles_at(), Some(SECOND + MS + PATIENCE_NS));
        telemetry.take(read(Nvml, 1), SECOND + 8 * MS);
        assert_eq!(telemetry.settles_at(), Some(0));
        telemetry.settle(SECOND + 8 * MS);
        assert_eq!(telemetry.state().snapshot().revision, 1);
        assert_eq!(telemetry.settles_at(), None);

        telemetry.take(read(Procfs, 2), 2 * SECOND);
        telemetry.settle(2 * SECOND + PATIENCE_NS);
        telemetry.take(read(Nvml, 2), 2 * SECOND + 300 * MS);
        assert_eq!(telemetry.settles_at(), Some(0), "nobody else is awaited");
    }

    #[test]
    fn nobody_waits_for_a_reader_in_trouble() {
        use AdapterId::{Nvml, Procfs};
        let mut telemetry = telemetry(&[Procfs, Nvml]);
        let is_news = telemetry.take(status(Nvml, ReaderState::Stuck), 0);
        assert!(is_news, "that is told at once");
        let same_again = ReaderStatus {
            state: ReaderState::Stuck,
            last_answer_ns: Some(5),
            ..ReaderStatus::starting(Nvml)
        };
        assert!(!telemetry.take(Delivery::Status(same_again), 0));
        assert_eq!(telemetry.readers()[1].last_answer_ns, Some(5));
        telemetry.take(read(Procfs, 1), SECOND);
        assert_eq!(telemetry.readers()[0].last_answer_ns, Some(SECOND));
        assert_eq!(telemetry.settles_at(), Some(0));
    }

    /// A process that is new on a GPU is asked about at once, and the beat
    /// waits for what procfs tells of it, so its row comes whole.
    #[test]
    fn the_processes_on_the_gpus_and_the_runs_are_asked_about() {
        use AdapterId::{Nvml, Procfs};
        let mut telemetry = telemetry(&[Procfs, Nvml]);
        let gpu = Entity::new(GPU, EntityKind::Gpu, "RTX");
        let catalog = Catalog {
            entities: vec![gpu.with(attributes::NVML_INDEX, "0")],
            ..Catalog::default()
        };
        telemetry.take(Delivery::Catalog(Nvml, catalog), 0);
        telemetry.take(read(Procfs, 1), SECOND);
        let before = telemetry.schedule.look(0).edition;
        telemetry.take(list(1, Ok(&[30, 10])), SECOND);
        assert_eq!(asked(&telemetry), [10, 30]);
        let nudged = telemetry.schedule.look(before).nudged;
        assert_eq!(nudged, [ReadGroup::Process]);
        assert_eq!(telemetry.settles_at(), Some(SECOND + PATIENCE_NS));
        telemetry.take(read(Procfs, 1), SECOND + MS);
        assert_eq!(telemetry.settles_at(), Some(0));

        // The same list again asks for nothing.
        let before = telemetry.schedule.look(0).edition;
        telemetry.take(list(2, Ok(&[10, 30])), 2 * SECOND);
        // One the driver did not give says nothing about who is there.
        telemetry.take(list(3, Err(Missing::Failed)), 3 * SECOND);
        assert_eq!(telemetry.schedule.look(0).edition, before);

        // A run goes on without its GPU; who left it and is no run does not.
        telemetry.follow_runs(pids(&[30]));
        telemetry.take(list(4, Ok(&[40])), 4 * SECOND);
        assert_eq!(asked(&telemetry), [30, 40]);
        let gone = Delivery::Catalog(Nvml, Catalog::default());
        telemetry.take(gone, 5 * SECOND);
        telemetry.follow_runs(pids(&[30, 31]));
        assert_eq!(asked(&telemetry), [30, 31]);
    }

    #[test]
    fn the_gpus_come_first_when_there_are_too_many() {
        let mut telemetry = telemetry(&[AdapterId::Nvml]);
        let runs: Vec<i64> = (1..=300).collect();
        telemetry.follow_runs(pids(&runs));
        telemetry.take(list(1, Ok(&[9_000])), SECOND);
        let asked = asked(&telemetry);
        assert_eq!(asked.len(), MAX_FOLLOWED);
        assert_eq!(asked.last(), Some(&9_000));
    }

    /// A single look at the host waits for the rates too, and not for a
    /// reader that has nothing to tell.
    #[test]
    fn everything_is_told_after_the_second_reading_of_a_counter() {
        use AdapterId::{Hwmon, Nvml, Procfs};
        let mut telemetry = telemetry(&[Procfs, Hwmon, Nvml]);
        let mut catalog = Catalog::default();
        let busy = Series::new(Metric::CpuUtilizationTotal, CPU, SCOPE_HOST);
        catalog.add(Source::new("procfs:cpu", busy, ReadGroup::Cpu));
        telemetry.take(Delivery::Catalog(Procfs, catalog), 0);
        telemetry.take(Delivery::Catalog(Hwmon, Catalog::default()), 0);
        telemetry.take(status(Nvml, ReaderState::Starting), 0);
        for second in 1..=2 {
            assert!(!telemetry.is_complete(), "{second}");
            let mut readings = Readings::new(ReadGroup::Cpu, second * SECOND);
            let part = second * 10;
            let whole = second * 100;
            readings.tell(0, Ok(Sample::Share { part, whole }));
            telemetry.take(
                beat(Procfs, second * SECOND, vec![readings]),
                second * SECOND,
            );
            telemetry.settle(second * SECOND);
        }
        assert!(!telemetry.is_complete(), "the GPUs' driver still starts");
        for state in [ReaderState::Restarting, ReaderState::Off] {
            telemetry.take(status(Nvml, state), 0);
            assert!(telemetry.is_complete(), "{state:?}");
        }
        let values = &telemetry.state().snapshot().values;
        let busy = values.get(Metric::CpuUtilizationTotal, CPU, SCOPE_HOST);
        assert_eq!(busy.unwrap().answer, Ok(Scalar::Real(10.0)));
    }
}
