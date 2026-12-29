//! When a reader reads what.
//!
//! Every reader counts on one grid, the whole multiples of a group's period:
//! what is due together is read together, by whichever reader, and a reading
//! out of turn moves nothing. A moment that passed while a reader was busy is
//! left out, never caught up.

use dgxtop_core::clock::{Grid, NANOS_PER_SECOND, ms_to_ns};
use dgxtop_core::reading::{AdapterId, Catalog, ReadGroup, Readings, Sample, SampleKind};
use dgxtop_core::schedule::Wanted;
use dgxtop_core::view::Trend;

/// A counter says nothing before its second reading: that one follows soon.
const SECOND_READING_NS: u64 = ms_to_ns(250);
/// Rates over less than this are noise, unless the interval is as short.
const LEAST_APART_NS: u64 = ms_to_ns(150);
/// The least time between two looks at a counter, as long as its first rate
/// takes.
const LOOKS_APART_NS: u64 = SECOND_READING_NS;
/// How often an adapter looks for what came and went.
const DISCOVERY_NS: u64 = 10 * NANOS_PER_SECOND;
/// The same while there is nothing to read at all.
const EMPTY_DISCOVERY_NS: u64 = 60 * NANOS_PER_SECOND;
/// Nobody knows when there will be something to read.
pub(super) const NEVER: u64 = u64::MAX;

/// The last reading of a group.
#[derive(Debug, Clone, Copy)]
struct Last {
    read_ns: u64,
    /// It was looked at then, for a beat or between two.
    looked_ns: u64,
    /// The reader could go on.
    done_ns: u64,
    /// It gave counters.
    counts: bool,
    /// When they are read again for their first rates.
    second_ns: Option<u64>,
}

/// What is due now.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Due {
    /// The moment of the grid, the same for every reader; now, when it is
    /// read out of turn.
    pub(super) at_ns: u64,
    pub(super) groups: Vec<ReadGroup>,
}

/// What one reader reads, and when it read it last.
#[derive(Debug)]
pub(super) struct Rhythm {
    adapter: AdapterId,
    grid: Grid,
    started_ns: u64,
    /// What there is, in the order it is read in.
    groups: Vec<(ReadGroup, Option<Last>)>,
    /// It is a recording, which has one reading for each beat.
    is_recorded: bool,
    discovered_ns: Option<u64>,
}

impl Rhythm {
    pub(super) const fn new(adapter: AdapterId, grid: Grid, started_ns: u64) -> Self {
        Self {
            adapter,
            grid,
            started_ns,
            groups: Vec::new(),
            is_recorded: false,
            discovered_ns: None,
        }
    }

    /// Reads what `catalog` offers from now on. The processes and the GPUs'
    /// lists are no source in it.
    pub(super) fn offer(&mut self, catalog: &Catalog) {
        let is_offered = |group: ReadGroup| {
            let is_list = matches!(group, ReadGroup::Process | ReadGroup::GpuProcess);
            (is_list && !catalog.entities.is_empty())
                || catalog.sources.iter().any(|source| source.group == group)
        };
        let is_read = |group| self.adapter.groups().contains(&group);
        debug_assert!(
            catalog.sources.iter().all(|source| is_read(source.group)),
            "{:?} offers what stands in the group of another and is never read",
            self.adapter,
        );
        let mut kinds = catalog.sources.iter().map(|source| source.kind);
        self.is_recorded = kinds.any(|kind| kind == SampleKind::Replay);
        let before = std::mem::take(&mut self.groups);
        let last_of = |group| before.iter().find(|(known, _)| *known == group);
        self.groups = self
            .adapter
            .groups()
            .iter()
            .filter(|group| is_offered(**group))
            .map(|group| (*group, last_of(*group).and_then(|(_, last)| *last)))
            .collect();
    }

    /// Whether it is time to look for what came and went.
    pub(super) fn discovers(&self, now_ns: u64) -> bool {
        now_ns >= self.discovery_ns()
    }

    /// Takes down that it was asked for that.
    pub(super) const fn discovered(&mut self, now_ns: u64) {
        self.discovered_ns = Some(now_ns);
    }

    fn discovery_ns(&self) -> u64 {
        let period_ns = if self.groups.is_empty() {
            EMPTY_DISCOVERY_NS
        } else {
            // It goes with a beat, and the beats are not all as late.
            DISCOVERY_NS - LEAST_APART_NS
        };
        self.discovered_ns.map_or(0, |last| last + period_ns)
    }

    /// The groups to read now, with those of `nudged`, also where nobody
    /// looks at them otherwise.
    pub(super) fn due(&self, now_ns: u64, wanted: &Wanted, nudged: &[ReadGroup]) -> Due {
        let mut due = Due {
            at_ns: 0,
            groups: Vec::new(),
        };
        for (group, last) in self.groups.iter().copied() {
            let next_ns = self.next_of(group, last, wanted.interval_ms);
            if next_ns <= now_ns && wanted.wants(group) {
                // More moments may have passed since.
                let step_ns = step_ns(group, wanted.interval_ms);
                let latest_ns = last.map_or(0, |_| self.grid.latest(now_ns, step_ns));
                due.at_ns = due.at_ns.max(next_ns).max(latest_ns);
                due.groups.push(group);
            } else if nudged.contains(&group) {
                due.groups.push(group);
            }
        }
        // Out of turn, or its turn is long over.
        if now_ns - due.at_ns >= ms_to_ns(u64::from(wanted.interval_ms)) {
            due.at_ns = now_ns;
        }
        due
    }

    /// The groups to look at now although their beat is still to come: the
    /// charts are finer than the beats.
    pub(super) fn looks(&self, now_ns: u64, wanted: &Wanted) -> Vec<ReadGroup> {
        self.next_looks(wanted.clone())
            .filter(|(_, at_ns)| *at_ns <= now_ns)
            .map(|(group, _)| group)
            .collect()
    }

    /// Takes down that `group` was looked at.
    pub(super) fn looked(&mut self, group: ReadGroup, at_ns: u64) {
        let mut groups = self.groups.iter_mut();
        if let Some((_, Some(last))) = groups.find(|(known, _)| *known == group) {
            last.looked_ns = at_ns;
        }
    }

    fn next_looks(&self, wanted: Wanted) -> impl Iterator<Item = (ReadGroup, u64)> {
        let interval_ms = wanted.interval_ms;
        let step_ns = ms_to_ns(interval_ms.into()) / Trend::STEPS as u64;
        let is_live = !self.is_recorded;
        let fine = self.groups.iter().filter(move |(group, _)| {
            is_live && group.is_fine() && step_ns >= LOOKS_APART_NS && wanted.wants(*group)
        });
        fine.filter_map(move |(group, last)| {
            // Its first rate comes before anything finer.
            let last = last.filter(|last| last.counts && last.second_ns.is_none())?;
            let at_ns = self.grid.next(last.looked_ns + LEAST_APART_NS, step_ns);
            let is_between = at_ns < self.next_of(*group, Some(last), interval_ms);
            is_between.then_some((*group, at_ns))
        })
    }

    /// When something is read again after `now_ns`.
    pub(super) fn next_ns(&self, now_ns: u64, wanted: &Wanted) -> u64 {
        self.wanted(wanted)
            .map(|(group, last)| {
                let next_ns = self.next_of(group, last, wanted.interval_ms);
                if next_ns > now_ns {
                    next_ns
                } else {
                    self.slot_from(now_ns + 1, group, wanted.interval_ms)
                }
            })
            .min()
            .unwrap_or(NEVER)
    }

    /// When the reader has something to do again. It looks for what came
    /// and went right after a beat, where nobody waits for it; without
    /// anything to read, for the first of it.
    pub(super) fn wakes_ns(&self, now_ns: u64, wanted: &Wanted) -> u64 {
        let discovery_ns = self.discovery_ns();
        let next_ns = self.next_ns(now_ns, wanted);
        if next_ns == NEVER || discovery_ns <= now_ns {
            return discovery_ns;
        }
        let looks = self.next_looks(wanted.clone()).map(|(_, at_ns)| at_ns);
        looks.fold(next_ns, u64::min)
    }

    /// Takes down that `group`, due at `due_ns`, was read, and the reader
    /// was done with it at `done_ns`. Without `readings` it did not answer.
    pub(super) fn done(
        &mut self,
        group: ReadGroup,
        due_ns: u64,
        readings: Option<&Readings>,
        done_ns: u64,
        interval_ms: u32,
    ) {
        let Some((_, last)) = self.groups.iter_mut().find(|(known, _)| *known == group) else {
            return;
        };
        let read_ns = readings.map_or(done_ns, |readings| readings.at_ns);
        let counts = readings.map_or_else(|| last.is_some_and(|last| last.counts), holds_counters);
        let goes_on = last
            .is_some_and(|last| last.counts && read_ns < group.stale_ns(last.read_ns, interval_ms));
        let second_ns = (counts && !goes_on).then(|| {
            // At the same moment for all that began together.
            let together_ns = due_ns + SECOND_READING_NS;
            if together_ns >= read_ns + LEAST_APART_NS {
                together_ns
            } else {
                read_ns + SECOND_READING_NS
            }
        });
        *last = Some(Last {
            read_ns,
            looked_ns: read_ns,
            done_ns,
            counts,
            second_ns,
        });
    }

    fn wanted(&self, wanted: &Wanted) -> impl Iterator<Item = (ReadGroup, Option<Last>)> {
        self.groups
            .iter()
            .copied()
            .filter(|(group, _)| wanted.wants(*group))
    }

    fn next_of(&self, group: ReadGroup, last: Option<Last>, interval_ms: u32) -> u64 {
        let Some(last) = last else {
            return self.started_ns;
        };
        let apart_ns = LEAST_APART_NS.min(ms_to_ns(u64::from(interval_ms)) / 2);
        let earliest_ns = last.done_ns.max(last.read_ns + apart_ns);
        let slot_ns = self.slot_from(earliest_ns, group, interval_ms);
        last.second_ns.map_or(slot_ns, |second| slot_ns.min(second))
    }

    /// The first moment of the grid of `group` from `from_ns` on.
    const fn slot_from(&self, from_ns: u64, group: ReadGroup, interval_ms: u32) -> u64 {
        self.grid.next(from_ns, step_ns(group, interval_ms))
    }
}

/// From one moment of its grid to the next: whole intervals, so it is read
/// with others.
const fn step_ns(group: ReadGroup, interval_ms: u32) -> u64 {
    let interval_ms = if interval_ms == 0 { 1 } else { interval_ms };
    let intervals = group.period_ms(interval_ms).div_ceil(interval_ms);
    ms_to_ns(interval_ms as u64 * intervals as u64)
}

/// Whether the next reading says more than this one.
fn holds_counters(readings: &Readings) -> bool {
    let is_counter = |sample: &Sample| !matches!(sample, Sample::Level(_));
    !readings.processes.is_empty()
        || readings
            .values
            .iter()
            .any(|reading| reading.sample.as_ref().is_ok_and(is_counter))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::entity::{Entity, EntityKind};
    use dgxtop_core::identity::Series;
    use dgxtop_core::metric::{Metric, Scalar};
    use dgxtop_core::reading::Source;

    const MS: u64 = 1_000_000;
    /// 300 ms after a full second.
    const START: u64 = 1_000_300 * MS;

    fn wanted(interval_ms: u32) -> Wanted {
        Wanted {
            interval_ms,
            gpus: true,
            gpu_details: false,
            system_details: false,
            processes: Vec::new(),
        }
    }

    fn rhythm(adapter: AdapterId, groups: &[ReadGroup]) -> Rhythm {
        let mut catalog = Catalog::default();
        for group in groups {
            let series = Series::new(Metric::MemoryTotal, "memory", "system");
            catalog.add(Source::new("a:b", series, *group));
        }
        let mut rhythm = Rhythm::new(adapter, Grid::default(), START);
        rhythm.offer(&catalog);
        rhythm
    }

    fn readings(group: ReadGroup, at_ns: u64) -> Readings {
        let mut readings = Readings::new(group, at_ns);
        readings.tell(
            0,
            Ok(match group {
                ReadGroup::Cpu | ReadGroup::GpuCounters => Sample::Count(7),
                _ => Sample::Level(Scalar::Whole(7)),
            }),
        );
        readings
    }

    /// Runs `rhythm` for `beats` beats, each done `took` after its moment:
    /// when each was due after the start's full second, in milliseconds,
    /// and what was read.
    fn beats(
        rhythm: &mut Rhythm,
        wanted: &Wanted,
        beats: usize,
        took: u64,
    ) -> Vec<(u64, Vec<ReadGroup>)> {
        let mut now = START;
        (0..beats)
            .map(|_| {
                let due = rhythm.due(now, wanted, &[]);
                for group in &due.groups {
                    let read = readings(*group, now);
                    rhythm.done(
                        *group,
                        due.at_ns,
                        Some(&read),
                        now + took,
                        wanted.interval_ms,
                    );
                }
                now = rhythm.next_ns(now + took, wanted).max(now + took);
                ((due.at_ns - 1_000_000 * MS) / MS, due.groups)
            })
            .collect()
    }

    /// When the first four of them are.
    fn moments(rhythm: &mut Rhythm, interval_ms: u32) -> Vec<u64> {
        let told = beats(rhythm, &wanted(interval_ms), 4, 0);
        told.iter().map(|(at, _)| *at).collect()
    }

    #[test]
    fn counters_are_read_twice_at_once_and_everything_on_the_grid() {
        use ReadGroup::{Cpu, Memory};
        let mut rhythm = rhythm(AdapterId::Procfs, &[Memory, Cpu]);
        let told = beats(&mut rhythm, &wanted(1_000), 4, 0);
        let expected = [
            (300, vec![Cpu, Memory]),
            (550, vec![Cpu]),
            (1_000, vec![Cpu, Memory]),
            (2_000, vec![Cpu, Memory]),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn what_changes_slowly_is_read_on_every_fifth_beat() {
        use ReadGroup::{Gpu, GpuHealth};
        let mut rhythm = rhythm(AdapterId::Nvml, &[Gpu, GpuHealth, ReadGroup::Pcie]);
        let told = beats(&mut rhythm, &wanted(1_000), 11, 0);
        let slow: Vec<u64> = told
            .iter()
            .filter(|(_, groups)| groups.contains(&GpuHealth))
            .map(|(at, _)| *at)
            .collect();
        assert_eq!(slow, [300, 5_000, 10_000]);
        assert!(told.iter().all(|(_, groups)| groups[0] == Gpu));
        // A device is asked once a second, whatever the interval; at 400 ms
        // the third beat is the first a second later.
        let mut fast = self::rhythm(AdapterId::Nvml, &[Gpu]);
        assert_eq!(moments(&mut fast, 400), [300, 800, 2_000, 3_200]);
    }

    #[test]
    fn a_short_interval_is_kept() {
        let mut rhythm = rhythm(AdapterId::Procfs, &[ReadGroup::Cpu]);
        assert_eq!(moments(&mut rhythm, 100), [300, 400, 500, 600]);
    }

    #[test]
    fn what_takes_too_long_leaves_moments_out() {
        let mut rhythm = rhythm(AdapterId::Procfs, &[ReadGroup::Memory]);
        let told = beats(&mut rhythm, &wanted(1_000), 4, 2_100 * MS);
        let at: Vec<u64> = told.iter().map(|(at, _)| *at).collect();
        assert_eq!(at, [300, 3_000, 6_000, 9_000]);
    }

    /// When the reader wakes after `now_ns` and what it looks at then.
    fn looks(rhythm: &mut Rhythm, now_ns: u64, interval_ms: u32) -> (u64, Vec<ReadGroup>) {
        let wanted = wanted(interval_ms);
        let wakes_ns = rhythm.wakes_ns(now_ns, &wanted);
        let groups = rhythm.looks(wakes_ns, &wanted);
        for group in &groups {
            rhythm.looked(*group, wakes_ns);
        }
        ((wakes_ns - 1_000_000 * MS) / MS, groups)
    }

    #[test]
    fn counters_are_looked_at_between_two_beats() {
        use ReadGroup::{Cpu, Disk, Memory};
        let mut rhythm = rhythm(AdapterId::Procfs, &[Memory, Cpu, Disk]);
        rhythm.discovered(START);
        let read = |rhythm: &mut Rhythm, group, at_ns| {
            rhythm.done(group, at_ns, Some(&readings(group, at_ns)), at_ns, 1_000);
        };
        read(&mut rhythm, Cpu, START);
        read(&mut rhythm, Memory, START);
        assert_eq!(looks(&mut rhythm, START, 1_000), (550, vec![]), "its rate");
        read(&mut rhythm, Cpu, START + 250 * MS);
        let beat = 1_001_000 * MS;
        let next = |rhythm: &mut Rhythm, at_ns| looks(rhythm, at_ns, 1_000);
        assert_eq!(next(&mut rhythm, START + 250 * MS), (750, vec![Cpu]));
        assert_eq!(next(&mut rhythm, START + 450 * MS), (1_000, vec![]));
        read(&mut rhythm, Cpu, beat);
        assert_eq!(next(&mut rhythm, beat), (1_250, vec![Cpu]));
        // It was busy for a while: that moment is over.
        assert_eq!(next(&mut rhythm, beat + 600 * MS), (1_500, vec![Cpu]));
        // The engine hears of the beats alone.
        assert_eq!(rhythm.next_ns(beat, &wanted(1_000)), beat + 1_000 * MS);
        assert_eq!(looks(&mut rhythm, beat, 900).1, [], "too soon to tell");
        assert_eq!(looks(&mut rhythm, beat, 60_000), (5_000, vec![Cpu]));
        rhythm.is_recorded = true;
        assert_eq!(looks(&mut rhythm, beat, 1_000).1, [], "a recording");
    }

    #[test]
    fn a_reading_right_before_the_grid_stands_for_it() {
        use ReadGroup::Cpu;
        let wanted = wanted(1_000);
        let mut rhythm = rhythm(AdapterId::Procfs, &[Cpu]);
        let read = |rhythm: &mut Rhythm, at_ns: u64| {
            rhythm.done(Cpu, at_ns, Some(&readings(Cpu, at_ns)), at_ns, 1_000);
            rhythm.next_ns(at_ns, &wanted) - 1_000_000 * MS
        };
        assert_eq!(read(&mut rhythm, START), 550 * MS);
        assert_eq!(read(&mut rhythm, START + 600 * MS), 2_000 * MS);
        assert_eq!(read(&mut rhythm, 1_002_000 * MS), 3_000 * MS);
        assert_eq!(read(&mut rhythm, 1_002_500 * MS), 3_000 * MS, "unmoved");
        // Nothing for a minute: the next two readings are the first ones.
        assert_eq!(read(&mut rhythm, 1_062_400 * MS), 62_650 * MS);
    }

    #[test]
    fn what_is_asked_for_is_due_at_once() {
        use ReadGroup::{Cpu, Gpu, GpuCounters, Memory, Pcie};
        let mut wanted = wanted(1_000);
        let mut procfs = rhythm(AdapterId::Procfs, &[Cpu, Memory]);
        beats(&mut procfs, &wanted, 3, 0);
        let now = 1_001_400 * MS;
        let due = procfs.due(now, &wanted, &[Memory]);
        assert_eq!((due.at_ns, due.groups), (now, vec![Memory]));

        let mut nvml = rhythm(AdapterId::Nvml, &[Gpu, GpuCounters, Pcie]);
        let told = beats(&mut nvml, &wanted, 2, 0);
        assert!(told.iter().all(|(_, groups)| groups == &[Gpu]));
        wanted.gpu_details = true;
        let due = nvml.due(now, &wanted, &[]);
        assert_eq!((due.at_ns, &due.groups), (now, &vec![GpuCounters, Pcie]));
        // While they are read, the next beat is the next second's; the
        // counters' second reading comes before it once they are.
        assert_eq!(nvml.next_ns(now, &wanted), 1_002_000 * MS);
        let read = readings(GpuCounters, now);
        nvml.done(GpuCounters, now, Some(&read), now, 1_000);
        assert_eq!(nvml.next_ns(now, &wanted), now + 250 * MS);
    }

    #[test]
    fn a_shorter_interval_is_kept_at_once() {
        let mut rhythm = rhythm(AdapterId::Procfs, &[ReadGroup::Memory]);
        beats(&mut rhythm, &wanted(5_000), 2, 0);
        let now = 1_005_100 * MS;
        assert_eq!(rhythm.next_ns(now, &wanted(5_000)), 1_010_000 * MS);
        assert_eq!(rhythm.next_ns(now, &wanted(1_000)), 1_006_000 * MS);
    }

    #[test]
    fn an_adapter_looks_again_for_what_came_and_went() {
        let wanted = wanted(1_000);
        let mut found = rhythm(AdapterId::Network, &[ReadGroup::Interfaces]);
        assert!(found.discovers(START));
        found.discovered(START);
        assert!(!found.discovers(START + 9_000 * MS));
        // Right after a beat, ten seconds later.
        let read = readings(ReadGroup::Interfaces, 1_009_000 * MS);
        found.done(
            ReadGroup::Interfaces,
            read.at_ns,
            Some(&read),
            read.at_ns,
            1_000,
        );
        assert_eq!(found.wakes_ns(1_009_000 * MS, &wanted), 1_010_000 * MS);
        assert_eq!(found.wakes_ns(1_010_160 * MS, &wanted), START + 9_850 * MS);
        assert!(found.discovers(1_010_160 * MS));

        let mut nothing = Rhythm::new(AdapterId::Nvml, Grid::default(), START);
        nothing.discovered(START);
        assert_eq!(nothing.next_ns(START, &wanted), NEVER, "nobody waits");
        assert_eq!(nothing.wakes_ns(START, &wanted), START + 60_000 * MS);
        // The lists of the processes are named by no source.
        let mut catalog = Catalog::default();
        let gpu = Entity::new("gpu:GPU-a", EntityKind::Gpu, "RTX");
        catalog.entities.push(gpu);
        nothing.offer(&catalog);
        let due = nothing.due(START, &wanted, &[]);
        assert_eq!(due.groups, [ReadGroup::GpuProcess]);
    }
}
