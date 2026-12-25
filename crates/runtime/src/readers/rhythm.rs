//! When a reader reads what.
//!
//! Every reader counts on one grid, the whole multiples of a group's period
//! on the boot clock: what is due together is read together, by whichever
//! reader, and a reading out of turn moves nothing. A moment that passed
//! while a reader was busy is left out, never caught up.

use dgxtop_core::clock::{NANOS_PER_SECOND, ms_to_ns};
use dgxtop_core::reading::{AdapterId, Catalog, ReadGroup, Readings, Sample};
use dgxtop_core::schedule::Wanted;

/// A counter says nothing before its second reading: that one follows soon.
const SECOND_READING_NS: u64 = ms_to_ns(250);
/// Rates over less than this are noise, unless the interval is as short.
const LEAST_APART_NS: u64 = ms_to_ns(150);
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
    started_ns: u64,
    /// What there is, in the order it is read in.
    groups: Vec<(ReadGroup, Option<Last>)>,
    discovered_ns: Option<u64>,
}

impl Rhythm {
    pub(super) const fn new(adapter: AdapterId, started_ns: u64) -> Self {
        Self {
            adapter,
            started_ns,
            groups: Vec::new(),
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

    /// The groups to read now, with those of `nudged`.
    pub(super) fn due(&self, now_ns: u64, wanted: &Wanted, nudged: &[ReadGroup]) -> Due {
        let mut due = Due {
            at_ns: 0,
            groups: Vec::new(),
        };
        for (group, last) in self.wanted(wanted) {
            let next_ns = self.next_of(group, last, wanted.interval_ms);
            if next_ns <= now_ns {
                // More moments may have passed since.
                let step_ns = step_ns(group, wanted.interval_ms);
                let latest_ns = last.map_or(0, |_| now_ns - now_ns % step_ns);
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

    /// When something is read again after `now_ns`.
    pub(super) fn next_ns(&self, now_ns: u64, wanted: &Wanted) -> u64 {
        self.wanted(wanted)
            .map(|(group, last)| {
                let next_ns = self.next_of(group, last, wanted.interval_ms);
                if next_ns > now_ns {
                    next_ns
                } else {
                    slot_from(now_ns + 1, group, wanted.interval_ms)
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
            discovery_ns
        } else {
            next_ns
        }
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
            done_ns,
            counts,
            second_ns,
        });
    }

    fn wanted(&self, wanted: &Wanted) -> impl Iterator<Item = (ReadGroup, Option<Last>)> {
        let details = wanted.gpu_details;
        self.groups
            .iter()
            .copied()
            .filter(move |(group, _)| details || !group.is_on_demand())
    }

    fn next_of(&self, group: ReadGroup, last: Option<Last>, interval_ms: u32) -> u64 {
        let Some(last) = last else {
            return self.started_ns;
        };
        let apart_ns = LEAST_APART_NS.min(ms_to_ns(u64::from(interval_ms)) / 2);
        let earliest_ns = last.done_ns.max(last.read_ns + apart_ns);
        let slot_ns = slot_from(earliest_ns, group, interval_ms);
        last.second_ns.map_or(slot_ns, |second| slot_ns.min(second))
    }
}

/// The first moment of the grid of `group` from `from_ns` on.
fn slot_from(from_ns: u64, group: ReadGroup, interval_ms: u32) -> u64 {
    from_ns
        .checked_next_multiple_of(step_ns(group, interval_ms))
        .unwrap_or(NEVER)
}

/// From one moment of its grid to the next: whole intervals, so it is read
/// with others.
fn step_ns(group: ReadGroup, interval_ms: u32) -> u64 {
    let interval_ms = interval_ms.max(1);
    let intervals = group.period_ms(interval_ms).div_ceil(interval_ms);
    ms_to_ns(u64::from(interval_ms) * u64::from(intervals))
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
            processes: Vec::new(),
        }
    }

    fn rhythm(adapter: AdapterId, groups: &[ReadGroup]) -> Rhythm {
        let mut catalog = Catalog::default();
        for group in groups {
            let series = Series::new(Metric::MemoryTotal, "memory", "system");
            catalog.add(Source::new("a:b", series, *group));
        }
        let mut rhythm = Rhythm::new(adapter, START);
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

        let mut nothing = Rhythm::new(AdapterId::Nvml, START);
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
