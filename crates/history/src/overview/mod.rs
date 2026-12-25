//! The Overview History (D-82): the bars of the series the charts show.
//!
//! [`OverviewHistory::record`] takes each committed snapshot; a reading
//! holds until the next one ([`HeldSeries`]) and fills the bars of every
//! size directly, which is all that is kept. The Manager reads the bars
//! through `OverviewReader`; an [`OverviewKeeper`] keeps them in a file.

mod keeper;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dgxtop_compression::BarSeries;
use dgxtop_core::canonical::{DomainSnapshot, ImmutableSnapshot, SnapshotEntry};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::CollectorId;
use dgxtop_core::overview_history::{
    MAX_OVERVIEW_SERIES, OverviewBucket, SeriesInEveryBoot, StoredSeries, is_overview_series,
};
use dgxtop_core::ports::OverviewReader;
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::DiskHistory;

use crate::held::HeldSeries;

pub use keeper::OverviewKeeper;

/// A wall clock set back further than this starts over from there; within
/// it the readings go on in the minute they were in.
const CLOCK_SET_BACK_NS: i64 = 60_000_000_000;

/// The one Overview History: cheap to clone, shared by the thread that
/// commits, the readers and the keeper.
#[derive(Clone)]
pub struct OverviewHistory {
    clock: Arc<dyn TimeProvider>,
    book: Arc<Mutex<Book>>,
}

impl fmt::Debug for OverviewHistory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OverviewHistory")
            .field("series", &self.book().series.len())
            .finish_non_exhaustive()
    }
}

struct Book {
    /// The local clock's offset from UTC, which the bars follow.
    shift_ns: i64,
    series: BTreeMap<SeriesInEveryBoot, HeldSeries>,
    /// The revision of each domain last recorded.
    recorded: BTreeMap<CollectorId, u64>,
    /// The latest wall clock time seen.
    latest_utc_ns: i64,
    /// Its file is not read yet: recording starts on top of what it holds.
    opening: bool,
    disk: DiskHistory,
}

impl OverviewHistory {
    /// `kept_on_disk`: an [`OverviewKeeper`] reads the file first, and the
    /// recording starts when it has.
    #[must_use]
    pub fn new(clock: Arc<dyn TimeProvider>, utc_offset_s: i32, kept_on_disk: bool) -> Self {
        let book = Book {
            shift_ns: i64::from(utc_offset_s).saturating_mul(1_000_000_000),
            series: BTreeMap::new(),
            recorded: BTreeMap::new(),
            latest_utc_ns: i64::MIN,
            opening: kept_on_disk,
            disk: if kept_on_disk {
                DiskHistory::On
            } else {
                DiskHistory::Off
            },
        };
        Self {
            clock,
            book: Arc::new(Mutex::new(book)),
        }
    }

    /// Takes the readings `snapshot` committed since the last one recorded.
    pub fn record(&self, snapshot: &ImmutableSnapshot) {
        let now = self.now_utc_ns();
        let since_boot = i64::try_from(self.clock.now_boot_ns()).unwrap_or(i64::MAX);
        let mut book = self.book();
        if book.opening {
            return;
        }
        book.follow_clock(now);
        for (collector, domain) in &snapshot.domains {
            let recorded = book.recorded.get(collector).copied().unwrap_or_default();
            if domain.revision > recorded {
                book.record(domain, recorded, now.saturating_sub(since_boot));
                book.recorded.insert(collector.clone(), domain.revision);
            }
        }
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now_utc_ns(&self) -> i64 {
        i64::try_from(self.clock.now_utc_ns()).unwrap_or(i64::MAX)
    }

    /// Starts recording on top of what the file held. What lies ahead of
    /// the clock is left out: it would keep new readings from their time.
    fn open(&self, stored: Vec<StoredSeries>, disk: DiskHistory) {
        let now = self.now_utc_ns();
        let shift_ns = self.book().shift_ns;
        let series = stored
            .into_iter()
            .map(|stored| {
                let past = stored
                    .buckets
                    .into_iter()
                    .filter(|(_, bucket)| bucket.start_utc_ns <= now);
                let bars = BarSeries::restored(shift_ns, past);
                (stored.series, HeldSeries::new(bars))
            })
            .collect();
        let mut book = self.book();
        book.series = series;
        book.disk = disk;
        book.opening = false;
    }

    /// The bars of every size whose time ended after `after` and by
    /// `until`, with what the readings held until then.
    fn ended(&self, after: i64, until: i64) -> Vec<StoredSeries> {
        self.stored(until, |series| {
            series.bars().ended((after, until)).collect()
        })
    }

    /// The bars that ended after `after`, and the minute each series is in.
    fn unsaved(&self, after: i64, now: i64) -> Vec<StoredSeries> {
        self.stored(now, |series| {
            let ended = series.bars().ended((after, now));
            let minute = series.bars().buckets(Tier::OneMinute).back().copied();
            let is_unfinished = |minute: &OverviewBucket| {
                minute
                    .start_utc_ns
                    .saturating_add(Tier::OneMinute.step_i64())
                    > now
            };
            ended
                .chain(
                    minute
                        .filter(is_unfinished)
                        .map(|minute| (Tier::OneMinute, minute)),
                )
                .collect()
        })
    }

    fn stored(
        &self,
        until: i64,
        buckets: impl Fn(&HeldSeries) -> Vec<(Tier, OverviewBucket)>,
    ) -> Vec<StoredSeries> {
        let mut book = self.book();
        book.series
            .iter_mut()
            .filter_map(|(series, held)| {
                held.record_until(until);
                let buckets = buckets(held);
                (!buckets.is_empty()).then(|| StoredSeries {
                    series: series.clone(),
                    buckets,
                })
            })
            .collect()
    }

    fn set_disk(&self, disk: DiskHistory) {
        self.book().disk = disk;
    }
}

impl Book {
    /// Starts over from `now` when the wall clock was set back.
    fn follow_clock(&mut self, now: i64) {
        if now < self.latest_utc_ns.saturating_sub(CLOCK_SET_BACK_NS) {
            for series in self.series.values_mut() {
                series.forget_after(now);
            }
        }
        self.latest_utc_ns = now;
    }

    /// Takes the Overview readings of `domain` committed after revision
    /// `recorded`; the host booted at `boot_utc_ns`.
    fn record(&mut self, domain: &DomainSnapshot, recorded: u64, boot_utc_ns: i64) {
        let utc = |boot_ns: u64| {
            i64::try_from(boot_ns)
                .unwrap_or(i64::MAX)
                .saturating_add(boot_utc_ns)
        };
        for (key, entry) in &domain.samples {
            if is_overview_series(key.metric_id.as_str(), key.entity_id.as_str())
                && entry.sample.snapshot_revision > recorded
            {
                let reading = held_value(entry).map(|(value, until)| (value, utc(until)));
                self.series_of(SeriesInEveryBoot::from(key))
                    .read(utc(entry.sample.sample_time_boot_ns()), reading);
            }
        }
    }

    /// The series, started when it is new; past [`MAX_OVERVIEW_SERIES`] the
    /// one whose data ended first gives way.
    fn series_of(&mut self, series: SeriesInEveryBoot) -> &mut HeldSeries {
        if self.series.len() >= MAX_OVERVIEW_SERIES
            && !self.series.contains_key(&series)
            && let Some(oldest) = self
                .series
                .iter()
                .min_by_key(|(_, held)| held.latest_time())
                .map(|(series, _)| series.clone())
        {
            self.series.remove(&oldest);
        }
        let shift_ns = self.shift_ns;
        self.series
            .entry(series)
            .or_insert_with(|| HeldSeries::new(BarSeries::new(shift_ns)))
    }
}

/// The value `entry` holds and the boot time it holds until; `None` for a
/// reading without one, or one that is not the history's (a replay).
fn held_value(entry: &SnapshotEntry) -> Option<(f64, u64)> {
    let value = entry
        .sample
        .value
        .filter(|_| entry.sample.eligible_for_history)?;
    Some((value.to_f64_lossy(), entry.stale_after_boot_ns?))
}

impl OverviewReader for OverviewHistory {
    fn bars(
        &self,
        series: &SeriesInEveryBoot,
        tier: Tier,
        window: (i64, i64),
    ) -> Vec<OverviewBucket> {
        let now = self.now_utc_ns();
        self.book()
            .series
            .get(series)
            .map_or_else(Vec::new, |held| held.window(tier, window, now))
    }

    fn disk(&self) -> DiskHistory {
        self.book().disk.clone()
    }
}
