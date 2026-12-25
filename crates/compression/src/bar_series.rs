//! One series in every bar size (D-77, D-79).
//!
//! Every size takes each reading itself, into the bucket holding its time:
//! the last one of its size, which is being filled. A size keeps its latest
//! [`TIER_BUCKETS`]; older time lives in the coarser sizes. Buckets follow
//! the local clock (`shift_ns`), so a day's bucket is a local day.

use std::collections::VecDeque;

use dgxtop_core::tiers::{TIER_BUCKETS, Tier};

use crate::bucket::{Bucket, merged_at};

/// A series' buckets of every size, generic over what a bucket holds.
#[derive(Debug, Clone)]
pub struct BarSeries<B> {
    /// Each size's buckets in time order.
    sizes: [VecDeque<B>; Tier::ALL.len()],
    /// Added to UTC before aligning a bucket: the local offset.
    shift_ns: i64,
    /// What the stored buckets it was restored from lacked.
    made: Vec<(Tier, B)>,
}

impl<B: Bucket> BarSeries<B> {
    #[must_use]
    pub fn new(shift_ns: i64) -> Self {
        Self {
            sizes: std::array::from_fn(|_| VecDeque::new()),
            shift_ns,
            made: Vec::new(),
        }
    }

    /// The series of the stored `buckets`, which goes on where they end.
    ///
    /// What a size lacks it takes from the next finer one: the buckets that
    /// were still being filled when the file was written, and a size added
    /// since.
    pub fn restored(shift_ns: i64, buckets: impl IntoIterator<Item = (Tier, B)>) -> Self {
        let mut series = Self::new(shift_ns);
        for (tier, bucket) in buckets {
            series.sizes[tier.level()].push_back(bucket);
        }
        for tier in Tier::ALL {
            let made = series.lacking(tier);
            let size = &mut series.sizes[tier.level()];
            size.extend(&made);
            size.make_contiguous().sort_by_key(Bucket::start_utc_ns);
            keep_latest(size);
            series
                .made
                .extend(made.iter().map(|bucket| (tier, *bucket)));
        }
        series
    }

    /// The buckets [`Self::restored`] had to make, as they were then.
    #[must_use]
    pub fn made(&self) -> &[(Tier, B)] {
        &self.made
    }

    /// The buckets that were made are stored too by now.
    pub fn forget_made(&mut self) {
        self.made = Vec::new();
    }

    /// The buckets of `tier` this series could make of the next finer size
    /// but does not hold.
    fn lacking(&self, tier: Tier) -> Vec<B> {
        let Some(finer) = tier.source() else {
            return Vec::new();
        };
        let held = &self.sizes[tier.level()];
        let mut made: Vec<B> = Vec::new();
        for piece in &self.sizes[finer.level()] {
            let start = tier.align(piece.start_utc_ns(), self.shift_ns);
            if let Some(last) = made.last_mut().filter(|last| last.start_utc_ns() == start) {
                last.merge(piece);
            } else if held
                .binary_search_by_key(&start, Bucket::start_utc_ns)
                .is_err()
            {
                made.push(merged_at(start, piece));
            }
        }
        made
    }

    /// Lets `fill` add a reading taken at `utc_ns` to the bucket of each
    /// size that takes it.
    pub fn add(&mut self, utc_ns: i64, fill: impl Fn(&mut B)) {
        for tier in Tier::ALL {
            let size = &mut self.sizes[tier.level()];
            if let Some(bucket) = bucket_at(size, (tier, self.shift_ns), utc_ns) {
                fill(bucket);
            }
        }
    }

    /// Lets `fill` add what was held over the span `[start, end)` to each
    /// bucket it crosses, given how much of it (ns) lies in that bucket.
    pub fn hold(&mut self, span: (i64, i64), fill: impl Fn(&mut B, u64)) {
        for tier in Tier::ALL {
            let size = &mut self.sizes[tier.level()];
            hold_in(size, (tier, self.shift_ns), span, &fill);
        }
    }

    /// The buckets of `tier` that start in `window`, oldest first, with
    /// what `fill` adds of `held`, a span the series was not given yet.
    #[must_use]
    pub fn window(
        &self,
        tier: Tier,
        (start, end): (i64, i64),
        held: (i64, i64),
        fill: impl Fn(&mut B, u64),
    ) -> Vec<B> {
        let size = &self.sizes[tier.level()];
        let first = size.partition_point(|bucket| bucket.start_utc_ns() < start);
        let mut bars: VecDeque<B> = size.range(first..).copied().collect();
        hold_in(&mut bars, (tier, self.shift_ns), held, &fill);
        bars.retain(|bar| (start..end).contains(&bar.start_utc_ns()));
        bars.into()
    }

    /// The buckets of every size whose time ended after `after` and by
    /// `until`.
    pub fn ended(&self, (after, until): (i64, i64)) -> impl Iterator<Item = (Tier, B)> + '_ {
        Tier::ALL.into_iter().flat_map(move |tier| {
            let end = move |bucket: &B| bucket.start_utc_ns().saturating_add(tier.step_i64());
            self.sizes[tier.level()]
                .iter()
                .rev()
                .skip_while(move |bucket| end(bucket) > until)
                .take_while(move |bucket| end(bucket) > after)
                .map(move |bucket| (tier, *bucket))
        })
    }

    /// The buckets of `tier`, oldest first, the last one being filled.
    #[must_use]
    pub const fn buckets(&self, tier: Tier) -> &VecDeque<B> {
        &self.sizes[tier.level()]
    }

    /// How many buckets it holds, of every size.
    #[must_use]
    pub fn bucket_count(&self) -> usize {
        self.sizes.iter().map(VecDeque::len).sum()
    }

    /// Added to UTC before aligning a bucket.
    pub(crate) const fn shift_ns(&self) -> i64 {
        self.shift_ns
    }

    /// Lets the buckets go that start after `utc_ns`: the clock was set
    /// back, and that time comes again.
    pub fn forget_after(&mut self, utc_ns: i64) {
        for size in &mut self.sizes {
            size.retain(|bucket| bucket.start_utc_ns() <= utc_ns);
        }
    }
}

/// The bucket of `size` that takes a reading of `utc_ns`: the last one
/// until its time is over, then a new one.
fn bucket_at<B: Bucket>(
    size: &mut VecDeque<B>,
    (tier, shift_ns): (Tier, i64),
    utc_ns: i64,
) -> Option<&mut B> {
    let is_over = size
        .back()
        .is_none_or(|last| utc_ns >= last.start_utc_ns().saturating_add(tier.step_i64()));
    if is_over {
        size.push_back(B::new(tier.align(utc_ns, shift_ns)));
        keep_latest(size);
    }
    size.back_mut()
}

/// Adds what was held over `[at, end)` to the buckets of `size`.
fn hold_in<B: Bucket>(
    size: &mut VecDeque<B>,
    (tier, shift_ns): (Tier, i64),
    (mut at, end): (i64, i64),
    fill: &impl Fn(&mut B, u64),
) {
    while at < end
        && let Some(bucket) = bucket_at(size, (tier, shift_ns), at)
    {
        let bucket_end = bucket.start_utc_ns().saturating_add(tier.step_i64());
        let until = bucket_end.min(end);
        fill(bucket, until.abs_diff(at));
        at = until;
    }
}

fn keep_latest<B>(size: &mut VecDeque<B>) {
    let over = size.len().saturating_sub(TIER_BUCKETS);
    size.drain(..over);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bucket::{Level, Tally};

    const SECOND: i64 = 1_000_000_000;
    const MINUTE: i64 = 60 * SECOND;
    const HOUR: i64 = 60 * MINUTE;
    /// Midnight UTC.
    const MIDNIGHT: i64 = 1_790_208_000 * SECOND;

    fn count(series: &mut BarSeries<Tally>, utc_ns: i64) {
        series.add(utc_ns, |tally| tally.samples += 1);
    }

    fn tallies(series: &BarSeries<Tally>, tier: Tier) -> Vec<(i64, u32)> {
        series
            .buckets(tier)
            .iter()
            .map(|bucket| (bucket.start_utc_ns, bucket.samples))
            .collect()
    }

    /// The buckets readings at `times` make of `tier`, counted one by one.
    fn counted(times: &[i64], tier: Tier, shift_ns: i64) -> Vec<(i64, u32)> {
        let mut buckets: Vec<(i64, u32)> = Vec::new();
        for time in times {
            let start = tier.align(*time, shift_ns);
            match buckets.last_mut() {
                Some((last, samples)) if *last == start => *samples += 1,
                _ => buckets.push((start, 1)),
            }
        }
        buckets
    }

    /// Every size holds every reading once, in the bucket of its time on
    /// the local clock; a time without readings has no bucket.
    #[test]
    fn every_size_takes_every_reading_into_the_bucket_of_its_time() {
        let shift = 8 * HOUR + 30 * MINUTE;
        let mut series = BarSeries::new(shift);
        let times: Vec<i64> = (0..3_000)
            .map(|step| MIDNIGHT + step * 41 * SECOND)
            .filter(|time| !(MIDNIGHT + 5 * HOUR..MIDNIGHT + 9 * HOUR).contains(time))
            .collect();
        for time in &times {
            count(&mut series, *time);
        }
        for tier in Tier::ALL {
            let expected = counted(&times, tier, shift);
            let kept = expected.len().saturating_sub(TIER_BUCKETS);
            assert_eq!(tallies(&series, tier), expected[kept..], "{tier:?}");
        }
        assert_eq!(series.buckets(Tier::OneMinute).len(), TIER_BUCKETS);
    }

    /// What was held over a span lands in each bucket it crosses, as much
    /// as lies in it.
    #[test]
    fn a_held_span_is_cut_at_every_boundary() {
        let four = |level: &mut Level, ns: u64| {
            let ns = i32::try_from(ns / 1_000_000).unwrap();
            level.integral += 4.0 * f64::from(ns);
            level.covered_ns += f64::from(ns);
        };
        let mut series = BarSeries::<Level>::new(0);
        let span = (MIDNIGHT + 58 * MINUTE + 30 * SECOND, MIDNIGHT + 61 * MINUTE);
        series.hold(span, four);
        let seconds = |tier: Tier| -> Vec<(i64, f64)> {
            series
                .buckets(tier)
                .iter()
                .map(|level| {
                    assert_eq!(level.mean(), Some(4.0));
                    let start = (level.start_utc_ns - MIDNIGHT) / MINUTE;
                    (start, level.covered_ns / 1_000.0)
                })
                .collect()
        };
        assert_eq!(
            seconds(Tier::OneMinute),
            vec![(58, 30.0), (59, 60.0), (60, 60.0)]
        );
        assert_eq!(seconds(Tier::OneHour), vec![(0, 90.0), (60, 60.0)]);
        assert_eq!(seconds(Tier::OneDay), vec![(0, 150.0)]);

        // What is held on top is shown, not taken: only in the window.
        let held = (span.1, span.1 + 90 * SECOND);
        let window = (MIDNIGHT + 60 * MINUTE, MIDNIGHT + 62 * MINUTE);
        let bars = series.window(Tier::OneMinute, window, held, four);
        let shown: Vec<f64> = bars.iter().map(|bar| bar.covered_ns / 1_000.0).collect();
        assert_eq!(shown, vec![60.0, 60.0]);
        assert_eq!(series.buckets(Tier::OneMinute).len(), 3);
    }

    /// Stored without the buckets that were being filled, a series is made
    /// whole again and goes on in them.
    #[test]
    fn a_restored_series_goes_on_where_it_stopped() {
        let mut series = BarSeries::new(0);
        let stop = MIDNIGHT + 7 * HOUR + 34 * MINUTE + 20 * SECOND;
        for time in (MIDNIGHT..stop).step_by(10_000_000_000) {
            count(&mut series, time);
        }
        let minute = series.buckets(Tier::OneMinute).back().copied().unwrap();
        let mut stored: Vec<(Tier, Tally)> = series
            .ended((i64::MIN, stop))
            .chain([(Tier::OneMinute, minute)])
            .filter(|(tier, _)| *tier != Tier::EightHours)
            .collect();
        stored.sort_by_key(|(tier, bucket)| (*tier, bucket.start_utc_ns));
        let held = stored.len();
        let mut restored = BarSeries::restored(0, stored);
        for tier in Tier::ALL {
            assert_eq!(tallies(&restored, tier), tallies(&series, tier), "{tier:?}");
        }
        assert_eq!(held + restored.made().len(), restored.bucket_count());
        count(&mut restored, stop + 10 * SECOND);
        assert_eq!(
            restored
                .buckets(Tier::OneMinute)
                .back()
                .map(|bucket| bucket.samples),
            Some(3)
        );
        assert_eq!(restored.buckets(Tier::EightHours).len(), 1);
    }

    /// Exactly the buckets whose time ended since the last look.
    #[test]
    fn ended_buckets_are_handed_out_once() {
        let mut series = BarSeries::new(0);
        for second in 0..=2 * 3_600 {
            count(&mut series, MIDNIGHT + second * SECOND);
        }
        let ended = |after: i64, until: i64| -> Vec<(Tier, i64)> {
            series
                .ended((MIDNIGHT + after * MINUTE, MIDNIGHT + until * MINUTE))
                .map(|(tier, bucket)| (tier, (bucket.start_utc_ns - MIDNIGHT) / MINUTE))
                .collect()
        };
        assert_eq!(ended(58, 59), vec![(Tier::OneMinute, 58)]);
        assert_eq!(
            ended(59, 60),
            vec![
                (Tier::OneMinute, 59),
                (Tier::FiveMinutes, 55),
                (Tier::TenMinutes, 50),
                (Tier::ThirtyMinutes, 30),
                (Tier::OneHour, 0),
            ]
        );
        assert_eq!(ended(60, 60), vec![]);
        assert_eq!(ended(0, 120).len(), 120 + 24 + 12 + 4 + 2 + 1);
    }

    /// Set back, the clock runs over its time again: later buckets go.
    #[test]
    fn a_clock_set_back_makes_room() {
        let mut series = BarSeries::new(0);
        for minute in 0..90 {
            count(&mut series, MIDNIGHT + minute * MINUTE);
        }
        let back = MIDNIGHT + 30 * MINUTE + 5 * SECOND;
        series.forget_after(back);
        count(&mut series, back);
        assert_eq!(series.buckets(Tier::OneMinute).len(), 31);
        assert_eq!(
            series
                .buckets(Tier::OneMinute)
                .back()
                .map(|bucket| bucket.samples),
            Some(2)
        );
    }
}
