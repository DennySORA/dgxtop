//! From the snapshots to the bars, to the file and back.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;

use dgxtop_core::bars::{Bar, BarSize, Stretch, Window};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{self, Entity, EntityKind, attributes, block_layer};
use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::{ProcessKey, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::ports::HistoryStore;
use dgxtop_core::process_history::RunMetric;
use dgxtop_core::process_model::{RunDetail, RunRequest};
use dgxtop_core::reading::Missing;
use dgxtop_core::recorded::{
    BlockId, Changes, Earlier, EarlierBar, Recorded, StoredBlock, StoredRun, StoredSeries,
};
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::testing::{
    self, FakeClock, MemoryLogger, gpu_process, measured, missing, process_table, put,
    test_process_key,
};
use dgxtop_core::view::DiskHistory;

use crate::keeper::File;
use crate::{History, Keeper};

const SECOND: u64 = 1_000_000_000;
const GPU: &str = "gpu:GPU-1";
/// The start of a block of every level.
const START: i64 = 4_146 * 5 * 86_400;

fn series(metric: Metric, entity: &str) -> Series {
    Series::new(metric, entity, "test")
}

/// The file, as the store keeps it.
#[derive(Default)]
struct Kept {
    series: BTreeMap<u32, Series>,
    runs: BTreeMap<ProcessKey, StoredRun>,
    blocks: BTreeMap<BlockId, StoredBlock>,
    last_number: u32,
    earlier: Earlier,
    saves: usize,
    fails: bool,
}

#[derive(Clone, Default)]
struct Store(Arc<Mutex<Kept>>);

impl Store {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap()
    }

    fn answer(&self) -> Result<MutexGuard<'_, Kept>, InfraError> {
        let kept = self.kept();
        if kept.fails {
            return Err(InfraError::Database("disk full".to_owned()));
        }
        Ok(kept)
    }
}

impl HistoryStore for Store {
    fn load(&mut self) -> Result<Recorded, InfraError> {
        let kept = self.answer()?;
        let blocks = kept.blocks.values().cloned();
        let (open, closed): (Vec<_>, Vec<_>) = blocks.partition(|block| block.is_open);
        let series = kept.series.iter().map(|(number, series)| StoredSeries {
            number: *number,
            series: series.clone(),
        });
        Ok(Recorded {
            series: series.collect(),
            runs: kept.runs.values().cloned().collect(),
            open,
            closed: closed
                .iter()
                .map(|block| (block.id, block.packed.len()))
                .collect(),
            last_number: kept.last_number,
            earlier: kept.earlier.clone(),
        })
    }

    fn read(&mut self, id: BlockId) -> Result<Option<Vec<u8>>, InfraError> {
        let kept = self.answer()?;
        Ok(kept.blocks.get(&id).map(|block| block.packed.clone()))
    }

    fn save(&mut self, changes: &Changes) -> Result<(), InfraError> {
        let mut kept = self.answer()?;
        for number in &changes.gone.series {
            kept.series.remove(number);
        }
        for key in &changes.gone.runs {
            kept.runs.remove(key);
        }
        for id in &changes.gone.blocks {
            kept.blocks.remove(id);
        }
        let series = changes.series.iter();
        kept.series
            .extend(series.map(|stored| (stored.number, stored.series.clone())));
        let runs = changes.runs.iter().cloned();
        kept.runs
            .extend(runs.map(|run| (run.info.key.clone(), run)));
        let blocks = changes.blocks.iter().cloned();
        kept.blocks.extend(blocks.map(|block| (block.id, block)));
        kept.last_number = changes.last_number;
        kept.earlier = Earlier::default();
        kept.saves += 1;
        drop(kept);
        Ok(())
    }
}

/// A history the tests show a snapshot a second, as the Manager does, and
/// whose keeper they call.
struct Rig {
    clock: Arc<FakeClock>,
    history: History,
    keeper: Keeper,
    logger: MemoryLogger,
}

impl Rig {
    /// Started `second` seconds after [`START`], a day after the boot.
    fn new(second: i64, kept_on_disk: bool) -> Self {
        let clock = FakeClock::new(86_400 * SECOND);
        let now = i64::try_from(clock.now_utc_ns()).unwrap();
        clock.step_utc_ns((START + second) * 1_000_000_000 - now);
        let boot = testing::host().boot;
        let (history, keeper) = History::new(clock.clone(), boot, kept_on_disk);
        Self {
            clock,
            history,
            keeper,
            logger: MemoryLogger::default(),
        }
    }

    /// One that has read `store`.
    fn on(second: i64, store: &Store) -> (Self, File) {
        let rig = Self::new(second, true);
        let file = rig.keeper.open(Box::new(store.clone()), &rig.logger);
        (rig, file.unwrap())
    }

    /// Seconds since [`START`].
    fn now(&self) -> i64 {
        let now = i64::try_from(self.clock.now_utc_ns()).unwrap();
        now / 1_000_000_000 - START
    }

    /// The snapshot of `values` read now, each current for three seconds.
    fn read(&self, values: &[(Metric, &str, Option<f64>)]) -> Snapshot {
        let read = self.clock.now_boot_ns();
        let mut snapshot = testing::snapshot();
        for (metric, entity, value) in values {
            let silent = || missing(Missing::TimedOut, read);
            let mut value = value.map_or_else(silent, |level| measured(level, read));
            value.stale_ns = read + 3 * SECOND;
            put(&mut snapshot, *metric, *entity, "test", value);
        }
        snapshot
    }

    /// Records once a second for `seconds` how warm the GPU is, and a job
    /// that uses as many percent of the CPU.
    fn run(&self, seconds: u64, value: f64) {
        for _ in 0..seconds {
            let mut snapshot = self.read(&[(Metric::GpuTemperature, GPU, Some(value))]);
            let mut job = gpu_process(9, "train", &[(GPU, Some(1 << 30))]);
            job.cpu_percent = Some(value);
            let read = self.clock.now_boot_ns();
            snapshot.processes = process_table(read, vec![job]);
            assert!(self.history.record(&snapshot));
            self.clock.advance_ns(SECOND);
        }
    }

    /// The bars of the GPU's temperature from the first one told on: when
    /// each begins after [`START`], for how many seconds it was told, its
    /// mean.
    fn bars(&self, step_s: i64) -> Vec<(i64, f64, f64)> {
        let window = Window::ending_at(START + self.now(), step_s, 2_000, 0);
        let temperature = series(Metric::GpuTemperature, GPU);
        let bars = self.history.open().bars(&temperature, &window);
        let told = |(place, bar): (usize, &Bar)| {
            let start = window.bar_start_s(place) - START;
            Some((start, bar.held_s, bar.mean()?))
        };
        bars.iter().enumerate().filter_map(told).collect()
    }

    /// What the job held on the GPU labelled `gpu` in the last three seconds
    /// that are over; `None` while the file is awaited.
    fn job_held(&self, gpu: &str) -> Option<Vec<Option<f64>>> {
        let window = Window::ending_at(START + self.now() - 1, 1, 3, 0);
        let mut pages = self.history.open();
        let bars = pages.held_by(&test_process_key(9), gpu, &window);
        (!pages.is_waiting()).then(|| bars.iter().map(Bar::mean).collect())
    }

    fn job(&self, bar: BarSize) -> Option<RunDetail> {
        let request = RunRequest {
            key: test_process_key(9),
            stretch: Stretch { bar, until_s: None },
            count: 1_998,
            latest_s: START + self.now() - 1,
        };
        self.history.open().run(&request, 0)
    }

    /// For how many seconds the job's use of the CPU is known, and its sum.
    fn job_cpu(&self, bar: BarSize) -> (f64, f64) {
        let detail = self.job(bar).unwrap();
        let cpu = detail
            .charts
            .iter()
            .find(|(metric, _)| *metric == RunMetric::Cpu);
        let mut whole = Bar::default();
        cpu.unwrap().1.iter().for_each(|bar| whole.merge(bar));
        (whole.held_s, whole.sum.round())
    }
}

/// Bars of every size show the mean of the time they hold; a time without
/// readings has none, and a reading without a value holds nothing.
#[test]
fn readings_fill_the_bars_of_every_size() {
    let rig = Rig::new(0, false);
    rig.run(60, 40.0);
    rig.run(60, 70.0);
    // The host stops answering: the last value holds two seconds longer.
    rig.clock.advance_ns(300 * SECOND);
    let silent = rig.read(&[(Metric::GpuTemperature, GPU, None)]);
    let _probed = rig.history.record(&silent);
    rig.clock.advance_ns(10 * SECOND);
    rig.run(31, 20.0);
    let minutes = [
        (0, 60.0, 40.0),
        (60, 60.0, 70.0),
        (120, 2.0, 70.0),
        (420, 30.0, 20.0),
    ];
    assert_eq!(rig.bars(60), minutes);
    assert_eq!(rig.bars(1).len(), 60 + 62 + 30);
    let day = rig.bars(86_400);
    let mean = (40.0 * 60.0 + 70.0 * 62.0 + 20.0 * 30.0) / 152.0;
    assert_eq!((day.len(), day[0].1), (1, 152.0));
    assert!((day[0].2 - mean).abs() < 1e-3);
    assert_eq!(rig.history.disk(), DiskHistory::Off);
}

/// Only what the charts show and what has ever had a value is kept, and a
/// reading counts once however often it is handed over.
#[test]
fn only_charted_series_are_kept_and_each_reading_once() {
    let rig = Rig::new(0, false);
    let snapshot = rig.read(&[
        (Metric::GpuTemperature, GPU, Some(50.0)),
        (Metric::GpuFanSpeed, GPU, None),
        (Metric::CpuUtilizationTotal, entity::CPU, Some(5.0)),
        (Metric::CpuUtilizationTotal, "cpu.core.3", Some(9.0)),
        (Metric::GpuEnergyTotal, GPU, Some(1.0)),
    ]);
    for _ in 0..5 {
        assert!(!rig.history.record(&snapshot), "no processes in it");
        rig.clock.advance_ns(SECOND);
    }
    assert_eq!(rig.bars(60), [(0, 3.0, 50.0)]);
    let store = Store::default();
    let (again, mut file) = Rig::on(0, &store);
    let _probed = again.history.record(&snapshot);
    again.keeper.tick(Some(&mut file), &again.logger);
    let kept: Vec<Series> = store.kept().series.values().cloned().collect();
    let expected = [
        series(Metric::CpuUtilizationTotal, entity::CPU),
        series(Metric::GpuTemperature, GPU),
    ];
    assert_eq!(kept, expected);
}

/// How busy a drive is, is kept once: not for each partition on it, nor for
/// a device that nobody says is a drive.
#[test]
fn a_drives_load_is_kept_without_its_partitions() {
    let store = Store::default();
    let (rig, mut file) = Rig::on(0, &store);
    let devices = ["disk:nvme0n1", "disk:nvme0n1p3", "disk:unknown"];
    let busy = devices.map(|device| (Metric::DiskBusy, device, Some(60.0)));
    let mut snapshot = rig.read(&busy);
    for (device, layer) in [
        (devices[0], block_layer::DISK),
        (devices[1], block_layer::PARTITION),
    ] {
        let entity = Entity::new(device, EntityKind::BlockDevice, device);
        let entity = entity.with(attributes::BLOCK_LAYER, layer);
        testing::add(&mut snapshot, entity);
    }
    let _probed = rig.history.record(&snapshot);
    rig.keeper.tick(Some(&mut file), &rig.logger);
    let kept: Vec<Series> = store.kept().series.values().cloned().collect();
    assert_eq!(kept, [series(Metric::DiskBusy, devices[0])]);
}

/// Each new container brings an interface: past the limit the series whose
/// data ended first goes, from the file too, never one that still gets
/// readings.
#[test]
fn the_series_that_ended_first_gives_way() {
    let store = Store::default();
    let (rig, mut file) = Rig::on(0, &store);
    for container in 0..260 {
        let interface = format!("netif:{container}");
        let snapshot = rig.read(&[
            (Metric::GpuTemperature, GPU, Some(50.0)),
            (Metric::NetRxBps, &interface, Some(1.0)),
        ]);
        let _probed = rig.history.record(&snapshot);
        rig.clock.advance_ns(10 * SECOND);
        if container % 100 == 0 {
            rig.keeper.tick(Some(&mut file), &rig.logger);
        }
    }
    rig.keeper.tick(Some(&mut file), &rig.logger);
    let kept: Vec<Series> = store.kept().series.values().cloned().collect();
    assert_eq!(kept.len(), 256);
    let is_kept = |container| kept.contains(&series(Metric::NetRxBps, container));
    assert!(kept.contains(&series(Metric::GpuTemperature, GPU)));
    assert!(!is_kept("netif:4") && is_kept("netif:5"));
}

/// A wall clock set back does not stop the recording: that time is filled
/// anew.
#[test]
fn a_clock_set_back_starts_over_from_there() {
    let rig = Rig::new(0, false);
    rig.run(181, 40.0);
    rig.clock.step_utc_ns(-120 * 1_000_000_000);
    rig.run(10, 90.0);
    let minutes = rig.bars(60);
    assert_eq!(minutes[0], (0, 60.0, 40.0));
    assert_eq!(minutes.len(), 2, "{minutes:?}");
    assert!(minutes[1].1 < 12.0 && minutes[1].2 > 80.0, "{minutes:?}");
}

/// A restart: the series and the runs come back as they were, those of the
/// closed blocks once the keeper has read them, and go on from there.
#[test]
fn the_history_goes_on_after_a_restart() {
    let store = Store::default();
    let (before, mut file) = Rig::on(0, &store);
    for value in [30.0, 60.0, 90.0] {
        before.run(1_200, value);
        before.keeper.tick(Some(&mut file), &before.logger);
    }
    let sizes = [BarSize::OneSecond, BarSize::OneMinute, BarSize::OneHour];
    let steps = [15, 60, 3_600];
    let charts = |rig: &Rig| {
        (
            steps.map(|step_s| rig.bars(step_s)),
            sizes.map(|bar| rig.job_cpu(bar)),
        )
    };
    charts(&before);
    before.keeper.bring_back(&mut file, &before.logger);
    let drawn = charts(&before);
    let since_its_first_table = (3_599.0, 1_200.0 * 180.0 - 30.0);
    assert_eq!(drawn.1[2], since_its_first_table);

    let (after, mut file) = Rig::on(3_600, &store);
    assert_ne!(charts(&after), drawn, "most of it is in the file alone");
    assert!(after.keeper.bring_back(&mut file, &after.logger));
    assert!(!after.keeper.bring_back(&mut file, &after.logger), "once");
    assert_eq!(charts(&after), drawn);
    let (old, new) = (before.history.runs(), after.history.runs());
    assert_eq!(new.runs, old.runs);
    assert!(new.kept_on_disk);

    after.run(61, 10.0);
    after.keeper.tick(Some(&mut file), &after.logger);
    let minutes = after.bars(60);
    assert_eq!(minutes.last(), Some(&(3_600, 60.0, 10.0)));
    assert_eq!(after.history.runs().runs.len(), 1, "the same run");
    assert_eq!(store.kept().series.len(), 1);
}

/// What a failed write left out goes with the next one; the owner learns
/// when the history is not kept, and when it is again, once each.
#[test]
fn a_failed_write_is_made_up_for() {
    let store = Store::default();
    let (rig, mut file) = Rig::on(0, &store);
    let mut tick = |seconds, fails| {
        rig.run(seconds, 50.0);
        store.kept().fails = fails;
        rig.keeper.tick(Some(&mut file), &rig.logger);
        rig.history.disk()
    };
    assert_eq!(tick(600, false), DiskHistory::On);
    let failed = DiskHistory::Failed("database error: disk full".to_owned());
    for _ in 0..2 {
        assert_eq!(tick(700, true), failed);
    }
    assert!(!rig.history.runs().kept_on_disk);
    assert_eq!(tick(61, false), DiskHistory::On);
    let lines: Vec<String> = rig
        .logger
        .records()
        .into_iter()
        .map(|(.., line)| line)
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("HISTORY_NOT_KEPT: ") && lines[1].contains("again"));

    let (again, mut file) = Rig::on(rig.now(), &store);
    again.bars(60);
    again.keeper.bring_back(&mut file, &again.logger);
    assert_eq!(again.bars(60), rig.bars(60));
}

/// Nothing is recorded before the file was read, but whose memory is in
/// which color; then the table shown last counts.
#[test]
fn the_recording_starts_on_top_of_the_file() {
    let rig = Rig::new(0, true);
    rig.run(3, 50.0);
    assert_eq!(rig.history.runs().runs, []);
    assert_eq!(rig.history.runs().tracked.len(), 1);
    assert_eq!(rig.bars(1), []);
    let gpu = entity::gpu_label(&GPU.into(), None);
    assert_eq!(rig.job_held(&gpu), None, "it may be in the file");
    let store = Store::default();
    let file = rig.keeper.open(Box::new(store), &rig.logger);
    assert!(file.is_some());
    rig.run(2, 50.0);
    assert_eq!(rig.history.runs().runs.len(), 1);
    assert_eq!(rig.bars(1), [(3, 1.0, 50.0)]);
    rig.run(2, 50.0);
    let held = Some(f64::from(1 << 30));
    assert_eq!(rig.job_held(&gpu), Some(vec![held, held, None]));
    assert_eq!(rig.job_held("GPU 7"), Some(vec![None; 3]));
}

/// A file that cannot be read is left alone: this run is recorded in memory,
/// and the owner learns why.
#[test]
fn a_file_that_cannot_be_read_is_left_alone() {
    let store = Store::default();
    store.kept().fails = true;
    let rig = Rig::new(0, true);
    let file = rig.keeper.open(Box::new(store.clone()), &rig.logger);
    assert!(file.is_none());
    store.kept().fails = false;
    rig.run(2_000, 50.0);
    rig.keeper.tick(None, &rig.logger);
    assert_eq!(rig.bars(60)[0], (0, 60.0, 50.0));
    let disk = rig.history.disk();
    assert_eq!(
        disk,
        DiskHistory::Failed("database error: disk full".to_owned())
    );
    assert!(rig.logger.records()[0].2.contains("disk full"));
    assert_eq!(store.kept().saves, 0);
}

/// The bars of an earlier version go into the file at once, with numbers of
/// their own, and the recording goes on beside them.
#[test]
fn the_bars_of_an_earlier_version_are_taken_over() {
    let mut bar = Bar::default();
    bar.hold(600.0, 35.0, 40.0);
    let earlier = EarlierBar {
        start_s: START + 7_200,
        step_s: 600,
        part: 0,
        bar,
    };
    let temperature = series(Metric::GpuTemperature, GPU);
    let store = Store::default();
    store.kept().earlier.series = vec![(temperature.clone(), vec![earlier])];
    let now = 86_400;
    let (rig, mut file) = Rig::on(now, &store);
    assert_eq!(store.kept().saves, 1);
    assert_eq!(store.kept().series[&1], temperature);
    rig.run(61, 80.0);
    rig.keeper.tick(Some(&mut file), &rig.logger);
    let expected = [(7_200, 600.0, 35.0), (now, 60.0, 80.0)];
    assert_eq!(rig.bars(3_600), expected);
    let (again, mut file) = Rig::on(now + 61, &store);
    again.bars(3_600);
    again.keeper.bring_back(&mut file, &again.logger);
    assert_eq!(again.bars(3_600), expected);
    assert_eq!(store.kept().last_number, 2, "the series and the job");
}

/// The keeper works on a thread of its own until the history is closed, and
/// writes the rest then. In between it brings back what a chart waits for.
#[test]
fn the_keeper_works_until_the_history_is_closed() {
    let store = Store::default();
    let (before, mut file) = Rig::on(0, &store);
    before.run(2_000, 25.0);
    before.keeper.tick(Some(&mut file), &before.logger);

    let rig = Rig::new(2_000, true);
    let Rig {
        clock,
        history,
        keeper,
        logger,
    } = rig;
    let (tell, told) = mpsc::channel();
    let (kept, reader) = (store.clone(), history.clone());
    let keeping = thread::spawn(move || {
        keeper.run(Some(Box::new(kept)), &logger, || tell.send(()).unwrap());
    });
    let window = Window {
        start_s: START,
        step_s: 1,
        count: 1,
    };
    let temperature = series(Metric::GpuTemperature, GPU);
    // The file may not be read yet.
    let first = loop {
        let bars = reader.open().bars(&temperature, &window);
        if !bars[0].is_empty() {
            break bars[0];
        }
        told.recv_timeout(std::time::Duration::from_millis(5))
            .unwrap_or_default();
    };
    assert_eq!(first.mean(), Some(25.0));
    let mut snapshot = testing::snapshot();
    let read = clock.now_boot_ns();
    put(
        &mut snapshot,
        Metric::GpuFanSpeed,
        GPU,
        "test",
        measured(40.0, read),
    );
    let _probed = history.record(&snapshot);
    history.close();
    keeping.join().unwrap();
    assert_eq!(store.kept().series.len(), 2, "the fan too");
}
