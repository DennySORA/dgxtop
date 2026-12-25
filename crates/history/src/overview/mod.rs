//! The Overview History (D-82): the bars of the series the charts show.
//!
//! [`OverviewHistory::record`] takes the snapshot of each beat; a reading
//! holds until the next one ([`HeldSeries`]) and fills the bars of every
//! size directly, which is all that is kept. [`OverviewHistory::keep`]
//! keeps them in a file.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dgxtop_compression::BarSeries;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::Series;
use dgxtop_core::overview_history::{
    MAX_OVERVIEW_SERIES, OVERVIEW_METRICS, OverviewBucket, StoredSeries, is_overview_series,
};
use dgxtop_core::ports::{Logger, OverviewStore};
use dgxtop_core::snapshot::{Entry, Snapshot};
use dgxtop_core::tiers::Tier;
use dgxtop_core::view::DiskHistory;

use crate::clock::{ClockWatch, Now};
use crate::held::HeldSeries;
use crate::keeper::{Keeper, Kept, Lacking};

/// The one Overview History: cheap to clone, shared by the Manager's thread
/// and the one that keeps the file.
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
    series: BTreeMap<Series, HeldSeries>,
    clock: ClockWatch,
    /// Its file is not read yet: recording starts on top of what it holds.
    opening: bool,
    disk: DiskHistory,
}

impl OverviewHistory {
    /// `kept_on_disk`: [`Self::keep`] reads the file first, and the
    /// recording starts when it has.
    #[must_use]
    pub fn new(clock: Arc<dyn TimeProvider>, utc_offset_s: i32, kept_on_disk: bool) -> Self {
        let book = Book {
            shift_ns: i64::from(utc_offset_s).saturating_mul(1_000_000_000),
            series: BTreeMap::new(),
            clock: ClockWatch::new(),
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

    /// Takes the latest values of `snapshot`. One taken before changes
    /// nothing: it holds from the time it was read.
    pub fn record(&self, snapshot: &Snapshot) {
        let now = Now::of(&*self.clock);
        let mut book = self.book();
        if book.opening {
            return;
        }
        if book.clock.was_set_back(now) {
            for series in book.series.values_mut() {
                series.forget_after(now.utc_ns);
            }
        }
        let latest = OVERVIEW_METRICS
            .into_iter()
            .flat_map(|metric| snapshot.values.of(metric));
        for entry in latest.filter(|entry| is_overview_series(&entry.series)) {
            book.take(entry, now);
        }
    }

    /// The bars of `tier` of `series` that start in `window`, `[start,
    /// end)` in UTC, oldest first, the last one with everything until now;
    /// a time without data has no bar.
    #[must_use]
    pub fn bars(&self, series: &Series, tier: Tier, window: (i64, i64)) -> Vec<OverviewBucket> {
        let now = Now::of(&*self.clock).utc_ns;
        self.book()
            .series
            .get(series)
            .map_or_else(Vec::new, |held| held.window(tier, window, now))
    }

    /// Whether it is kept on disk, and why not when that failed.
    #[must_use]
    pub fn disk(&self) -> DiskHistory {
        self.book().disk.clone()
    }

    /// Keeps the bars in `store` until `stop` says so or its sender is gone.
    pub fn keep(
        &self,
        store: Box<dyn OverviewStore>,
        logger: Arc<dyn Logger>,
        stop: &Receiver<()>,
    ) {
        let history = self.clone();
        let clock = Arc::clone(&self.clock);
        Keeper::new(OverviewFile { history, store }, clock, logger).run(stop);
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts recording on top of what the file held. What lies ahead of
    /// the clock is left out: it would keep new readings from their time.
    fn open(&self, stored: Vec<StoredSeries>, now: Now) {
        let shift_ns = self.book().shift_ns;
        let series = stored
            .into_iter()
            .map(|stored| {
                let past = stored
                    .buckets
                    .into_iter()
                    .filter(|(_, bucket)| bucket.start_utc_ns <= now.utc_ns);
                let bars = BarSeries::restored(shift_ns, past);
                (stored.series, HeldSeries::new(bars))
            })
            .collect();
        let mut book = self.book();
        book.series = series;
        book.opening = false;
    }
}

impl Book {
    /// Takes the latest answer of one series. The first that has a value
    /// starts it.
    fn take(&mut self, entry: &Entry, now: Now) {
        let at = now.utc_of(entry.read_ns);
        let until = now.utc_of(entry.stale_ns);
        let reading = entry.answer.ok().map(|value| (value.to_f64_lossy(), until));
        if let Some(series) = self.series.get_mut(&entry.series) {
            series.read(at, reading);
        } else if entry.current(now.boot_ns).is_some() {
            self.start(entry.series.clone()).read(at, reading);
        }
    }

    /// What the file lacks, with what the readings held until then.
    fn lacking(&mut self, lacking: Lacking) -> Vec<StoredSeries> {
        self.series
            .iter_mut()
            .filter_map(|(series, held)| {
                held.record_until(lacking.until);
                let buckets = lacking.of(held.bars_mut());
                (!buckets.is_empty()).then(|| StoredSeries {
                    series: series.clone(),
                    buckets,
                })
            })
            .collect()
    }

    /// Starts a new series; past [`MAX_OVERVIEW_SERIES`] the one whose data
    /// ended first gives way.
    fn start(&mut self, series: Series) -> &mut HeldSeries {
        if self.series.len() >= MAX_OVERVIEW_SERIES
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

/// The Overview History and its file.
struct OverviewFile {
    history: OverviewHistory,
    store: Box<dyn OverviewStore>,
}

impl Kept for OverviewFile {
    const TARGET: &'static str = "history.overview";

    fn open(&mut self, now: Now) -> Result<(), InfraError> {
        let loaded = self.store.load();
        let stored = loaded.inspect_err(|_| self.history.open(Vec::new(), now))?;
        self.history.open(stored, now);
        Ok(())
    }

    fn save(&mut self, lacking: Lacking) -> Result<(), InfraError> {
        let bars = self.history.book().lacking(lacking);
        self.store.save(&bars)
    }

    fn prune(&mut self) -> Result<(), InfraError> {
        self.store.prune()
    }

    fn set_disk(&self, disk: DiskHistory) {
        self.history.book().disk = disk;
    }
}
