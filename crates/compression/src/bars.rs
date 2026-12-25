//! A whole series as a chart shows it (D-77): as bars of one size that end
//! with its latest reading, and as one bucket of everything.

use dgxtop_core::tiers::{BarSize, Bars, Tier};

use crate::bar_series::BarSeries;
use crate::bucket::Bucket;

impl<B: Bucket> BarSeries<B> {
    /// `columns` bars of `size`, the last one the latest reading's; `Auto`
    /// is the finest size that shows the whole series this way, else one
    /// day. `None` without a reading.
    #[must_use]
    pub fn chart(&self, size: BarSize, columns: usize) -> Option<Bars<B>> {
        let first = self.first_start(self.whole_size()?)?;
        let latest = Tier::ALL
            .into_iter()
            .filter_map(|tier| self.buckets(tier).back())
            .map(Bucket::start_utc_ns)
            .max()?;
        let columns = i64::try_from(columns.max(1)).unwrap_or(i64::MAX);
        let window = |tier: Tier| tier.window_ending_at(latest, self.shift_ns(), columns);
        let shows_all = |tier: Tier| {
            let start = tier.align(first, self.shift_ns());
            window(tier).0 <= start && self.first_start(tier).is_some_and(|held| held <= start)
        };
        let bar = match size {
            BarSize::Auto => BarSize::fixed()
                .find(|size| size.tier().is_some_and(shows_all))
                .unwrap_or(BarSize::OneDay),
            fixed => fixed,
        };
        let tier = bar.tier()?;
        let window = window(tier);
        Some(Bars {
            bar,
            step_ns: tier.step_i64(),
            window,
            bars: self
                .buckets(tier)
                .iter()
                .filter(|bucket| bucket.start_utc_ns() >= window.0)
                .copied()
                .collect(),
        })
    }

    /// Every reading in one bucket.
    #[must_use]
    pub fn whole(&self) -> B {
        let mut whole = B::new(0);
        for bucket in self
            .whole_size()
            .iter()
            .flat_map(|tier| self.buckets(*tier))
        {
            whole.merge(bucket);
        }
        whole
    }

    /// The finest size that still holds the first reading, `None` without
    /// one.
    ///
    /// Its first bucket begins inside the first one of every coarser size:
    /// a coarse bucket starts on its boundary, before the series may have.
    fn whole_size(&self) -> Option<Tier> {
        let held = |tier: &Tier| Some((*tier, self.first_start(*tier)?));
        Tier::ALL
            .iter()
            .filter_map(held)
            .find(|(tier, start)| {
                Tier::ALL[tier.level()..]
                    .iter()
                    .filter_map(held)
                    .all(|(coarser, first)| *start < first.saturating_add(coarser.step_i64()))
            })
            .map(|(tier, _)| tier)
    }

    fn first_start(&self, tier: Tier) -> Option<i64> {
        self.buckets(tier).front().map(Bucket::start_utc_ns)
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::tiers::TIER_BUCKETS;

    use super::*;
    use crate::bucket::Tally;

    const SECOND: i64 = 1_000_000_000;
    const MINUTE: i64 = 60 * SECOND;
    const HOUR: i64 = 60 * MINUTE;
    /// Midnight UTC.
    const MIDNIGHT: i64 = 1_790_208_000 * SECOND;

    /// A series read every `every` seconds for `minutes` from `start`.
    fn read_every(every: i64, (start, minutes): (i64, i64), shift_ns: i64) -> BarSeries<Tally> {
        let mut series = BarSeries::new(shift_ns);
        for second in (0..minutes * 60).step_by(usize::try_from(every).unwrap()) {
            series.add(start + second * SECOND, |tally: &mut Tally| {
                tally.samples += 1;
            });
        }
        series
    }

    /// The bars drawn: their column and what each counted.
    fn drawn(bars: &Bars<Tally>) -> Vec<(i64, u32)> {
        bars.bars
            .iter()
            .map(|bar| {
                let column = (bar.start_utc_ns - bars.window.0) / bars.step_ns;
                (column, bar.samples)
            })
            .collect()
    }

    /// The latest bar is at the right edge, and every reading is in one bar.
    #[test]
    fn a_chart_ends_with_the_latest_reading() {
        let series = read_every(1, (MIDNIGHT, 90), 0);
        let halves = series.chart(BarSize::ThirtyMinutes, 10).unwrap();
        assert_eq!(halves.step_ns, 30 * MINUTE);
        assert_eq!(halves.window.1, MIDNIGHT + 90 * MINUTE);
        assert_eq!(halves.window.0, halves.window.1 - 10 * 30 * MINUTE);
        assert_eq!(drawn(&halves), vec![(7, 1_800), (8, 1_800), (9, 1_800)]);
        let hours = series.chart(BarSize::OneHour, 10).unwrap();
        assert_eq!(drawn(&hours), vec![(8, 3_600), (9, 1_800)]);
        let last = series.chart(BarSize::OneHour, 1).unwrap();
        assert_eq!(drawn(&last), vec![(0, 1_800)], "only what fits");
        assert_eq!(series.whole().samples, 90 * 60);
    }

    /// `Auto` picks the finest size that shows the whole series.
    #[test]
    fn auto_takes_the_finest_bar_holding_the_whole_series() {
        let series = read_every(1, (MIDNIGHT, 90), 0);
        let fit = |columns| series.chart(BarSize::Auto, columns).unwrap().bar;
        assert_eq!(fit(100), BarSize::OneMinute);
        assert_eq!(fit(60), BarSize::FiveMinutes);
        assert_eq!(fit(3), BarSize::ThirtyMinutes);
        assert_eq!(fit(1), BarSize::TwoHours);
        let empty = BarSeries::<Tally>::new(0);
        assert_eq!(empty.chart(BarSize::Auto, 10), None);
        assert_eq!(empty.whole().samples, 0);
    }

    /// Each size keeps its latest buckets only: 20 days show as 20 day bars
    /// and count in full, while the minutes cover only the latest hours.
    #[test]
    fn a_long_series_keeps_its_whole_life_at_the_coarse_sizes() {
        let series = read_every(60, (MIDNIGHT - 8 * HOUR, 20 * 24 * 60), 8 * HOUR);
        let days = series.chart(BarSize::OneDay, 30).unwrap();
        assert_eq!(days.bars.len(), 20, "20 bars, 20 local days");
        assert!(days.bars.iter().all(|bar| bar.samples == 24 * 60));
        assert_eq!(days.bars[0].start_utc_ns, MIDNIGHT - 8 * HOUR);
        let minutes = series.chart(BarSize::OneMinute, 1_000).unwrap();
        assert_eq!(minutes.bars.len(), TIER_BUCKETS);
        let fitting = series.chart(BarSize::Auto, 30).unwrap();
        assert_eq!(
            fitting.bar,
            BarSize::EighteenHours,
            "the finest whose 30 bars span the 20 days"
        );
        assert_eq!(fitting.window.1 - fitting.window.0, 30 * 18 * HOUR);
        let counted: u32 = fitting.bars.iter().map(|bar| bar.samples).sum();
        assert_eq!(counted, 20 * 24 * 60);
        assert_eq!(series.whole().samples, 20 * 24 * 60);
    }

    /// A file may hold more of a series in its minutes than in a coarse
    /// size, and a coarse bucket starts before the series does: the whole
    /// is what the finest size that goes back to the start holds.
    #[test]
    fn the_whole_comes_from_the_size_that_goes_back_to_the_start() {
        let tally = |start: i64, samples| Tally {
            start_utc_ns: start * MINUTE,
            samples,
        };
        let minutes = (46..50).map(|minute| (Tier::OneMinute, tally(minute, 60)));
        let stored = minutes.chain([
            (Tier::TenMinutes, tally(40, 4)),
            (Tier::OneDay, tally(0, 4)),
        ]);
        let series = BarSeries::restored(0, stored);
        assert_eq!(series.whole().samples, 240);
        assert_eq!(
            series.chart(BarSize::Auto, 4).unwrap().bar,
            BarSize::OneMinute
        );
    }
}
