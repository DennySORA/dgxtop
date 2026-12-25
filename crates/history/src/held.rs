//! A series whose readings hold: each until the next one, at most until its
//! own deadline. Time no reading holds stays without data: a gap, never a
//! zero.

use dgxtop_compression::BarSeries;
use dgxtop_core::overview_history::OverviewBucket;
use dgxtop_core::tiers::Tier;

/// Times are UTC nanoseconds.
#[derive(Debug)]
pub(crate) struct HeldSeries {
    bars: BarSeries<OverviewBucket>,
    /// The bars hold everything before this.
    recorded_until: i64,
    /// The latest reading: its value and the time it stops holding.
    latest: Option<(f64, i64)>,
}

impl HeldSeries {
    /// Goes on where `bars` end.
    pub(crate) const fn new(bars: BarSeries<OverviewBucket>) -> Self {
        Self {
            bars,
            recorded_until: i64::MIN,
            latest: None,
        }
    }

    /// Takes the reading of `at`, which ends the one before it: its value
    /// and until when it holds, or `None` when there is nothing to hold.
    /// The same reading again changes nothing.
    pub(crate) fn read(&mut self, at: i64, reading: Option<(f64, i64)>) {
        self.record_until(at);
        self.recorded_until = self.recorded_until.max(at);
        self.latest = reading;
    }

    /// Puts into the bars what the latest reading held until `utc_ns`.
    pub(crate) fn record_until(&mut self, utc_ns: i64) {
        if let Some((value, _)) = self.latest {
            let held = self.held_until(utc_ns);
            self.bars.hold(held, |bucket, ns| bucket.hold(value, ns));
            self.recorded_until = self.recorded_until.max(held.1);
        }
    }

    /// The time until `utc_ns` that the latest reading held and the bars do
    /// not hold yet.
    fn held_until(&self, utc_ns: i64) -> (i64, i64) {
        let deadline = self.latest.map_or(i64::MIN, |(_, deadline)| deadline);
        (self.recorded_until, deadline.min(utc_ns))
    }

    /// The bars of `tier` that start in `window`, oldest first, with what
    /// the latest reading held until `now`.
    pub(crate) fn window(&self, tier: Tier, window: (i64, i64), now: i64) -> Vec<OverviewBucket> {
        let value = self.latest.map_or(0.0, |(value, _)| value);
        let held = self.held_until(now);
        self.bars
            .window(tier, window, held, |bucket, ns| bucket.hold(value, ns))
    }

    /// The bars of every size.
    pub(crate) const fn bars_mut(&mut self) -> &mut BarSeries<OverviewBucket> {
        &mut self.bars
    }

    /// The time of its latest data; the earliest time without any.
    pub(crate) fn latest_time(&self) -> i64 {
        self.bars
            .buckets(Tier::OneMinute)
            .back()
            .map_or(i64::MIN, |minute| minute.start_utc_ns)
            .max(self.recorded_until)
    }

    /// Lets the bars after `utc_ns` go: the clock was set back to it.
    pub(crate) fn forget_after(&mut self, utc_ns: i64) {
        self.bars.forget_after(utc_ns);
        self.recorded_until = i64::MIN;
        self.latest = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 1_000_000_000;
    const MINUTE: i64 = 60 * SECOND;

    fn series() -> HeldSeries {
        HeldSeries::new(BarSeries::new(0))
    }

    /// The minutes that start before `end`: start, seconds held, mean.
    fn minutes(series: &HeldSeries, end: i64, now: i64) -> Vec<(i64, u64, f64)> {
        series
            .window(Tier::OneMinute, (0, end), now)
            .iter()
            .map(|bar| {
                let start = bar.start_utc_ns / MINUTE;
                (start, bar.covered_ns / 1_000_000_000, bar.mean().unwrap())
            })
            .collect()
    }

    /// A reading holds until the next one, and past the deadline nothing
    /// does: the time between is a gap, not a zero and not the old value.
    #[test]
    fn a_reading_holds_until_the_next_one_or_its_deadline() {
        let mut series = series();
        series.read(0, Some((10.0, 30 * SECOND)));
        series.read(20 * SECOND, Some((40.0, 50 * SECOND)));
        series.read(2 * MINUTE, Some((5.0, 3 * MINUTE)));
        assert_eq!(
            minutes(&series, 3 * MINUTE, 2 * MINUTE + 15 * SECOND),
            vec![(0, 50, (10.0 * 20.0 + 40.0 * 30.0) / 50.0), (2, 15, 5.0)]
        );
    }

    /// A reading without a value ends the one before it.
    #[test]
    fn nothing_to_hold_ends_the_reading_before() {
        let mut series = series();
        series.read(0, Some((10.0, MINUTE)));
        series.read(20 * SECOND, None);
        assert_eq!(minutes(&series, MINUTE, 50 * SECOND), vec![(0, 20, 10.0)]);
    }

    /// Looking at a series changes nothing, and neither does recording what
    /// it held so far: later readings land where they would have.
    #[test]
    fn recording_early_and_repeated_readings_count_once() {
        let mut series = series();
        let reading = Some((10.0, 3 * MINUTE));
        series.read(30 * SECOND, reading);
        assert_eq!(minutes(&series, MINUTE, 40 * SECOND), vec![(0, 10, 10.0)]);
        series.read(30 * SECOND, reading);
        series.record_until(MINUTE);
        series.read(30 * SECOND, reading);
        series.record_until(MINUTE + 30 * SECOND);
        assert_eq!(
            minutes(&series, 2 * MINUTE, MINUTE + 45 * SECOND),
            vec![(0, 30, 10.0), (1, 45, 10.0)]
        );
    }

    /// Set back, the clock runs over the same time again: what lies ahead
    /// of it goes, and new readings are taken at once.
    #[test]
    fn a_clock_set_back_does_not_stop_the_recording() {
        let mut series = series();
        series.read(10 * MINUTE, Some((10.0, 13 * MINUTE)));
        series.record_until(13 * MINUTE);
        series.forget_after(2 * MINUTE);
        assert_eq!(series.latest_time(), i64::MIN);
        series.read(2 * MINUTE, Some((20.0, 5 * MINUTE)));
        assert_eq!(
            minutes(&series, 20 * MINUTE, 3 * MINUTE),
            vec![(2, 60, 20.0)]
        );
    }
}
