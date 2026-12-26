//! The short trends (D-79, D-99): what the series the views draw held in the
//! last minutes, on one grid of even steps.
//!
//! The time from one beat to the next has [`STEPS`](Trend::STEPS) steps,
//! and each holds the mean of what was read of it, so a chart can move on by
//! less than a column and stay true. All series end at the same beat: what
//! the processes hold stands under the RAM in use without being fitted to
//! it. Which GPUs share the RAM is a fact of the catalog, so the reader
//! names them.
//!
//! What a series held before it was first told here comes from the history,
//! as far as that recorded it ([`Trends::recall`], D-174): after a start or
//! with a new interval no chart begins empty.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use dgxtop_core::bars::{Bar, Window};
use dgxtop_core::clock::{Grid, NANOS_PER_SECOND, ms_to_ns};
use dgxtop_core::course::{Course, Span, Told};
use dgxtop_core::entity::{CPU, SCOPE_HOST};
use dgxtop_core::identity::{EntityId, ProcessKey, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::ReadGroup;
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::view::Trend;

/// Beats kept of a series: 4 minutes at one a second.
pub const TREND_BEATS: usize = 240;
/// A chart that moves on by less than a column looks at that many more than
/// it has columns.
const BEATS_BESIDE: usize = 5;
const KEPT_STEPS: usize = TREND_BEATS * Trend::STEPS;
/// Uses of a GPU by a process kept; of more the largest.
const MAX_PROCESS_SERIES: usize = 256;

/// The series kept: those the Overview and the System view draw.
const DRAWN: [Metric; 22] = [
    Metric::CpuUtilizationTotal,
    Metric::MemoryUsed,
    Metric::DiskReadBps,
    Metric::DiskWriteBps,
    Metric::NetRxBps,
    Metric::NetTxBps,
    Metric::GpuUtilizationCompute,
    Metric::GpuTemperature,
    Metric::GpuPowerDraw,
    Metric::GpuMemoryFbUsed,
    Metric::GpuMemoryProcessAllocated,
    Metric::MemoryPrograms,
    Metric::MemoryDevices,
    Metric::MemoryShared,
    Metric::MemoryKernel,
    Metric::MemoryFiles,
    Metric::MemoryFree,
    Metric::CpuTemperaturePackage,
    Metric::CpuTemperatureCluster,
    Metric::SocTemperature,
    Metric::DiskTemperature,
    Metric::BoardTemperature,
];

/// Whether `series` is drawn: of the CPU only the whole is.
pub(crate) fn is_drawn(series: &Series) -> bool {
    DRAWN.contains(&series.metric)
        && (series.metric != Metric::CpuUtilizationTotal
            || (series.entity.as_str() == CPU && series.scope.as_str() == SCOPE_HOST))
}

/// The steps of time, counted from the epoch on.
#[derive(Debug, Clone, Copy, Default)]
struct Steps {
    grid: Grid,
    step_ns: u64,
    /// The first one after the latest beat.
    end: u64,
}

impl Steps {
    /// The time of the steps that are kept before the one number `first`,
    /// which is the next one when nothing was told yet.
    fn before(self, first: Option<u64>) -> Window {
        let second = |step: u64| {
            let at_ns = self.grid.moment(step, self.step_ns);
            i64::try_from(self.grid.count(at_ns, NANOS_PER_SECOND)).unwrap_or(i64::MAX)
        };
        let start_s = second(self.end.saturating_sub(KEPT_STEPS as u64));
        let end_s = second(first.unwrap_or(self.end)) + 1;
        let step_s = i64::try_from(self.step_ns / NANOS_PER_SECOND).unwrap_or(1);
        let step_s = step_s.max(1);
        let count = (end_s - start_s).max(0) / step_s + 1;
        Window {
            start_s,
            step_s,
            count: usize::try_from(count).unwrap_or(0),
        }
    }
}

/// What is known of one step: how much of it, and the levels that was held
/// for, added up.
#[derive(Debug, Clone, Copy, Default)]
struct Fill {
    share: f32,
    sum: f32,
}

impl Fill {
    fn level(self) -> Option<f32> {
        (self.share > 0.0).then(|| self.sum / self.share)
    }
}

/// One series, step by step.
#[derive(Debug, Default)]
struct Line {
    course: Course,
    fills: VecDeque<Fill>,
    /// Which step the first of them is.
    first: u64,
    /// The level told last and until when it is one of the present: it
    /// stands for the steps nothing was told of yet.
    latest: Option<(f32, u64)>,
    /// Beat the series was last seen in.
    seen: u64,
    /// The time before it was first told is asked for no more.
    is_recalled: bool,
}

impl Line {
    fn follow(&mut self, told: &Told<'_>, now_ns: u64, steps: Steps) {
        let mut course = self.course;
        course.follow(told, now_ns, |span| self.fill(span, steps));
        self.course = course;
        self.latest = told.level.map(|level| (narrow(level), told.stale_ns));
    }

    fn fill(&mut self, span: Span, steps: Steps) {
        let Steps { grid, step_ns, .. } = steps;
        let mut from_ns = span.from_ns;
        let mut step = grid.count(from_ns, step_ns);
        while from_ns < span.until_ns {
            let until_ns = grid.moment(step + 1, step_ns).min(span.until_ns);
            let share = (until_ns.saturating_sub(from_ns)).to_f64_lossy() / step_ns.to_f64_lossy();
            if let Some(fill) = self.at(step) {
                fill.share += narrow(share);
                fill.sum += narrow(share * span.level);
            }
            (from_ns, step) = (until_ns.max(from_ns + 1), step + 1);
        }
    }

    /// The step number `step`; none that is older than what is kept.
    fn at(&mut self, step: u64) -> Option<&mut Fill> {
        if self.fills.is_empty() {
            self.first = step;
        }
        let place = usize::try_from(step.checked_sub(self.first)?).ok()?;
        if place >= self.fills.len() + KEPT_STEPS {
            // Nothing was told for longer than is kept.
            self.fills.clear();
            self.first = step;
            return self.at(step);
        }
        if place >= self.fills.len() {
            self.fills.resize(place + 1, Fill::default());
        }
        // One beat is always under way.
        while self.fills.len() > KEPT_STEPS + Trend::STEPS {
            self.fills.pop_front();
            self.first += 1;
        }
        let place = usize::try_from(step.checked_sub(self.first)?).ok()?;
        self.fills.get_mut(place)
    }

    /// Puts what `bars` over `window` held in front of the first step told.
    fn precede(&mut self, bars: &[Bar], window: &Window, steps: Steps) {
        let first = self.first().unwrap_or(steps.end);
        let first_ns = steps.grid.moment(first, steps.step_ns);
        let second_ns = |utc_s: i64| {
            let second = u64::try_from(utc_s).unwrap_or(0);
            steps.grid.moment(second, NANOS_PER_SECOND).min(first_ns)
        };
        let mut before = Self::default();
        for (place, bar) in bars.iter().enumerate() {
            if let Some(level) = bar.mean() {
                let span = Span {
                    from_ns: second_ns(window.bar_start_s(place)),
                    until_ns: second_ns(window.bar_start_s(place + 1)),
                    level,
                };
                before.fill(span, steps);
            }
        }
        if let Some(begun) = before.first() {
            let count = usize::try_from(first.saturating_sub(begun)).unwrap_or(0);
            before.fills.resize(count, Fill::default());
            before.fills.append(&mut self.fills);
            (self.first, self.fills) = (begun, before.fills);
        }
    }

    /// The first step it tells anything of.
    fn first(&self) -> Option<u64> {
        (!self.fills.is_empty()).then_some(self.first)
    }

    /// The level of the step number `step`.
    fn level(&self, step: u64, steps: Steps) -> Option<f32> {
        let place = usize::try_from(step.checked_sub(self.first)?).ok()?;
        let told = self.fills.get(place).and_then(|fill| fill.level());
        let still_to_come = || {
            let (level, stale_ns) = self.latest?;
            let from_ns = steps.grid.moment(step, steps.step_ns);
            (from_ns >= self.course.until_ns() && from_ns < stale_ns).then_some(level)
        };
        told.or_else(still_to_come)
    }

    /// Whether nothing of it is left to draw.
    fn is_over(&self, steps: Steps) -> bool {
        let last = self.first + self.fills.len() as u64;
        self.latest.is_none() && last + KEPT_STEPS as u64 <= steps.end
    }
}

/// What has a trend.
#[derive(Debug, Clone, Copy)]
pub enum Drawn<'a> {
    Series(&'a Series),
    /// What a process holds on a GPU.
    Held(&'a ProcessKey, &'a EntityId),
}

/// The last minutes of every drawn series.
#[derive(Debug)]
pub struct Trends {
    steps: Steps,
    lines: BTreeMap<Series, Line>,
    /// What each process holds on each GPU; a gap while it holds nothing.
    processes: BTreeMap<(ProcessKey, EntityId), Line>,
    beat: u64,
}

impl Default for Trends {
    fn default() -> Self {
        Self::new(Grid::default())
    }
}

impl Trends {
    /// Nothing yet, of beats that lie on `grid`.
    #[must_use]
    pub const fn new(grid: Grid) -> Self {
        Self {
            steps: Steps {
                grid,
                step_ns: 0,
                end: 0,
            },
            lines: BTreeMap::new(),
            processes: BTreeMap::new(),
            beat: 0,
        }
    }

    /// The latest `beats` of `series`, and the few before them that their
    /// chart needs.
    #[must_use]
    pub fn trend(&self, series: &Series, beats: usize) -> Trend {
        let line = self.lines.get(series);
        self.drawn(line.as_slice(), beats, |levels| levels[0])
    }

    /// What the processes of `gpus` hold together. A GPU without a value
    /// makes a gap, never a part of the sum.
    #[must_use]
    pub fn gpu_memory(&self, gpus: &BTreeSet<EntityId>, beats: usize) -> Trend {
        let of = |gpu: &EntityId| {
            let mut held = self.lines.iter();
            let is_it = |(series, _): &(&Series, &Line)| {
                series.metric == Metric::GpuMemoryProcessAllocated && series.entity == *gpu
            };
            held.find(is_it).map(|(_, line)| line)
        };
        let held: Option<Vec<&Line>> = gpus.iter().map(of).collect();
        self.drawn(&held.unwrap_or_default(), beats, |levels| {
            levels.iter().copied().sum()
        })
    }

    /// What `process` holds on `gpus`.
    #[must_use]
    pub fn process_memory(
        &self,
        process: &ProcessKey,
        gpus: &BTreeSet<EntityId>,
        beats: usize,
    ) -> Trend {
        let held = self.processes.iter();
        let held = held.filter(|((key, gpu), _)| key == process && gpus.contains(gpu));
        let held: Vec<&Line> = held.map(|(_, line)| line).collect();
        self.drawn(&held, beats, |levels| {
            levels
                .iter()
                .flatten()
                .copied()
                .reduce(|sum, more| sum + more)
        })
    }

    /// The latest `beats` of `lines`: at each step what `combine` makes of
    /// theirs, from the first of them on.
    fn drawn(
        &self,
        lines: &[&Line],
        beats: usize,
        combine: impl Fn(&[Option<f32>]) -> Option<f32>,
    ) -> Trend {
        let end = self.steps.end;
        let first = lines.iter().filter_map(|line| line.first()).min();
        let first = first.unwrap_or(end);
        let beats = beats.saturating_add(BEATS_BESIDE).min(TREND_BEATS);
        let kept = (beats * Trend::STEPS) as u64;
        let mut levels = vec![None; lines.len()];
        let steps = (first.max(end.saturating_sub(kept))..end).map(|step| {
            for (level, line) in levels.iter_mut().zip(lines) {
                *level = line.level(step, self.steps);
            }
            combine(&levels)
        });
        Trend {
            steps: steps.collect(),
            end_ns: self.steps.grid.moment(end, self.steps.step_ns),
            step_ns: self.steps.step_ns,
        }
    }

    /// Asks `recorded` once for each new one what it was before: a mean for
    /// every bar of the window, or `None` where that is not known yet.
    pub fn recall(&mut self, mut recorded: impl FnMut(Drawn<'_>, &Window) -> Option<Vec<Bar>>) {
        let steps = self.steps;
        let lines = self.lines.iter_mut();
        let lines = lines.map(|(series, line)| (Drawn::Series(series), line));
        let held = self.processes.iter_mut();
        let held = held.map(|((process, gpu), line)| (Drawn::Held(process, gpu), line));
        for (drawn, line) in lines.chain(held).filter(|(_, line)| !line.is_recalled) {
            let window = steps.before(line.first());
            if let Some(bars) = recorded(drawn, &window) {
                line.precede(&bars, &window, steps);
                line.is_recalled = true;
            }
        }
    }

    /// Takes what `snapshot` tells at `now_ns`. With a new interval they
    /// begin again: their steps are parts of it.
    pub fn record(&mut self, snapshot: &Snapshot, now_ns: u64) {
        let step_ns = ms_to_ns(snapshot.interval_ms.max(1).into()) / Trend::STEPS as u64;
        if self.steps.step_ns != step_ns {
            *self = Self::new(self.steps.grid);
            self.steps.step_ns = step_ns;
        }
        self.beat += 1;
        let Steps { grid, step_ns, .. } = self.steps;
        let beats = grid.count(now_ns, step_ns * Trend::STEPS as u64);
        self.steps.end = beats * Trend::STEPS as u64;
        let entries = DRAWN.iter().flat_map(|metric| snapshot.values.of(*metric));
        for entry in entries.filter(|entry| is_drawn(&entry.series)) {
            if !self.lines.contains_key(&entry.series) {
                self.lines.insert(entry.series.clone(), Line::default());
            }
            if let Some(line) = self.lines.get_mut(&entry.series) {
                line.seen = self.beat;
                line.follow(&(&entry.value).into(), now_ns, self.steps);
            }
        }
        let beat = self.beat;
        self.lines.retain(|_, line| line.seen == beat);
        self.record_processes(snapshot, now_ns);
    }

    fn record_processes(&mut self, snapshot: &Snapshot, now_ns: u64) {
        let read_ns = snapshot.processes.read_ns;
        let told = |bytes: Option<u64>| Told {
            level: bytes.map(ToF64Lossy::to_f64_lossy),
            since_ns: read_ns,
            read_ns,
            stale_ns: ReadGroup::GpuProcess.stale_ns(read_ns, snapshot.interval_ms),
            pieces: &[],
        };
        let mut held = holdings(snapshot);
        for (key, line) in &mut self.processes {
            line.follow(&told(held.remove(key)), now_ns, self.steps);
        }
        self.processes.retain(|_, line| !line.is_over(self.steps));
        let mut newcomers: Vec<_> = held.into_iter().collect();
        newcomers.sort_by_key(|(_, bytes)| Reverse(*bytes));
        let room = MAX_PROCESS_SERIES.saturating_sub(self.processes.len());
        for (key, bytes) in newcomers.into_iter().take(room) {
            let line = self.processes.entry(key).or_default();
            line.follow(&told(Some(bytes)), now_ns, self.steps);
        }
    }
}

/// What each process holds on each GPU, where it holds something.
fn holdings(snapshot: &Snapshot) -> BTreeMap<(ProcessKey, EntityId), u64> {
    let mut held = BTreeMap::new();
    for row in &snapshot.processes.rows {
        for link in &row.gpus {
            if let Some(bytes) = link.memory_bytes.filter(|bytes| *bytes > 0) {
                held.insert((row.key.clone(), link.gpu.clone()), bytes);
            }
        }
    }
    held
}

/// A chart is drawn from no more digits than that.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a chart shows a thousandth of its scale at best"
)]
const fn narrow(level: f64) -> f32 {
    level as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::entity::{MEMORY, SCOPE_GPU, SCOPE_SYSTEM};
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::{Piece, Value};
    use dgxtop_core::testing::{
        counted, gpu_process, measured, missing, process_table, put, snapshot, test_process_key,
    };

    const A: &str = "gpu:GPU-a";
    const B: &str = "gpu:GPU-b";
    const SECOND: u64 = 1_000_000_000;

    fn both() -> BTreeSet<EntityId> {
        BTreeSet::from([A.into(), B.into()])
    }

    /// The means of `trend` from beat to beat.
    fn beats(trend: &Trend) -> Vec<Option<f32>> {
        let beats = trend.steps.chunks(Trend::STEPS);
        beats
            .map(|steps| {
                let held: Vec<f32> = steps.iter().flatten().copied().collect();
                (!held.is_empty()).then(|| held.iter().sum::<f32>() / held.len().to_f32())
            })
            .collect()
    }

    trait ToF32 {
        fn to_f32(self) -> f32;
    }

    impl ToF32 for usize {
        fn to_f32(self) -> f32 {
            narrow(self.to_f64_lossy())
        }
    }

    /// One beat, settled a little later: the RAM in use, what each GPU's
    /// processes hold and the table.
    fn beat(trends: &mut Trends, second: u64, a: Option<u64>, held: &[(&str, Option<u64>)]) {
        let at_ns = second * SECOND;
        let mut snapshot = snapshot();
        let used = counted(second, at_ns);
        put(
            &mut snapshot,
            Metric::MemoryUsed,
            MEMORY,
            SCOPE_SYSTEM,
            used,
        );
        let allocated = a.map_or_else(|| missing(Missing::Failed, at_ns), |a| counted(a, at_ns));
        let metric = Metric::GpuMemoryProcessAllocated;
        put(&mut snapshot, metric, A, SCOPE_GPU, allocated);
        put(&mut snapshot, metric, B, SCOPE_GPU, counted(1, at_ns));
        snapshot.processes = process_table(at_ns, vec![gpu_process(5, "train", held)]);
        trends.record(&snapshot, at_ns + SECOND / 50);
    }

    /// As fine as it was looked at, and each step where it was.
    #[test]
    fn a_rate_stands_where_it_was_measured() {
        let mut trends = Trends::default();
        let mut snapshot = snapshot();
        let metric = Metric::CpuUtilizationTotal;
        let pieces = [(9_250, 0.0), (9_500, 0.0), (9_750, 80.0)];
        let pieces = pieces.map(|(until_ms, level)| Piece {
            until_ns: ms_to_ns(until_ms),
            level,
        });
        let fine = Value {
            since_ns: 9 * SECOND,
            pieces: pieces.to_vec(),
            ..measured(40.0, 10 * SECOND)
        };
        put(&mut snapshot, metric, CPU, SCOPE_HOST, fine.clone());
        put(&mut snapshot, metric, "cpu.core.0", "core:0", fine);
        trends.record(&snapshot, 10 * SECOND + 7);
        trends.record(&snapshot, 10 * SECOND + 9);
        let series = Series::new(metric, CPU, SCOPE_HOST);
        let drawn = trends.trend(&series, 10);
        assert_eq!(drawn.steps, [0.0, 0.0, 80.0, 40.0].map(Some));
        assert_eq!((drawn.end_ns, drawn.step_ns), (10 * SECOND, SECOND / 4));
        let core = Series::new(metric, "cpu.core.0", "core:0");
        assert_eq!(trends.trend(&core, 10).steps, [], "nobody draws a core");

        // A beat that nothing came of is a gap, and a late one is not lost.
        let late = Value {
            since_ns: 10 * SECOND,
            ..measured(20.0, 12 * SECOND + SECOND / 8)
        };
        let failed = missing(Missing::Failed, 11 * SECOND);
        put(&mut snapshot, metric, CPU, SCOPE_HOST, failed);
        trends.record(&snapshot, 11 * SECOND);
        assert_eq!(beats(&trends.trend(&series, 1)), [Some(30.0), None]);
        put(&mut snapshot, metric, CPU, SCOPE_HOST, late);
        trends.record(&snapshot, 12 * SECOND + SECOND / 4);
        let drawn = beats(&trends.trend(&series, 3));
        assert_eq!(drawn, [Some(30.0), Some(20.0), Some(20.0)]);
        snapshot.values.retain(|_| false);
        trends.record(&snapshot, 13 * SECOND);
        assert_eq!(trends.trend(&series, 10).steps, [], "it is gone");
    }

    /// What is read every five seconds still holds in between, until it is
    /// too old.
    #[test]
    fn a_level_holds_until_it_is_stale() {
        let mut trends = Trends::default();
        let mut snapshot = snapshot();
        let level = Value {
            stale_ns: 4 * SECOND,
            ..measured(45.0, SECOND)
        };
        let metric = Metric::BoardTemperature;
        put(&mut snapshot, metric, "sensor:chipset", SCOPE_SYSTEM, level);
        let series = Series::new(metric, "sensor:chipset", SCOPE_SYSTEM);
        trends.record(&snapshot, SECOND);
        assert_eq!(trends.trend(&series, 9).steps, [], "its time begins");
        for second in 2..=6 {
            trends.record(&snapshot, second * SECOND);
        }
        let held = Some(45.0);
        let expected = [held, held, held, None, None];
        let drawn = beats(&trends.trend(&series, 5));
        assert_eq!(drawn[..3], expected[..3]);
        assert!(drawn[3..].iter().all(Option::is_none));
    }

    #[test]
    fn a_series_keeps_its_latest_beats() {
        let mut trends = Trends::default();
        let last = TREND_BEATS as u64 + 5;
        for second in 1..=last {
            beat(&mut trends, second, Some(1), &[]);
        }
        let series = Series::new(Metric::MemoryUsed, MEMORY, SCOPE_SYSTEM);
        let kept = trends.trend(&series, usize::MAX);
        assert_eq!(kept.steps.len(), KEPT_STEPS);
        assert_eq!((kept.steps[0], kept.steps[4]), (Some(5.0), Some(6.0)));
        assert_eq!(kept.steps.last(), Some(&Some(244.0)));
        // After a long pause the older ones are over.
        beat(&mut trends, last + 1_000, Some(1), &[]);
        beat(&mut trends, last + 1_001, Some(1), &[]);
        let kept = beats(&trends.trend(&series, 1));
        assert_eq!(kept.last(), Some(&Some(1_245.0)));
    }

    /// What the history has of the time before stands in front, each second
    /// where it was and a gap a gap; one that cannot be told yet is asked
    /// about again, one that was told is not (D-174).
    #[test]
    fn a_new_trend_goes_on_from_what_was_recorded() {
        let mut trends = Trends::default();
        let process = test_process_key(5);
        for second in 500..503 {
            beat(&mut trends, second, Some(1), &[(A, Some(4))]);
        }
        let used = Series::new(Metric::MemoryUsed, MEMORY, SCOPE_SYSTEM);
        let mut asked = 0;
        trends.recall(|_, _| {
            asked += 1;
            None
        });
        assert_eq!(asked, 4, "RAM, both GPUs' processes and one of them");
        assert_eq!(trends.trend(&used, 9).steps.len(), 8);
        let recorded = |drawn: Drawn<'_>, window: &Window| {
            let mut bars = vec![Bar::default(); window.count];
            let level = match drawn {
                Drawn::Series(series) if *series == used => 70.0,
                Drawn::Series(_) => return Some(bars),
                Drawn::Held(key, gpu) => {
                    assert_eq!((key, gpu.as_str()), (&process, A));
                    3.0
                }
            };
            for second in [300, 497, 499, 500] {
                let bar = &mut bars[window.place_of(second)?];
                bar.hold(1.0, level, level);
            }
            Some(bars)
        };
        trends.recall(recorded);
        let drawn = beats(&trends.trend(&used, usize::MAX));
        let told = [Some(500.0), Some(501.0)];
        assert_eq!(drawn[drawn.len() - 2..], told, "it stays as it was told");
        let before = [Some(70.0), None, Some(70.0)];
        assert_eq!(drawn[drawn.len() - 5..drawn.len() - 2], before);
        assert_eq!((drawn[0], drawn.len()), (Some(70.0), 202));
        let held = beats(&trends.process_memory(&process, &both(), 5));
        let its = [3.0, 3.0, 4.0, 4.0];
        let its = [Some(its[0]), None, Some(its[1]), Some(its[2]), Some(its[3])];
        assert_eq!(held[held.len() - 5..], its);
        trends.recall(|_, _| unreachable!("each was told"));
    }

    /// Whatever the interval, the time asked for is that of the chart, in
    /// a thousand bars or so; with another one the trends begin again.
    #[test]
    fn a_new_interval_asks_for_its_own_time() {
        let mut trends = Trends::default();
        for (interval_ms, step_s, seconds) in [(1_000, 1, 240), (250, 1, 60), (10_000, 2, 2_400)] {
            let mut snapshot = Snapshot {
                interval_ms,
                ..snapshot()
            };
            let at_ns = 90_000 * SECOND;
            let used = counted(8, at_ns);
            let metric = Metric::MemoryUsed;
            put(&mut snapshot, metric, MEMORY, SCOPE_SYSTEM, used);
            trends.record(&snapshot, at_ns);
            let series = Series::new(metric, MEMORY, SCOPE_SYSTEM);
            assert_eq!(trends.trend(&series, 9).steps, [], "it begins again");
            let mut windows = Vec::new();
            trends.recall(|_, window| {
                windows.push(*window);
                let mut bar = Bar::default();
                bar.hold(1.0, 7.0, 7.0);
                Some(vec![bar; window.count])
            });
            let window = windows[0];
            assert_eq!((windows.len(), window.step_s), (1, step_s));
            assert_eq!(window.start_s, 90_000 - seconds);
            assert!(window.end_s() >= 90_000 && window.count < 1_300);
            let steps = trends.trend(&series, usize::MAX).steps;
            let told = steps.iter().filter(|step| **step == Some(7.0));
            assert_eq!(told.count(), KEPT_STEPS, "{interval_ms} ms");
        }
    }

    #[test]
    fn a_sum_over_the_gpus_is_whole_or_a_gap() {
        let mut trends = Trends::default();
        for (second, a) in [(1, Some(10)), (2, None), (3, Some(30)), (4, Some(30))] {
            beat(&mut trends, second, a, &[]);
        }
        let sum = beats(&trends.gpu_memory(&both(), 9));
        assert_eq!(sum, [Some(11.0), None, Some(31.0)]);
        let mut with_unknown = both();
        with_unknown.insert("gpu:GPU-c".into());
        assert_eq!(trends.gpu_memory(&with_unknown, 9).steps, []);
        assert_eq!(trends.gpu_memory(&BTreeSet::new(), 9).steps, []);
    }

    #[test]
    fn a_process_has_its_part_while_it_holds_something() {
        let mut trends = Trends::default();
        let process = test_process_key(5);
        beat(&mut trends, 1, Some(0), &[]);
        beat(&mut trends, 2, Some(0), &[(A, Some(4))]);
        beat(&mut trends, 3, Some(0), &[(A, Some(4)), (B, Some(2))]);
        beat(&mut trends, 4, Some(0), &[(A, None), (B, Some(0))]);
        let held = |trends: &Trends| trends.process_memory(&process, &both(), 9);
        assert_eq!(beats(&held(&trends)), [Some(4.0), Some(6.0)]);
        beat(&mut trends, 5, Some(0), &[]);
        assert_eq!(beats(&held(&trends)), [Some(4.0), Some(6.0), None]);
        for second in 0..=TREND_BEATS as u64 {
            beat(&mut trends, 6 + second, Some(0), &[]);
        }
        assert_eq!(held(&trends).steps, [], "nothing is left of it");
        assert!(trends.processes.is_empty());
    }
}
