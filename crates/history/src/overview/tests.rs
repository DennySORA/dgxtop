//! From committed snapshots to the bars, to the file and back.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use dgxtop_core::canonical::ImmutableSnapshot;
use dgxtop_core::errors::InfraError;
use dgxtop_core::metric::ids;
use dgxtop_core::naming::entity;
use dgxtop_core::ports::OverviewStore;
use dgxtop_core::testing::{FakeClock, MemoryLogger, metric_key, snapshot_entry, snapshot_of};

use super::*;

const SECOND: i64 = 1_000_000_000;
const MINUTE: i64 = 60 * SECOND;
/// Fourteen minutes past an hour.
const START: i64 = 1_790_000_040 * SECOND;
const GPU: &str = "gpu:GPU-1";

fn series(metric: &str, entity: &str) -> SeriesInEveryBoot {
    SeriesInEveryBoot::from(&metric_key(entity, metric, "test"))
}

fn temperature() -> SeriesInEveryBoot {
    series(ids::GPU_TEMPERATURE, GPU)
}

/// Commits a snapshot a second, as the state does.
struct Rig {
    clock: Arc<FakeClock>,
    history: OverviewHistory,
    revision: u64,
}

impl Rig {
    fn new(kept_on_disk: bool) -> Self {
        let clock = FakeClock::new(500 * 1_000_000_000);
        clock.advance_ms(40_000);
        Self {
            history: OverviewHistory::new(clock.clone(), 0, kept_on_disk),
            clock,
            revision: 0,
        }
    }

    fn now(&self) -> i64 {
        i64::try_from(self.clock.now_utc_ns()).unwrap()
    }

    /// The commit of `values` read now, each current for three seconds.
    fn committed(&mut self, values: &[(&str, &str, Option<f64>)]) -> ImmutableSnapshot {
        self.revision += 1;
        let read = self.clock.now_boot_ns();
        let entries = values
            .iter()
            .map(|(metric, entity, value)| {
                let mut entry = snapshot_entry(&metric_key(entity, metric, "test"), *value, read);
                entry.sample.snapshot_revision = self.revision;
                entry.stale_after_boot_ns = value.map(|_| read + 3_000_000_000);
                ("gpu", entry)
            })
            .collect();
        snapshot_of(self.revision, entries)
    }

    /// Records the GPU's temperature once a second for `seconds`.
    fn run(&mut self, seconds: i64, value: f64) {
        for _ in 0..seconds {
            let snapshot = self.committed(&[(ids::GPU_TEMPERATURE, GPU, Some(value))]);
            self.history.record(&snapshot);
            self.clock.advance_ms(1_000);
        }
    }

    /// The bars of `tier`: minutes since the start, seconds held, mean.
    fn bars(&self, tier: Tier) -> Vec<(i64, u64, f64)> {
        let window = tier.window_ending_at(self.now(), 0, 300);
        self.history
            .bars(&temperature(), tier, window)
            .iter()
            .map(|bar| {
                let start = (bar.start_utc_ns - START) / MINUTE;
                (start, bar.covered_ns / 1_000_000_000, bar.mean().unwrap())
            })
            .collect()
    }
}

/// The file, as the store keeps it.
#[derive(Default)]
struct File {
    kept: Mutex<BTreeMap<(SeriesInEveryBoot, Tier, i64), OverviewBucket>>,
    saves: AtomicUsize,
    prunes: AtomicUsize,
    fails: AtomicBool,
}

impl File {
    fn answer(&self) -> Result<(), InfraError> {
        if self.fails.load(Ordering::SeqCst) {
            return Err(InfraError::Database("disk full".to_owned()));
        }
        Ok(())
    }

    fn rows(&self, tier: Tier) -> usize {
        let kept = self.kept.lock().unwrap();
        kept.keys().filter(|(_, kept, _)| *kept == tier).count()
    }
}

struct Store(Arc<File>);

impl OverviewStore for Store {
    fn load(&mut self) -> Result<Vec<StoredSeries>, InfraError> {
        self.0.answer()?;
        let mut stored: BTreeMap<SeriesInEveryBoot, Vec<(Tier, OverviewBucket)>> = BTreeMap::new();
        for ((series, tier, _), bucket) in self.0.kept.lock().unwrap().iter() {
            stored
                .entry(series.clone())
                .or_default()
                .push((*tier, *bucket));
        }
        Ok(stored
            .into_iter()
            .map(|(series, buckets)| StoredSeries { series, buckets })
            .collect())
    }

    fn save(&mut self, buckets: &[StoredSeries]) -> Result<(), InfraError> {
        self.0.answer()?;
        self.0.saves.fetch_add(1, Ordering::SeqCst);
        let rows = buckets.iter().flat_map(|stored| {
            stored.buckets.iter().map(|(tier, bucket)| {
                let key = (stored.series.clone(), *tier, bucket.start_utc_ns);
                (key, *bucket)
            })
        });
        self.0.kept.lock().unwrap().extend(rows);
        Ok(())
    }

    fn prune(&mut self) -> Result<(), InfraError> {
        self.0.prunes.fetch_add(1, Ordering::SeqCst);
        self.0.answer()
    }
}

fn keeper(rig: &Rig, file: &Arc<File>) -> (Keeper<OverviewFile>, Arc<MemoryLogger>) {
    let logger = Arc::new(MemoryLogger::default());
    let file = OverviewFile {
        history: rig.history.clone(),
        store: Box::new(Store(Arc::clone(file))),
    };
    let clock = rig.clock.clone();
    (Keeper::new(file, clock, logger.clone()), logger)
}

/// Every size shows the mean of the time it holds; a time without readings
/// has no bar, and a reading without a value holds nothing.
#[test]
fn committed_readings_fill_the_bars_of_every_size() {
    let mut rig = Rig::new(false);
    rig.run(60, 40.0);
    rig.run(60, 70.0);
    // The host stops answering: the last value holds two seconds longer.
    rig.clock.advance_ms(5 * 60_000);
    let silent = rig.committed(&[(ids::GPU_TEMPERATURE, GPU, None)]);
    rig.history.record(&silent);
    rig.clock.advance_ms(10_000);
    rig.run(30, 20.0);
    assert_eq!(
        rig.bars(Tier::OneMinute),
        vec![(0, 60, 40.0), (1, 60, 70.0), (2, 2, 70.0), (7, 30, 20.0)]
    );
    let mean = (40.0 * 60.0 + 70.0 * 62.0 + 20.0 * 30.0) / 152.0;
    let day = rig.bars(Tier::OneDay);
    assert_eq!(day.len(), 1);
    assert_eq!(day[0].1, 152);
    assert!((day[0].2 - mean).abs() < 1e-9);
    assert_eq!(rig.history.disk(), DiskHistory::Off);
}

/// Only what the charts show is kept, and a snapshot counts once however
/// often it is handed over.
#[test]
fn only_overview_series_are_kept_and_each_commit_once() {
    let mut rig = Rig::new(false);
    let snapshot = rig.committed(&[
        (ids::GPU_TEMPERATURE, GPU, Some(50.0)),
        (ids::CPU_UTILIZATION_TOTAL, entity::CPU_AGGREGATE, Some(5.0)),
        (ids::CPU_UTILIZATION_TOTAL, "cpu.core.3", Some(9.0)),
        (ids::GPU_ENERGY_TOTAL, GPU, Some(1.0)),
    ]);
    rig.history.record(&snapshot);
    rig.clock.advance_ms(2_000);
    rig.history.record(&snapshot);
    rig.clock.advance_ms(1_000);
    assert_eq!(rig.history.book().series.len(), 2);
    assert_eq!(rig.bars(Tier::OneMinute), vec![(0, 3, 50.0)]);
    let core = series(ids::CPU_UTILIZATION_TOTAL, "cpu.core.3");
    let window = Tier::OneMinute.window_ending_at(rig.now(), 0, 10);
    assert_eq!(rig.history.bars(&core, Tier::OneMinute, window), vec![]);
}

/// Each new container brings an interface: past the limit the series whose
/// data ended first goes, never one that still gets readings.
#[test]
fn the_series_that_ended_first_gives_way() {
    let mut rig = Rig::new(false);
    for container in 0..MAX_OVERVIEW_SERIES + 5 {
        let interface = format!("netif:{container}");
        let snapshot = rig.committed(&[
            (ids::GPU_TEMPERATURE, GPU, Some(50.0)),
            (ids::NET_RX_BPS, &interface, Some(1.0)),
        ]);
        rig.history.record(&snapshot);
        rig.clock.advance_ms(60_000);
    }
    let kept: Vec<SeriesInEveryBoot> = rig.history.book().series.keys().cloned().collect();
    assert_eq!(kept.len(), MAX_OVERVIEW_SERIES);
    let is_kept = |entity: &str| kept.contains(&series(ids::NET_RX_BPS, entity));
    assert!(kept.contains(&temperature()));
    assert!(!is_kept("netif:5") && is_kept("netif:6"));
}

/// A wall clock set back an hour does not stop the recording for an hour.
#[test]
fn a_clock_set_back_starts_over_from_there() {
    let mut rig = Rig::new(false);
    rig.run(180, 40.0);
    rig.clock.step_utc_ns(-120 * SECOND);
    rig.run(10, 90.0);
    let minutes = rig.bars(Tier::OneMinute);
    assert_eq!(minutes.len(), 2);
    assert_eq!(minutes[0], (0, 60, 40.0));
    assert_eq!((minutes[1].0, minutes[1].1), (1, 70));
}

/// Nothing is recorded before the file is read; then the history goes on
/// where it ended, whatever lies ahead of the clock left out.
#[test]
fn the_history_goes_on_where_the_file_ended() {
    let mut rig = Rig::new(true);
    let file = Arc::new(File::default());
    let mut minute = OverviewBucket::new(START - MINUTE);
    minute.hold(30.0, 20 * 1_000_000_000);
    let mut ahead = OverviewBucket::new(START + 90 * MINUTE);
    ahead.hold(99.0, 1);
    for bucket in [minute, ahead] {
        let key = (temperature(), Tier::OneMinute, bucket.start_utc_ns);
        file.kept.lock().unwrap().insert(key, bucket);
    }
    rig.run(2, 50.0);
    assert_eq!(rig.bars(Tier::OneMinute), vec![]);
    assert!(keeper(&rig, &file).0.load());
    rig.run(8, 50.0);
    assert_eq!(
        rig.bars(Tier::OneMinute),
        vec![(-1, 20, 30.0), (0, 8, 50.0)]
    );
    assert_eq!(
        rig.bars(Tier::OneHour),
        vec![(-14, 28, (600.0 + 400.0) / 28.0)]
    );
    assert_eq!(rig.history.disk(), DiskHistory::On);
}

/// Once a minute what ended is written, once an hour the file is pruned;
/// read back after the end, it gives the same bars.
#[test]
fn the_file_holds_every_bar_once() {
    let mut rig = Rig::new(true);
    let file = Arc::new(File::default());
    let (mut keeper, logger) = keeper(&rig, &file);
    assert!(keeper.load());
    rig.run(3, 10.0);
    for minute in 0..125_u32 {
        rig.run(60, f64::from(minute));
        keeper.save_ended_minutes();
        assert_eq!(
            file.rows(Tier::OneMinute),
            usize::try_from(minute).unwrap() + 1
        );
    }
    assert_eq!(file.saves.load(Ordering::SeqCst), 125);
    assert_eq!(file.prunes.load(Ordering::SeqCst), 2, "at each full hour");
    rig.run(20, 3.0);
    keeper.save_the_rest();

    let later = Rig::new(true);
    later.clock.advance_ms(125 * 60_000 + 23_000);
    assert!(self::keeper(&later, &file).0.load());
    for tier in Tier::ALL {
        assert_eq!(later.bars(tier), rig.bars(tier), "{tier:?}");
    }
    assert_eq!(logger.records(), vec![]);
}

/// A file of an earlier version can lack bars that had ended, those of a
/// disk that was gone before they did. They are made of its minutes and go
/// with the first write that works, so they stay when the minutes make room.
#[test]
fn bars_the_file_lacked_are_written_once() {
    let mut rig = Rig::new(true);
    let file = Arc::new(File::default());
    let disk = series(ids::DISK_READ_BPS, "blockdev:8:32");
    for (series, minutes_ago) in [(&disk, 200), (&disk, 199), (&temperature(), 1)] {
        let mut minute = OverviewBucket::new(START - minutes_ago * MINUTE);
        minute.hold(30.0, 60 * 1_000_000_000);
        let key = (series.clone(), Tier::OneMinute, minute.start_utc_ns);
        file.kept.lock().unwrap().insert(key, minute);
    }
    let (mut keeper, _) = keeper(&rig, &file);
    assert!(keeper.load());
    let seconds_in_new_hours = [true, false, false].map(|fails| {
        file.fails.store(fails, Ordering::SeqCst);
        rig.run(60, 50.0);
        keeper.save_ended_minutes();
        let mut kept = file.kept.lock().unwrap();
        let hours = kept.extract_if(.., |(_, tier, _), _| *tier == Tier::OneHour);
        let covered_ns: u64 = hours.map(|(_, hour)| hour.covered_ns).sum();
        drop(kept);
        covered_ns / 1_000_000_000
    });
    assert_eq!(seconds_in_new_hours, [0, 120, 0]);
}

/// While the file cannot be written the charts say so and the log once;
/// the next write that works holds everything missed.
#[test]
fn a_failed_write_is_shown_and_made_up_for() {
    let mut rig = Rig::new(true);
    let file = Arc::new(File::default());
    let (mut keeper, logger) = keeper(&rig, &file);
    assert!(keeper.load());
    file.fails.store(true, Ordering::SeqCst);
    rig.run(3, 10.0);
    for _ in 0..3 {
        rig.run(60, 10.0);
        keeper.save_ended_minutes();
    }
    let issue = InfraError::Database("disk full".to_owned()).to_string();
    assert_eq!(rig.history.disk(), DiskHistory::Failed(issue));
    file.fails.store(false, Ordering::SeqCst);
    rig.run(60, 10.0);
    keeper.save_ended_minutes();
    assert_eq!(rig.history.disk(), DiskHistory::On);
    assert_eq!(file.rows(Tier::OneMinute), 4);
    let lines = logger.records();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].2.contains("disk full"), "{lines:?}");
}

/// A file that cannot be read is left alone; the charts of this run stay.
#[test]
fn a_file_that_cannot_be_read_is_left_alone() {
    let mut rig = Rig::new(true);
    let file = Arc::new(File::default());
    file.fails.store(true, Ordering::SeqCst);
    let (keeper, _) = keeper(&rig, &file);
    let (stop, stopped) = mpsc::channel();
    keeper.run(&stopped);
    drop(stop);
    rig.run(5, 10.0);
    assert_eq!(rig.bars(Tier::OneMinute), vec![(0, 5, 10.0)]);
    assert!(matches!(rig.history.disk(), DiskHistory::Failed(_)));
    assert_eq!(file.saves.load(Ordering::SeqCst), 0);
}

/// Told to stop, the keeper writes the minute it is in and ends at once.
#[test]
fn stopping_writes_the_unfinished_minute() {
    let mut rig = Rig::new(true);
    let file = Arc::new(File::default());
    let (keeper, _) = keeper(&rig, &file);
    let (stop, stopped) = mpsc::channel();
    let thread = std::thread::spawn(move || keeper.run(&stopped));
    while rig.history.book().opening {
        std::thread::yield_now();
    }
    rig.run(20, 10.0);
    stop.send(()).unwrap();
    thread.join().unwrap();
    let rows = std::mem::take(&mut *file.kept.lock().unwrap());
    let covered: Vec<u64> = rows.values().map(|bucket| bucket.covered_ns).collect();
    assert_eq!(covered, vec![20_000_000_000]);
}
