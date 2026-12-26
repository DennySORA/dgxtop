//! The thread of one reader: it asks its adapter whenever something is due,
//! hands over what that gives and tells how the adapter does.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider, until};
use dgxtop_core::ports::{LogLevel, Logger};
use dgxtop_core::reading::{Adapter, AdapterId, Catalog, Moment, ReadGroup, Readings};
use dgxtop_core::schedule::{Beat, Delivery, Look, Schedule, Wanted};
use dgxtop_core::text::sanitize_message;
use dgxtop_core::view::{ReaderState, ReaderStatus};

use super::Place;
use super::child::{Pipes, Process, Silence};
use super::rhythm::{NEVER, Rhythm};
use super::serve::{Answer, Question, ask};

/// Answers a process may miss in a row before it is ended.
const MAX_MISSED: u32 = 3;
/// A driver may take longer to start than to answer.
const START_PATIENCE: Duration = Duration::from_secs(10);
/// The pause before a broken adapter starts again, twice as long each time.
const FIRST_PAUSE_NS: u64 = NANOS_PER_SECOND;
/// The longest one. An adapter that worked for more than this begins with
/// the first pause again.
const LONGEST_PAUSE_NS: u64 = 60 * NANOS_PER_SECOND;

/// The adapter and how it is asked.
enum Worker {
    Here(Box<dyn Adapter>),
    /// Without pipes the process does not run.
    Child(Option<Pipes>),
}

impl Worker {
    /// Asks and waits for `patience`; what is said goes to `heard`.
    fn ask(
        &mut self,
        question: &Question,
        patience: Duration,
        heard: &mut Vec<Answer>,
    ) -> Result<(), Silence> {
        match self {
            Self::Here(adapter) => {
                heard.push(ask(adapter.as_mut(), question).map_err(Silence::Broken)?);
                Ok(())
            }
            Self::Child(Some(pipes)) => pipes.ask(question, Instant::now() + patience, heard),
            Self::Child(None) => Err(Silence::Ended),
        }
    }
}

/// What the adapter does.
#[derive(Debug, Clone, Copy)]
enum Life {
    /// It starts then: at once, or after a pause.
    Down {
        starts_ns: u64,
    },
    Up {
        since_ns: u64,
    },
    /// Nobody wants to know what it reads.
    Away,
}

/// What every reader is given.
#[derive(Clone)]
pub(super) struct Surroundings {
    pub(super) schedule: Arc<Schedule>,
    pub(super) deliveries: Sender<Delivery>,
    pub(super) clock: Arc<dyn TimeProvider>,
    pub(super) logger: Arc<dyn Logger>,
    /// When the readers began, all together.
    pub(super) started_ns: u64,
}

pub(super) struct Reader {
    adapter: AdapterId,
    worker: Worker,
    process: Arc<Process>,
    around: Surroundings,
    rhythm: Rhythm,
    /// What was seen since the last beat, for the next one.
    between: BTreeMap<ReadGroup, Vec<Moment>>,
    life: Life,
    /// Before it starts again the next time it breaks.
    pause_ns: u64,
    status: ReaderStatus,
    told: Option<ReaderStatus>,
    /// When the engine expects it next.
    announced_ns: u64,
    /// The last edition of the schedule it saw.
    seen: u64,
}

impl Reader {
    pub(super) fn new(
        adapter: AdapterId,
        place: Place,
        process: Arc<Process>,
        around: Surroundings,
    ) -> Self {
        Self {
            adapter,
            worker: match place {
                Place::Here(adapter) => Worker::Here(adapter),
                Place::Child => Worker::Child(None),
            },
            process,
            rhythm: Rhythm::new(adapter, around.schedule.grid(), around.started_ns),
            between: BTreeMap::new(),
            around,
            life: Life::Down { starts_ns: 0 },
            pause_ns: FIRST_PAUSE_NS,
            status: ReaderStatus::starting(adapter),
            told: None,
            announced_ns: 0,
            seen: 0,
        }
    }

    /// Reads until the schedule is stopped. The kernel ends a process with
    /// the thread that started it, so this one lives as long.
    pub(super) fn run(mut self) {
        loop {
            let look = self.around.schedule.look(self.seen);
            if look.is_stopped {
                break;
            }
            self.seen = look.edition;
            let wakes_ns = self.turn(&look);
            let sleep = until(self.now_ns(), wakes_ns);
            self.around.schedule.wait(self.seen, sleep);
        }
        self.process.end();
    }

    fn now_ns(&self) -> u64 {
        self.around.clock.now_boot_ns()
    }

    fn is_stopped(&self) -> bool {
        self.around.schedule.look(self.seen).is_stopped
    }

    /// Does what is due; returns when there is something to do again.
    fn turn(&mut self, look: &Look) -> u64 {
        let has_process = matches!(self.worker, Worker::Child(_));
        if has_process && self.adapter == AdapterId::Nvml && !look.wanted.gpus {
            self.put_away();
            return NEVER;
        }
        let result = match self.life {
            Life::Down { starts_ns } if self.now_ns() < starts_ns => return starts_ns,
            Life::Up { .. } => self.read_due(look),
            Life::Down { .. } | Life::Away => self.start().and_then(|()| self.read_due(look)),
        };
        if let Err(why) = result {
            if self.is_stopped() {
                // Whoever ends dgxtop ended the process.
                return NEVER;
            }
            if why != Silence::Late || !self.may_be_late() {
                let ending = self.end_process();
                return self.rest(why, ending);
            }
        }
        let now_ns = self.now_ns();
        let next_ns = self.rhythm.next_ns(now_ns, &look.wanted);
        if next_ns != self.announced_ns {
            // The schedule changed, or it did not read when it had said so.
            self.beat(now_ns, next_ns, Vec::new());
        }
        self.rhythm.wakes_ns(now_ns, &look.wanted)
    }

    /// Reads what is due: first what every view shows, in one delivery, then
    /// what a driver takes its time for, each by itself.
    fn read_due(&mut self, look: &Look) -> Result<(), Silence> {
        let mut due = self.rhythm.due(self.now_ns(), &look.wanted, &look.nudged);
        if due.groups.is_empty() && self.rhythm.discovers(self.now_ns()) {
            self.discover()?;
            due = self.rhythm.due(self.now_ns(), &look.wanted, &look.nudged);
        }
        if due.groups.is_empty() {
            return self.look_between(&look.wanted);
        }
        let (slow, quick): (Vec<_>, Vec<_>) =
            due.groups.into_iter().partition(|group| group.is_slow());
        if !quick.is_empty() {
            self.read(quick, due.at_ns, &look.wanted)?;
        }
        for group in slow {
            self.read(vec![group], due.at_ns, &look.wanted)?;
        }
        Ok(())
    }

    /// Looks at what is due between two beats and keeps it for the next one:
    /// nobody is woken for it.
    fn look_between(&mut self, wanted: &Wanted) -> Result<(), Silence> {
        let groups = self.rhythm.looks(self.now_ns(), wanted);
        if groups.is_empty() {
            return Ok(());
        }
        for group in &groups {
            self.rhythm.looked(*group, self.now_ns());
        }
        let processes = Vec::new();
        let (readings, result) = self.ask(&Question::Read { groups, processes });
        for read in readings {
            self.between.entry(read.group).or_default().push(Moment {
                at_ns: read.at_ns,
                values: read.values,
            });
        }
        result
    }

    fn discover(&mut self) -> Result<(), Silence> {
        let (readings, result) = self.ask(&Question::Discover);
        if matches!(result, Ok(()) | Err(Silence::Late)) {
            self.rhythm.discovered(self.now_ns());
        }
        if !readings.is_empty() {
            // They came too late for their own beat.
            self.beat(self.now_ns(), self.announced_ns, readings);
        }
        result
    }

    /// Reads `groups`, due at `due_ns`, and hands over what they gave.
    fn read(
        &mut self,
        groups: Vec<ReadGroup>,
        due_ns: u64,
        wanted: &Wanted,
    ) -> Result<(), Silence> {
        let processes = if groups.contains(&ReadGroup::Process) {
            wanted.processes.clone()
        } else {
            Vec::new()
        };
        let asked = groups.clone();
        let (mut readings, result) = self.ask(&Question::Read { groups, processes });
        for readings in &mut readings {
            if let Some(between) = self.between.remove(&readings.group) {
                readings.earlier = between;
            }
        }
        let done_ns = self.now_ns();
        for group in asked {
            let read = readings.iter().rfind(|readings| readings.group == group);
            self.rhythm
                .done(group, due_ns, read, done_ns, wanted.interval_ms);
        }
        if result.is_ok() || !readings.is_empty() {
            let next_ns = self.rhythm.next_ns(done_ns, wanted);
            self.beat(due_ns, next_ns, readings);
        }
        result
    }

    // ----- the adapter ------------------------------------------------------

    fn start(&mut self) -> Result<(), Silence> {
        if let Worker::Child(pipes) = &mut self.worker {
            if self.process.ending().is_none() {
                return Err(Silence::Held);
            }
            let started = self.process.start(self.adapter);
            *pipes =
                Some(started.map_err(|error| Silence::Broken(format!("cannot start: {error}")))?);
        }
        self.life = Life::Up {
            since_ns: self.now_ns(),
        };
        self.status = ReaderStatus {
            pid: self.process.pid(),
            last_answer_ns: self.status.last_answer_ns,
            ..ReaderStatus::starting(self.adapter)
        };
        self.tell();
        // The others may have been ended just before it was there.
        if self.is_stopped() {
            return Err(Silence::Ended);
        }
        Ok(())
    }

    /// Asks the adapter: what it read, also for an earlier question, and
    /// whether it answered this one. What it found is handed over at once.
    fn ask(&mut self, question: &Question) -> (Vec<Readings>, Result<(), Silence>) {
        let patience = if self.status.state == ReaderState::Starting {
            START_PATIENCE
        } else {
            question.patience()
        };
        let mut heard = Vec::new();
        let result = self.worker.ask(question, patience, &mut heard);
        let has_answered = !heard.is_empty();
        let mut readings = Vec::new();
        for answer in heard {
            match answer {
                Answer::Read(read) => readings.extend(read),
                Answer::Found(Some(catalog)) => {
                    // What was read before it names the sources of the last.
                    readings.clear();
                    self.found(catalog);
                }
                Answer::Found(None) => {}
            }
        }
        // Whoever hears that it is well knows already what it found.
        if has_answered {
            self.answered(result.is_ok());
        }
        (readings, result)
    }

    /// The adapter said something; `in_time`, or to an earlier question.
    fn answered(&mut self, in_time: bool) {
        self.status.last_answer_ns = Some(self.now_ns());
        self.status.missed = 0;
        if in_time {
            self.status.state = ReaderState::Healthy;
            self.status.detail = None;
            self.tell();
        }
    }

    /// Whether the adapter is asked on although its answer did not come in
    /// time: not when it never gave one, or missed too many.
    fn may_be_late(&mut self) -> bool {
        self.status.missed += 1;
        if self.status.state == ReaderState::Starting || self.status.missed >= MAX_MISSED {
            return false;
        }
        self.status.state = ReaderState::Failing;
        self.status.detail = Some("no answer in time".to_owned());
        self.tell();
        true
    }

    /// Ends the process, if there is one: how it was, or `None` while the
    /// kernel does not let it go. The next one begins anew.
    fn end_process(&mut self) -> Option<String> {
        if let Worker::Child(pipes) = &mut self.worker {
            *pipes = None;
            let grid = self.around.schedule.grid();
            self.rhythm = Rhythm::new(self.adapter, grid, self.around.clock.now_boot_ns());
        }
        self.process.end()
    }

    /// Nobody wants to know: what it found is gone, and so is its process.
    fn put_away(&mut self) {
        if matches!(self.life, Life::Away) {
            return;
        }
        self.end_process();
        self.life = Life::Away;
        self.pause_ns = FIRST_PAUSE_NS;
        self.status = ReaderStatus {
            state: ReaderState::Off,
            last_answer_ns: self.status.last_answer_ns,
            ..ReaderStatus::starting(self.adapter)
        };
        self.tell();
        self.found(Catalog::default());
        self.beat(self.now_ns(), NEVER, Vec::new());
    }

    /// The adapter broke and rests before it starts again; not beside its
    /// old process, whose `ending` is `None` while the kernel holds it.
    /// Returns when.
    fn rest(&mut self, why: Silence, ending: Option<String>) -> u64 {
        let now_ns = self.now_ns();
        if let Life::Up { since_ns } = self.life
            && now_ns.saturating_sub(since_ns) > LONGEST_PAUSE_NS
        {
            self.pause_ns = FIRST_PAUSE_NS;
        }
        let starts_ns = now_ns + self.pause_ns;
        self.life = Life::Down { starts_ns };
        self.status.restarts_at_ns = Some(starts_ns);
        let pause_s = self.pause_ns / NANOS_PER_SECOND;
        self.pause_ns = LONGEST_PAUSE_NS.min(self.pause_ns * 2);
        self.status.state = if ending.is_some() {
            self.status.pid = None;
            ReaderState::Restarting
        } else {
            ReaderState::Stuck
        };
        let why = match why {
            Silence::Broken(why) => Some(sanitize_message(&why)),
            Silence::Late => Some(format!("{} answers missed in a row", self.status.missed)),
            Silence::Ended => Some(format!("it ended: {}", ending.unwrap_or_default())),
            // As told when it was to be ended.
            Silence::Held => None,
        };
        if let Some(why) = why {
            let told = format!(
                "{}: {why}; starts again in {pause_s} s",
                self.adapter.name()
            );
            self.around.logger.log(LogLevel::Warn, "readers", &told);
            self.status.detail = Some(why);
        }
        self.tell();
        // Nobody waits for it meanwhile.
        self.beat(now_ns, NEVER, Vec::new());
        starts_ns
    }

    // ----- what the engine hears --------------------------------------------

    fn found(&mut self, catalog: Catalog) {
        self.rhythm.offer(&catalog);
        // Its readings name their sources by their place in the last one.
        self.between.clear();
        self.send(Delivery::Catalog(self.adapter, catalog));
    }

    fn beat(&mut self, due_ns: u64, next_ns: u64, readings: Vec<Readings>) {
        self.announced_ns = next_ns;
        self.send(Delivery::Beat(Beat {
            adapter: self.adapter,
            due_ns,
            next_ns,
            readings,
        }));
    }

    /// Tells of the status when it changed. That the adapter answered once
    /// more, its readings tell.
    fn tell(&mut self) {
        let is_news = self.told.as_ref().is_none_or(|told| {
            let same_but_later = ReaderStatus {
                last_answer_ns: self.status.last_answer_ns,
                ..told.clone()
            };
            same_but_later != self.status
        });
        if is_news {
            self.told = Some(self.status.clone());
            self.send(Delivery::Status(self.status.clone()));
        }
    }

    /// Without an engine nobody is left to tell.
    fn send(&self, delivery: Delivery) {
        self.around.deliveries.send(delivery).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use crossbeam_channel::{Receiver, unbounded};
    use dgxtop_core::clock::{Grid, ms_to_ns};
    use dgxtop_core::identity::{Pid, Series};
    use dgxtop_core::metric::{Metric, Scalar};
    use dgxtop_core::reading::{Sample, Source};
    use dgxtop_core::testing::{FakeClock, MemoryLogger};

    use super::*;

    /// 300 ms after a full second.
    const FULL_SECOND_MS: u64 = 1_000_000;

    /// Gives a count for the CPU and levels for the rest.
    struct Fake {
        groups: Vec<ReadGroup>,
        clock: Arc<FakeClock>,
        breaks: Arc<AtomicBool>,
        has_told: bool,
    }

    impl Fake {
        fn may_break(&self) {
            assert!(!self.breaks.load(Ordering::SeqCst), "the driver is gone");
        }
    }

    impl Adapter for Fake {
        fn discover(&mut self) -> Option<Catalog> {
            self.may_break();
            let mut catalog = Catalog::default();
            for group in &self.groups {
                let series = Series::new(Metric::MemoryTotal, "memory", "system");
                catalog.add(Source::new("a:b", series, *group));
            }
            (!std::mem::replace(&mut self.has_told, true)).then_some(catalog)
        }

        fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
            self.may_break();
            let mut readings = Readings::new(group, self.clock.now_boot_ns());
            readings.tell(
                0,
                Ok(if group == ReadGroup::Cpu {
                    Sample::Count(1)
                } else {
                    Sample::Level(Scalar::Whole(1))
                }),
            );
            readings
        }
    }

    struct Rig {
        clock: Arc<FakeClock>,
        logger: Arc<MemoryLogger>,
        breaks: Arc<AtomicBool>,
        reader: Reader,
        deliveries: Receiver<Delivery>,
    }

    impl Rig {
        fn new(groups: &[ReadGroup]) -> Self {
            let clock = FakeClock::new(ms_to_ns(FULL_SECOND_MS + 300));
            let logger = Arc::new(MemoryLogger::default());
            let breaks = Arc::new(AtomicBool::new(false));
            let (sender, deliveries) = unbounded();
            let wanted = Wanted {
                interval_ms: 1_000,
                gpus: true,
                gpu_details: false,
                system_details: false,
                processes: Vec::new(),
            };
            let around = Surroundings {
                schedule: Arc::new(Schedule::new(wanted, Grid::default())),
                deliveries: sender,
                clock: clock.clone(),
                logger: logger.clone(),
                started_ns: clock.now_boot_ns(),
            };
            let adapter = Fake {
                groups: groups.to_vec(),
                clock: clock.clone(),
                breaks: Arc::clone(&breaks),
                has_told: false,
            };
            let place = Place::Here(Box::new(adapter));
            let process = Arc::new(Process::default());
            Self {
                clock,
                logger,
                breaks,
                reader: Reader::new(AdapterId::Replay, place, process, around),
                deliveries,
            }
        }

        /// One turn at `ms` after the full second: when the next one is, and
        /// what the engine heard, a beat as when it was due, when the next
        /// is, what was read and how often it was looked at before.
        fn turn(&mut self, ms: u64) -> (u64, Vec<String>) {
            let after = |ns: u64| (ns != NEVER).then(|| ns / 1_000_000 - FULL_SECOND_MS);
            self.clock.set_boot_ns(ms_to_ns(FULL_SECOND_MS + ms));
            let look = self.reader.around.schedule.look(self.reader.seen);
            self.reader.seen = look.edition;
            let wakes_ns = self.reader.turn(&look);
            let heard = self.deliveries.try_iter().map(|delivery| match delivery {
                Delivery::Catalog(_, catalog) => format!("{} sources", catalog.sources.len()),
                Delivery::Beat(beat) => {
                    let groups = beat.readings.iter().map(|read| {
                        let looks = "+".repeat(read.earlier.len());
                        format!("{:?}{looks}", read.group)
                    });
                    let groups = groups.collect::<Vec<_>>().join(", ");
                    let next =
                        after(beat.next_ns).map_or_else(|| "never".into(), |ms| ms.to_string());
                    format!("{} > {next} [{groups}]", after(beat.due_ns).unwrap())
                }
                Delivery::Status(status) => format!("{:?}", status.state),
            });
            let heard = heard.collect();
            (after(wakes_ns).unwrap_or(NEVER), heard)
        }

        fn change(&self, change: impl FnOnce(&mut Wanted)) {
            self.reader.around.schedule.change(change);
        }
    }

    #[test]
    fn a_beat_is_what_every_view_shows_and_then_what_takes_long() {
        use ReadGroup::{Cpu, GpuCounters, GpuHealth, Memory, Pcie};
        let mut rig = Rig::new(&[GpuHealth, Memory, Pcie, Cpu, GpuCounters]);
        let (next, heard) = rig.turn(300);
        let expected = [
            "Starting",
            "5 sources",
            "Healthy",
            "300 > 550 [Cpu, Memory]",
            "300 > 550 [GpuHealth]",
        ];
        assert_eq!((next, heard), (550, expected.map(str::to_owned).to_vec()));
        assert_eq!(rig.turn(550), (750, vec!["550 > 1000 [Cpu]".into()]));
        assert_eq!(rig.turn(750), (1_000, vec![]), "it only looked");
        // It woke a little late; the engine is told when it was due.
        let heard = vec!["1000 > 2000 [Cpu+, Memory]".into()];
        assert_eq!(rig.turn(1_002), (1_250, heard));
        // What is asked for between two beats moves neither.
        rig.reader.around.schedule.nudge(Memory);
        let heard = vec!["1260 > 2000 [Memory]".into()];
        assert_eq!(rig.turn(1_260), (1_250, heard), "and the look right after");
        assert_eq!(rig.turn(1_260), (1_500, vec![]));
        rig.change(|wanted| wanted.gpu_details = true);
        let (_, heard) = rig.turn(1_500);
        assert_eq!(heard, ["1500 > 2000 [GpuCounters]", "1500 > 2000 [Pcie]"]);
        rig.turn(1_501);
        let (_, heard) = rig.turn(2_000);
        assert_eq!(heard[0], "2000 > 3000 [Cpu++, Memory]");
        // Nothing to read now, but the engine must not wait at 3000.
        rig.turn(2_250);
        rig.change(|wanted| wanted.interval_ms = 5_000);
        assert_eq!(rig.turn(2_260), (2_500, vec!["2260 > 5000 []".into()]));
    }

    #[test]
    fn an_adapter_that_panics_rests_and_is_asked_again() {
        let mut rig = Rig::new(&[ReadGroup::Memory]);
        rig.breaks.store(true, Ordering::SeqCst);
        let expected = ["Starting", "Restarting", "300 > never []"];
        let broke = (1_300, expected.map(str::to_owned).to_vec());
        assert_eq!(rig.turn(300), broke);
        let detail = rig.reader.status.detail.clone();
        assert_eq!(detail.as_deref(), Some("panicked: the driver is gone"));
        assert_eq!(rig.turn(800), (1_300, vec![]), "it rests");
        // The next pause is twice as long.
        assert_eq!(rig.turn(1_300).0, 3_300);
        rig.breaks.store(false, Ordering::SeqCst);
        let (next, heard) = rig.turn(3_300);
        let expected = ["Starting", "1 sources", "Healthy", "3300 > 4000 [Memory]"];
        assert_eq!((next, heard), (4_000, expected.map(str::to_owned).to_vec()));
        assert_eq!(rig.reader.status.detail, None);
        // It broke in a reading: what there is it has told already.
        rig.breaks.store(true, Ordering::SeqCst);
        assert_eq!(rig.turn(4_000).0, 8_000);
        rig.breaks.store(false, Ordering::SeqCst);
        let (_, heard) = rig.turn(8_000);
        let expected = ["Starting", "Healthy", "8000 > 9000 [Memory]"];
        assert_eq!(heard, expected);
        let logged = rig.logger.records();
        assert_eq!(logged.len(), 3);
        assert_eq!(
            logged[1].2,
            "replay: panicked: the driver is gone; starts again in 2 s"
        );
    }

    #[test]
    fn no_process_starts_beside_one_the_kernel_holds() {
        let mut rig = Rig::new(&[ReadGroup::Memory]);
        rig.turn(300);
        rig.reader.status.pid = Some(42);
        rig.reader.status.missed = MAX_MISSED;
        let now_ns = rig.clock.now_boot_ns();
        assert_eq!(
            rig.reader.rest(Silence::Late, None),
            now_ns + FIRST_PAUSE_NS
        );
        assert_eq!(rig.reader.status.state, ReaderState::Stuck);
        assert_eq!(rig.reader.status.pid, Some(42), "it is still there");
        // Looked at again and again, it is told once.
        rig.reader.rest(Silence::Held, None);
        assert_eq!(rig.reader.status.state, ReaderState::Stuck);
        assert_eq!(
            rig.reader.status.detail.as_deref(),
            Some("3 answers missed in a row")
        );
        assert_eq!(rig.logger.records().len(), 1);
    }
}
