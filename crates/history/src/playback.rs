//! A bounded chart of the recorder. The disk keeps each original reading.
//!
//! For a live day, refresh the partial ends rather than reading yesterday
//! again on every tick. An hour or less shows the original timestamps.

use std::collections::BTreeMap;

use dgxtop_core::event::figures::{Column, Kept, Moment, Record};
use dgxtop_core::event::timeline::{GAP_MS, Playback, Window};
use dgxtop_core::num::to_f32_lossy;

const DETAILS_MS: i64 = 10 * 60_000;

#[derive(Debug, Default)]
struct Bucket {
    first_ms: i64,
    last_ms: i64,
    first_boot: String,
    last_boot: String,
    count: usize,
    gaps: usize,
    levels: Vec<Option<f32>>,
}

impl Bucket {
    fn starts_after_gap(&self, previous: &Self) -> bool {
        self.first_ms.saturating_sub(previous.last_ms) > GAP_MS
            || self.first_boot != previous.last_boot
    }

    fn observe(&mut self, at_ms: i64, boot: String) {
        if self.count == 0 {
            self.first_ms = at_ms;
            self.first_boot.clone_from(&boot);
        } else if at_ms.saturating_sub(self.last_ms) > GAP_MS || boot != self.last_boot {
            self.gaps += 1;
        }
        self.count += 1;
        self.last_ms = at_ms;
        self.last_boot = boot;
    }

    fn take(&mut self, index: usize, kept: Kept, level: f64) {
        if index >= self.levels.len() {
            self.levels.resize(index + 1, None);
        }
        let value = to_f32_lossy(level);
        let slot = &mut self.levels[index];
        *slot = Some(match (*slot, kept) {
            (Some(old), Kept::Highest) => old.max(value),
            (Some(old), Kept::Lowest) => old.min(value),
            _ => value,
        });
    }
}

/// Holds only one zoom level for one chart. Details are decoded only
/// close up, retaining just the last complete snapshot.
#[derive(Debug, Default)]
pub struct Chart {
    window: Window,
    buckets: BTreeMap<i64, Bucket>,
    indices: BTreeMap<Column, usize>,
    full: Option<Moment>,
}

impl Chart {
    /// Returns the disjoint reads still needed for this range. Discard the
    /// chart on cancellation or error, so partial reads are never reused.
    pub fn prepare(&mut self, window: Window) -> Vec<Window> {
        let previous = self.window;
        self.window = window;
        let width = window.bucket_ms();
        let first = window.from_ms.div_euclid(width);
        let mut reads = Vec::with_capacity(2);
        let advance = window.from_ms.saturating_sub(previous.from_ms);
        // Only reuse when the chart follows time, not when browsing a
        // different range or switching from overview to detailed readings.
        if !self.details()
            && previous.bucket_ms() == width
            && (0..=60_000).contains(&advance)
            && previous.to_ms.saturating_add(advance) == window.to_ms
            && !self.buckets.is_empty()
        {
            self.buckets.retain(|key, _| *key >= first);
            // Reread the trailing partial bucket (including late commits).
            self.buckets.pop_last();
            if self
                .buckets
                .first_key_value()
                .is_some_and(|(_, bucket)| bucket.first_ms < window.from_ms)
            {
                self.buckets.pop_first();
                reads.push(Window {
                    from_ms: window.from_ms,
                    to_ms: first
                        .saturating_add(1)
                        .saturating_mul(width)
                        .saturating_sub(1),
                });
            }
            if let Some((last, _)) = self.buckets.last_key_value() {
                reads.push(Window {
                    from_ms: last.saturating_add(1).saturating_mul(width),
                    to_ms: window.to_ms,
                });
                return reads;
            }
        }
        self.indices.clear();
        self.buckets.clear();
        self.full = None;
        vec![window]
    }

    #[must_use]
    pub const fn details(&self) -> bool {
        self.window.to_ms.saturating_sub(self.window.from_ms) <= DETAILS_MS
    }

    /// Samples of each requested interval arrive in timestamp order.
    pub fn take(&mut self, mut sample: Moment) {
        let key = sample.at_ms.div_euclid(self.window.bucket_ms());
        let bucket = self.buckets.entry(key).or_default();
        bucket.observe(sample.at_ms, std::mem::take(&mut sample.boot));
        for (column, level) in sample.figures.drain(..) {
            let kept = column.kept;
            let next = self.indices.len();
            let index = *self.indices.entry(column).or_insert(next);
            bucket.take(index, kept, level);
        }
        if !sample.everything.is_empty() || !sample.programs.is_empty() {
            self.full = Some(sample);
        }
    }

    /// The columns can change when a device appears or disappears.
    #[must_use]
    pub fn playback(&self) -> Playback {
        let mut view = Playback {
            window: self.window,
            ..Playback::default()
        };
        let mut record = Record::default();
        let mut columns: Vec<_> = self.indices.iter().collect();
        columns.sort_unstable_by_key(|&(_, index)| *index);
        record.columns = columns.into_iter().map(|(col, _)| col.clone()).collect();
        let mut previous = None;
        for bucket in self.buckets.values() {
            view.count += bucket.count;
            view.first_ms.get_or_insert(bucket.first_ms);
            view.last_ms = Some(bucket.last_ms);
            view.gaps += bucket.gaps
                + usize::from(previous.is_some_and(|last| bucket.starts_after_gap(last)));
            previous = Some(bucket);
            let mut row = bucket.levels.clone();
            row.resize(record.columns.len(), None);
            record.rows.push((bucket.last_ms, row));
        }
        if let Some(full) = &self.full {
            view.full_ms = Some(full.at_ms);
            record.programs.clone_from(&full.programs);
            record.everything.clone_from(&full.everything);
        }
        view.record = (view.count > 0).then_some(record);
        view
    }
}
