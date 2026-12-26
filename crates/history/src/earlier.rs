//! Takes over the bars of versions up to 2.7: the finest that hold a time
//! say what it was like, and what a longer bar holds beyond them is spread
//! over the time they leave.

use std::collections::{BTreeMap, BTreeSet};
use std::iter::successors;

use dgxtop_compression::{Grain, Sample, Strip, Strips, Track};
use dgxtop_core::bars::Bar;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{RunFigures, RunMetric};
use dgxtop_core::recorded::{
    BlockId, Earlier, EarlierBar, Level, Recorded, StoredRun, StoredSeries,
};

use crate::blocks::{is_over, place_of};

/// The blocks of what `earlier` holds; its series and runs go to
/// `recorded`. Nothing after `now_s` is taken.
pub(crate) fn take_over(
    earlier: Earlier,
    recorded: &mut Recorded,
    now_s: i64,
) -> BTreeMap<BlockId, Strips> {
    let mut taken = Taken {
        strips: BTreeMap::new(),
        now_s,
    };
    let mut number = || {
        recorded.last_number += 1;
        recorded.last_number
    };
    for (series, bars) in earlier.series {
        let number = number();
        let grain = Grain::of(series.metric.unit());
        taken.add(Track { number, part: 0 }, grain, bars);
        recorded.series.push(StoredSeries { number, series });
    }
    for (info, bars) in earlier.runs {
        let number = number();
        let mut whole = RunFigures::default();
        for metric in RunMetric::ALL {
            let part = u8::try_from(metric.index()).unwrap_or(u8::MAX);
            let bars = bars.iter().filter(|bar| bar.part == part);
            let grain = Grain::of(metric.unit());
            *whole.of_mut(metric) =
                taken.add(Track { number, part }, grain, bars.copied().collect());
        }
        recorded.runs.push(StoredRun {
            number,
            info,
            whole,
        });
    }
    taken.strips
}

struct Taken {
    strips: BTreeMap<BlockId, Strips>,
    now_s: i64,
}

impl Taken {
    /// Adds the bars of one track; everything they hold together.
    fn add(&mut self, track: Track, grain: Grain, mut bars: Vec<EarlierBar>) -> Bar {
        bars.retain(|bar| bar.start_s <= self.now_s);
        bars.sort_by_key(|bar| (bar.step_s, bar.start_s));
        // Four hours are kept by the minute where a bar is that fine.
        let minutes = Level::Minute;
        let is_fine = |bar: &&EarlierBar| bar.step_s < Level::Quarter.step_s();
        let fine = bars.iter().filter(is_fine);
        let fine: BTreeSet<BlockId> = fine
            .map(|bar| BlockId::holding(minutes, bar.start_s))
            .collect();
        let step_at = |utc_s: i64| {
            if fine.contains(&BlockId::holding(minutes, utc_s)) {
                minutes.step_s()
            } else {
                Level::Quarter.step_s()
            }
        };
        let mut steps: BTreeMap<i64, Bar> = BTreeMap::new();
        for EarlierBar {
            start_s,
            step_s,
            bar,
            ..
        } in &bars
        {
            let next = |at: &i64| Some(at + step_at(*at));
            let covered = successors(Some(*start_s), next);
            let covered = covered.take_while(|at| *at < start_s + step_s);
            spread(bar, covered.map(|at| (at, step_at(at))), &mut steps);
        }
        let (mut whole, mut quarters) = (Bar::default(), BTreeMap::new());
        for (start_s, bar) in &steps {
            whole.merge(bar);
            if step_at(*start_s) == minutes.step_s() {
                self.put(minutes, track, grain, (*start_s, bar));
                // The quarters of a block that goes on are made when it is
                // over.
                if !is_over(BlockId::holding(minutes, *start_s), self.now_s) {
                    continue;
                }
            }
            let quarter = start_s - start_s.rem_euclid(Level::Quarter.step_s());
            let quarter: &mut Bar = quarters.entry(quarter).or_default();
            quarter.merge(bar);
        }
        for (start_s, bar) in &quarters {
            self.put(Level::Quarter, track, grain, (*start_s, bar));
        }
        whole
    }

    fn put(&mut self, level: Level, track: Track, grain: Grain, (start_s, bar): (i64, &Bar)) {
        let id = BlockId::holding(level, start_s);
        let strips = self.strips.entry(id).or_default();
        let strip = strips.entry(track).or_insert_with(|| Strip::new(grain));
        if let Some(sample) = Sample::of(bar) {
            strip.put(place_of(id, start_s), sample);
        }
    }
}

/// Spreads what `bar` holds beyond the steps of its time that are `known`
/// over the others; `covered` are all of them: their starts and lengths.
fn spread(bar: &Bar, covered: impl Iterator<Item = (i64, i64)>, known: &mut BTreeMap<i64, Bar>) {
    let (mut held, mut empty) = (Bar::default(), Vec::new());
    for (start_s, step_s) in covered {
        match known.get(&start_s) {
            Some(step) => held.merge(step),
            None => empty.push((start_s, step_s.to_f64_lossy())),
        }
    }
    let room_s: f64 = empty.iter().map(|(_, step_s)| step_s).sum();
    let left_s = bar.held_s - held.held_s;
    let Some(peak) = bar.peak().filter(|_| left_s >= 1.0) else {
        return;
    };
    // Only rounding takes it past what the bar allows.
    let lowest = bar.sum.min(0.0) / bar.held_s;
    let mean = ((bar.sum - held.sum) / left_s).max(lowest).min(peak);
    for (start_s, step_s) in empty {
        let mut step = Bar::default();
        step.hold(left_s * step_s / room_s, mean, peak);
        known.insert(start_s, step);
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity;
    use dgxtop_core::identity::Series;
    use dgxtop_core::metric::Metric;

    use super::*;

    const HOUR: i64 = 3_600;
    /// A quarter past the start of a block of four hours.
    const NOW: i64 = 100 * 4 * HOUR + 900;

    fn bar(start_s: i64, step_s: i64, held_s: f64, mean: f64, peak: f64) -> EarlierBar {
        let mut bar = Bar::default();
        bar.hold(held_s, mean, peak);
        EarlierBar {
            start_s,
            step_s,
            part: 0,
            bar,
        }
    }

    fn taken(bars: Vec<EarlierBar>) -> BTreeMap<BlockId, Vec<(usize, Sample)>> {
        let series = Series::new(Metric::GpuPowerDraw, "gpu:a", entity::SCOPE_GPU);
        let mut recorded = Recorded::default();
        let earlier = Earlier {
            series: vec![(series.clone(), bars)],
            runs: Vec::new(),
        };
        let blocks = take_over(earlier, &mut recorded, NOW).into_iter();
        assert_eq!(recorded.series, [StoredSeries { number: 1, series }]);
        assert_eq!(recorded.last_number, 1);
        let samples = |strips: Strips| strips.values().flat_map(Strip::samples).collect();
        blocks.map(|(id, strips)| (id, samples(strips))).collect()
    }

    fn sample(held_s: u16, mean: f32, peak: f32) -> Sample {
        Sample { held_s, mean, peak }
    }

    /// Each time comes from the finest bar, and a longer bar fills what the
    /// finer ones leave with exactly what they do not hold of it.
    #[test]
    fn the_finest_bar_of_a_time_counts() {
        let start = NOW - 900 - 8 * HOUR;
        let blocks = taken(vec![
            // Half an hour of which the first ten minutes are known finer.
            bar(start, 1_800, 1_800.0, 20.0, 90.0),
            bar(start, 600, 600.0, 40.0, 90.0),
            bar(start, 60, 30.0, 100.0, 90.0),
            // Hours before, only a long bar.
            bar(start - 8 * HOUR, 2 * HOUR, 3_600.0, 10.0, 12.0),
        ]);
        let minutes = &blocks[&BlockId::holding(Level::Minute, start)];
        assert_eq!(minutes.len(), 30);
        assert_eq!(minutes[0], (0, sample(30, 90.0, 90.0)));
        assert_eq!(minutes[1].1.held_s, 63, "of 570 s left for nine minutes");
        assert_eq!(minutes[29], (29, sample(60, 10.0, 90.0)));
        let quarters: Vec<_> = blocks[&BlockId::holding(Level::Quarter, start)].clone();
        let long = quarters.iter().filter(|(_, quarter)| quarter.held_s == 450);
        let long: Vec<Sample> = long.map(|(_, quarter)| *quarter).collect();
        assert_eq!(long, vec![sample(450, 10.0, 12.0); 8]);
        assert_eq!(quarters.len(), 10, "both quarters of the half hour too");
        assert_eq!(blocks.len(), 2);
    }

    /// The four hours that go on are made into quarters when they are over;
    /// what lies ahead of the clock is left out.
    #[test]
    fn the_present_block_stays_open() {
        let blocks = taken(vec![
            bar(NOW - 120, 60, 60.0, 5.0, 6.0),
            bar(NOW + HOUR, 60, 60.0, 5.0, 6.0),
        ]);
        let present = BlockId::holding(Level::Minute, NOW);
        assert_eq!(
            blocks,
            BTreeMap::from([(present, vec![(13, sample(60, 5.0, 6.0))])])
        );
    }

    /// A run gets its number, and what all of its bars hold together.
    #[test]
    fn a_run_is_the_sum_of_its_bars() {
        use dgxtop_core::process_history::{RunDetails, RunInfo};
        let part = u8::try_from(RunMetric::GpuMemory.index()).unwrap();
        let of_memory = |bar| EarlierBar { part, ..bar };
        let info = RunInfo {
            key: dgxtop_core::testing::test_process_key(7),
            name: "train".to_owned(),
            command: String::new(),
            cwd: String::new(),
            uid: None,
            gpus: vec!["GPU 0".to_owned()],
            details: RunDetails::default(),
            started_utc_ns: 0,
            last_seen_utc_ns: 0,
            end: None,
        };
        let bars = [
            bar(NOW - 9 * HOUR, 60, 60.0, 1e9, 2e9),
            bar(NOW - 9 * HOUR, 600, 600.0, 3e9, 4e9),
        ];
        let earlier = Earlier {
            series: Vec::new(),
            runs: vec![(info.clone(), bars.map(of_memory).to_vec())],
        };
        let mut recorded = Recorded {
            last_number: 4,
            ..Recorded::default()
        };
        take_over(earlier, &mut recorded, NOW);
        let run = &recorded.runs[0];
        assert_eq!((run.number, &run.info), (5, &info));
        let memory = run.whole.of(RunMetric::GpuMemory);
        assert_eq!((memory.held_s, memory.peak()), (600.0, Some(4e9)));
        assert!((memory.sum - 600.0 * 3e9).abs() < 1.0);
        assert!(run.whole.of(RunMetric::Cpu).is_empty());
    }
}
