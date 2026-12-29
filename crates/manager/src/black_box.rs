//! The black box (D-177): what the machine does, handed over to be written
//! down every ten seconds, and every two while it works hard. Nobody knows
//! beforehand when it will stop.

use std::collections::BTreeMap;

use crossbeam_channel::Sender;
use dgxtop_core::clock::{NANOS_PER_SECOND, ns_to_ms};
use dgxtop_core::entity::{
    CPU, Entity, SCOPE_DEVICE, SCOPE_GPU, SCOPE_HOST, attributes, block_layer,
};
use dgxtop_core::event::figures::{Column, Kept, Moment, full_name};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::{ToF64Lossy, sum_present};
use dgxtop_core::process_table::ProcessRow;
use dgxtop_core::reading::{AdapterId, ReadGroup};
use dgxtop_core::schedule::Schedule;
use dgxtop_core::snapshot::{Entry, Snapshot};
use dgxtop_core::view::{ReaderState, ReaderStatus};

const EVERY_NS: u64 = 10 * NANOS_PER_SECOND;
const AT_WORK_NS: u64 = 2 * NANOS_PER_SECOND;
/// A mainboard's chip works for 50 ms before it answers.
const BOARD_AT_WORK_NS: u64 = 5 * NANOS_PER_SECOND;
/// Every value there is takes 40 KiB, and the board's chip its time: at rest
/// both can wait.
pub(crate) const AT_REST_NS: u64 = 60 * NANOS_PER_SECOND;
/// Beats come a little early and late.
const EARLY_NS: u64 = NANOS_PER_SECOND / 4;
/// From here on the CPU or a GPU works hard, and a jump is large.
const HARD_PERCENT: f64 = 80.0;
const LARGE_JUMP_W: f64 = 80.0;
const MOST_PROGRAMS: usize = 10;
/// Of those that rest and hold a GPU's memory all the same.
const MOST_HOLDERS: usize = 6;
/// A driver that keeps a question for so long does not answer any more.
const SILENT_NS: u64 = 15 * NANOS_PER_SECOND;
const GIB: f64 = 1_073_741_824.0;

/// What every moment has, and which of its values since the one before.
const FIGURES: [(Metric, Kept); 43] = [
    (Metric::CpuUtilizationTotal, Kept::Highest),
    (Metric::CpuPowerPackage, Kept::Highest),
    (Metric::CpuPowerPlatform, Kept::Highest),
    (Metric::CpuPowerLimit, Kept::Last),
    (Metric::CpuTemperaturePackage, Kept::Highest),
    (Metric::CpuTemperatureCluster, Kept::Highest),
    (Metric::SocTemperature, Kept::Highest),
    (Metric::CpuLoad1m, Kept::Last),
    (Metric::CpuUtilizationIowait, Kept::Highest),
    (Metric::CpuPressureSomeAvg10, Kept::Highest),
    (Metric::IoPressureSomeAvg10, Kept::Highest),
    (Metric::IoPressureFullAvg10, Kept::Highest),
    (Metric::HostPowerTotal, Kept::Highest),
    (Metric::MemoryAvailable, Kept::Lowest),
    (Metric::MemorySwapUsed, Kept::Highest),
    (Metric::MemoryPressureSomeAvg10, Kept::Highest),
    (Metric::MemoryPressureFullAvg10, Kept::Highest),
    (Metric::BoardVoltage, Kept::Lowest),
    (Metric::BoardVoltage, Kept::Highest),
    (Metric::BoardTemperature, Kept::Highest),
    (Metric::FanSpeed, Kept::Lowest),
    (Metric::DiskTemperature, Kept::Highest),
    (Metric::DiskBusy, Kept::Highest),
    (Metric::DiskReadBps, Kept::Highest),
    (Metric::DiskWriteBps, Kept::Highest),
    (Metric::DiskReadIops, Kept::Highest),
    (Metric::DiskWriteIops, Kept::Highest),
    (Metric::DiskAwait, Kept::Highest),
    (Metric::DiskQueue, Kept::Highest),
    (Metric::GpuUtilizationCompute, Kept::Highest),
    (Metric::GpuPowerDraw, Kept::Highest),
    (Metric::GpuPowerPeak, Kept::Highest),
    (Metric::GpuPowerJump, Kept::Highest),
    (Metric::GpuPowerLimit, Kept::Last),
    (Metric::GpuTemperature, Kept::Highest),
    (Metric::GpuClockGraphics, Kept::Highest),
    (Metric::GpuMemoryFbUsed, Kept::Highest),
    (Metric::GpuThrottleReasons, Kept::Last),
    (Metric::GpuPerformanceState, Kept::Last),
    (Metric::GpuPcieLinkGeneration, Kept::Lowest),
    (Metric::GpuPcieLinkWidth, Kept::Lowest),
    (Metric::GpuPcieReplays, Kept::Last),
    (Metric::GpuFanSpeed, Kept::Highest),
];
/// What is read only where somebody looks at it, and here.
const RARE: [ReadGroup; 5] = [
    ReadGroup::Board,
    ReadGroup::Kernel,
    ReadGroup::GpuCounters,
    ReadGroup::GpuRpm,
    ReadGroup::Pcie,
];

/// Collects between two moments what is read once a second.
#[derive(Debug, Default)]
pub(crate) struct BlackBox {
    /// `None` where nobody writes it down: a recording that is shown.
    out: Option<Sender<Moment>>,
    held: BTreeMap<Column, f64>,
    /// When a moment was handed over last, and one with everything.
    sent_ns: u64,
    full_ns: u64,
    asked_ns: u64,
}

impl BlackBox {
    pub(crate) fn new(out: Option<Sender<Moment>>) -> Self {
        Self {
            out,
            ..Self::default()
        }
    }

    /// Takes in what is known after a beat, and hands over a moment when it
    /// is time.
    pub(crate) fn observe(
        &mut self,
        snapshot: &Snapshot,
        schedule: &Schedule,
        readers: &[ReaderStatus],
        now_ns: u64,
        utc_ms: i64,
    ) {
        let Some(out) = &self.out else { return };
        for (metric, kept) in FIGURES {
            for entry in snapshot.values.of(metric) {
                if entry.read_ns <= self.sent_ns {
                    continue;
                }
                if let (Some(level), Some(part)) = (entry.level(now_ns), part(snapshot, entry)) {
                    let column = Column { part, metric, kept };
                    let held = self.held.entry(column).or_insert(level);
                    *held = match kept {
                        Kept::Last => level,
                        Kept::Lowest => held.min(level),
                        Kept::Highest => held.max(level),
                    };
                }
            }
        }
        let works_hard = works_hard(&self.held);
        let is_due =
            |last_ns: u64, every_ns: u64| last_ns == 0 || now_ns + EARLY_NS >= last_ns + every_ns;
        if is_due(
            self.asked_ns,
            if works_hard {
                BOARD_AT_WORK_NS
            } else {
                AT_REST_NS
            },
        ) {
            self.asked_ns = now_ns;
            for group in RARE {
                schedule.nudge(group);
            }
        }
        if self.held.is_empty()
            || !is_due(self.sent_ns, if works_hard { AT_WORK_NS } else { EVERY_NS })
        {
            return;
        }
        let mut moment = Moment {
            at_ms: utc_ms,
            boot: snapshot.host.boot.as_str().to_owned(),
            figures: std::mem::take(&mut self.held).into_iter().collect(),
            silent_since_ms: silent_ns(readers, now_ns)
                .map(|silent_ns| utc_ms - ns_to_ms(silent_ns).cast_signed()),
            ..Moment::default()
        };
        // At the first one few readers have answered yet.
        let is_first = self.sent_ns == 0;
        if !is_first && is_due(self.full_ns, if works_hard { EVERY_NS } else { AT_REST_NS }) {
            moment.everything = everything(snapshot, self.full_ns, now_ns);
            moment.programs = programs(snapshot);
            moment.gpus = places(snapshot);
            self.full_ns = now_ns;
        }
        self.sent_ns = now_ns;
        // Whoever writes it down hangs on a drive that hangs; the next one
        // tells the same and more.
        out.try_send(moment).unwrap_or_default();
    }
}

/// For how long NVIDIA's driver has kept a question of dgxtop's in the
/// kernel, from where nothing brings it back.
fn silent_ns(readers: &[ReaderStatus], now_ns: u64) -> Option<u64> {
    let mut readers = readers.iter();
    let nvml = readers.find(|reader| reader.adapter == AdapterId::Nvml)?;
    let silent_ns = now_ns.saturating_sub(nvml.last_answer_ns?);
    (nvml.state == ReaderState::Stuck && silent_ns >= SILENT_NS).then_some(silent_ns)
}

fn works_hard(held: &BTreeMap<Column, f64>) -> bool {
    held.iter().any(|(column, value)| match column.metric {
        Metric::CpuUtilizationTotal | Metric::GpuUtilizationCompute => *value >= HARD_PERCENT,
        Metric::GpuPowerJump => *value >= LARGE_JUMP_W,
        _ => false,
    })
}

/// What a value is of: `CPU`, `GPU 0`, `+12 V`. `None` for a part of what
/// another value tells whole, such as one CPU of all.
fn part(snapshot: &Snapshot, entry: &Entry) -> Option<String> {
    let series = &entry.series;
    if matches!(
        series.metric,
        Metric::CpuUtilizationTotal | Metric::CpuUtilizationIowait
    ) {
        let is_whole = series.entity.as_str() == CPU && series.scope.as_str() == SCOPE_HOST;
        return is_whole.then(|| "CPU".to_owned());
    }
    let entity = snapshot.entity(&series.entity)?;
    // Keep the work of a drive on the physical one. A partition or a mapped
    // volume can report that very same write again. Full snapshots keep all
    // layers.
    if matches!(
        series.metric,
        Metric::DiskBusy
            | Metric::DiskReadBps
            | Metric::DiskWriteBps
            | Metric::DiskReadIops
            | Metric::DiskWriteIops
            | Metric::DiskAwait
            | Metric::DiskQueue
    ) && (series.scope.as_str() != SCOPE_DEVICE
        || entity
            .attribute(attributes::BLOCK_LAYER)
            .is_some_and(|layer| layer != block_layer::DISK))
    {
        return None;
    }
    let label = label(entity);
    let scope = series.scope.as_str();
    let is_one_of_many = matches!(
        series.metric,
        Metric::CpuTemperatureCluster | Metric::GpuFanSpeed
    );
    Some(if is_one_of_many && scope != SCOPE_GPU {
        format!("{label} {scope}")
    } else {
        label
    })
}

fn label(entity: &Entity) -> String {
    use dgxtop_core::entity::EntityKind::{Gpu, Host, SystemMemory};
    match entity.kind {
        Gpu => entity.gpu_label(),
        Host => "machine".to_owned(),
        SystemMemory => "RAM".to_owned(),
        _ => entity.name.clone(),
    }
}

/// Every value that was read after `since_ns`.
fn everything(snapshot: &Snapshot, since_ns: u64, now_ns: u64) -> BTreeMap<String, f64> {
    let entries = snapshot.values.iter();
    let new = entries.filter(|entry| entry.read_ns > since_ns);
    let named = new.filter_map(|entry| {
        let series = &entry.series;
        let entity = snapshot.entity(&series.entity);
        let name = entity.map_or_else(|| series.entity.to_string(), label);
        let name = full_name(&name, series.metric.id(), series.scope.as_str());
        let level = entry.level(now_ns)?;
        Some((name, (level * 1e3).round() / 1e3))
    });
    named.collect()
}

/// `0000:01:00`, as the kernel writes the place of a GPU, with its label.
fn places(snapshot: &Snapshot) -> BTreeMap<String, String> {
    let entities = snapshot.entities.values();
    let places = entities.filter_map(|entity| {
        let place = entity.attribute(attributes::PCI_BUS_ID)?;
        let (domain, rest) = place.split_once(':')?;
        let (device, _function) = rest.rsplit_once('.')?;
        let domain = u32::from_str_radix(domain, 16).ok()?;
        let place = format!("{domain:04x}:{}", device.to_ascii_lowercase());
        Some((place, entity.gpu_label()))
    });
    places.collect()
}

/// The programs that work most, those on a GPU first, then those that hold
/// most of a GPU's memory without work.
fn programs(snapshot: &Snapshot) -> Vec<String> {
    let on_gpus = |row: &ProcessRow| {
        let shares = row.gpus.iter().map(|gpu| gpu.utilization_percent);
        sum_present(shares).unwrap_or(0.0)
    };
    let mut rows: Vec<&ProcessRow> = snapshot.processes.rows.iter().collect();
    rows.sort_by(|left, right| {
        let work = |row: &ProcessRow| on_gpus(row) + row.cpu_percent.unwrap_or(0.0);
        work(right).total_cmp(&work(left))
    });
    let mut resting = rows.split_off(rows.len().min(MOST_PROGRAMS));
    let held = |row: &ProcessRow| {
        let gpus = row.gpus.iter().filter_map(|gpu| gpu.memory_bytes);
        gpus.sum::<u64>()
    };
    resting.retain(|row| held(row) > 0);
    resting.sort_by_key(|row| std::cmp::Reverse(held(row)));
    resting.truncate(MOST_HOLDERS);
    let rows = rows.into_iter().chain(resting);
    rows.map(|row| program(snapshot, row)).collect()
}

fn program(snapshot: &Snapshot, row: &ProcessRow) -> String {
    let gib = |bytes: u64| format!("{:.1} GiB", bytes.to_f64_lossy() / GIB);
    let percent = |percent: f64| format!("{percent:.0} %");
    let cpu = row.cpu_percent.map(|it| format!("CPU {}", percent(it)));
    let ram = row.rss_bytes.map(|bytes| format!("RAM {}", gib(bytes)));
    let gpus = row.gpus.iter().map(|link| {
        let gpu = snapshot.entity(&link.gpu).map(Entity::gpu_label);
        let used = [
            link.utilization_percent.map(percent),
            link.memory_bytes.map(gib),
        ];
        let told = gpu.into_iter().chain(used.into_iter().flatten());
        told.collect::<Vec<_>>().join(" ")
    });
    let name = format!("{} {}", row.name, row.key.pid);
    let told = std::iter::once(name).chain(cpu).chain(ram).chain(gpus);
    told.collect::<Vec<_>>().join(" · ")
}

/// The time of day of `utc_ns`, in milliseconds since 1970.
pub(crate) fn unix_ms(utc_ns: i128) -> i64 {
    let since = u64::try_from(utc_ns).unwrap_or(0);
    ns_to_ms(since).cast_signed()
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::{Receiver, unbounded};
    use dgxtop_core::clock::Grid;
    use dgxtop_core::entity::EntityKind;
    use dgxtop_core::schedule::Wanted;
    use dgxtop_core::testing::{add, gpu_process, measured, put, snapshot};

    use super::*;

    const S: u64 = NANOS_PER_SECOND;
    const GPU: &str = "gpu:GPU-a";

    struct Bench {
        black_box: BlackBox,
        moments: Receiver<Moment>,
        schedule: Schedule,
        snapshot: Snapshot,
        readers: Vec<ReaderStatus>,
    }

    fn bench() -> Bench {
        let (out, moments) = unbounded();
        let mut snapshot = snapshot();
        add(&mut snapshot, Entity::new(CPU, EntityKind::Host, "CPU"));
        let gpu = Entity::new(GPU, EntityKind::Gpu, "RTX");
        let gpu = gpu.with(attributes::NVML_INDEX, "0");
        let gpu = gpu.with(attributes::PCI_BUS_ID, "00000000:0A:00.0");
        add(&mut snapshot, gpu);
        let wanted = Wanted {
            interval_ms: 1_000,
            gpus: true,
            gpu_details: false,
            system_details: false,
            processes: Vec::new(),
        };
        Bench {
            black_box: BlackBox::new(Some(out)),
            moments,
            schedule: Schedule::new(wanted, Grid::default()),
            snapshot,
            readers: Vec::new(),
        }
    }

    impl Bench {
        fn beat(&mut self, second: u64, cpu: f64, watts: f64) {
            let now_ns = second * S;
            let snapshot = &mut self.snapshot;
            let busy = Metric::CpuUtilizationTotal;
            put(snapshot, busy, CPU, SCOPE_HOST, measured(cpu, now_ns));
            put(snapshot, busy, CPU, "cpu:7", measured(100.0, now_ns));
            let peak = Metric::GpuPowerPeak;
            put(snapshot, peak, GPU, SCOPE_GPU, measured(watts, now_ns));
            let at_ms = i64::try_from(second * 1_000).unwrap();
            let (snapshot, schedule) = (&self.snapshot, &self.schedule);
            self.black_box
                .observe(snapshot, schedule, &self.readers, now_ns, at_ms);
        }
    }

    #[test]
    fn a_moment_has_the_highest_of_its_ten_seconds() {
        let mut bench = bench();
        for second in 1..=21 {
            bench.beat(second, 10.0, if second == 5 { 250.0 } else { 90.0 });
        }
        let moments: Vec<Moment> = bench.moments.try_iter().collect();
        let at: Vec<i64> = moments.iter().map(|moment| moment.at_ms).collect();
        assert_eq!(at, [1_000, 11_000, 21_000]);
        let peak = |moment: &Moment| moment.highest(Metric::GpuPowerPeak);
        assert_eq!(peak(&moments[1]), Some(250.0));
        assert_eq!(peak(&moments[2]), Some(90.0), "of its own time alone");
        assert_eq!(moments[0].highest(Metric::CpuUtilizationTotal), Some(10.0));
        assert!(moments[0].everything.is_empty(), "not all answered yet");
        assert!(moments[1].everything.len() >= 3, "each CPU is in there");
        assert_eq!(moments[1].gpus["0000:0a:00"], "GPU 0");
        assert!(bench.schedule.look(0).nudged.contains(&ReadGroup::Board));
    }

    /// The partition of a drive does no work of its own; the full reading
    /// has it all the same.
    #[test]
    fn a_drive_works_once_whatever_lies_on_it() {
        let mut bench = bench();
        for (id, name, layer) in [
            ("disk:a", "nvme0n1", block_layer::DISK),
            ("disk:b", "nvme0n1p3", block_layer::PARTITION),
        ] {
            let drive = Entity::new(id, EntityKind::BlockDevice, name);
            let drive = drive.with(attributes::BLOCK_LAYER, layer);
            add(&mut bench.snapshot, drive);
            for metric in [Metric::DiskBusy, Metric::DiskReadBps] {
                let reading = measured(80.0, S);
                put(&mut bench.snapshot, metric, id, SCOPE_DEVICE, reading);
            }
        }
        bench.beat(1, 10.0, 90.0);
        let moment = bench.moments.try_iter().last().unwrap();
        for metric in [Metric::DiskBusy, Metric::DiskReadBps] {
            let columns = moment.figures.iter().map(|(column, _)| column);
            let parts = columns.filter(|column| column.metric == metric);
            let parts: Vec<&str> = parts.map(|column| column.part.as_str()).collect();
            assert_eq!(parts, ["nvme0n1"], "{metric:?}");
        }
        bench.beat(11, 10.0, 90.0);
        let moment = bench.moments.try_iter().last().unwrap();
        let full = moment.everything.iter();
        assert_eq!(full.filter(|(name, _)| name.contains("p3")).count(), 2);
    }

    #[test]
    fn hard_work_is_written_down_more_often() {
        let mut bench = bench();
        for second in 1..=9 {
            bench.beat(second, 97.0, 300.0);
        }
        let moments: Vec<Moment> = bench.moments.try_iter().collect();
        assert_eq!(moments.len(), 5);
        let full = moments
            .iter()
            .filter(|moment| !moment.everything.is_empty());
        assert_eq!(full.count(), 1);
    }

    #[test]
    fn the_programs_on_a_gpu_say_what_they_hold() {
        let mut bench = bench();
        let row = gpu_process(42, "python3", &[(GPU, Some(1 << 30))]);
        bench.snapshot.processes.rows = vec![row];
        let told = programs(&bench.snapshot);
        assert!(told[0].starts_with("python3 42"), "{told:?}");
        assert!(
            told[0].contains("GPU 0") && told[0].ends_with("1.0 GiB"),
            "{told:?}"
        );
    }

    #[test]
    fn one_that_rests_and_holds_a_gpus_memory_is_named_too() {
        let mut bench = bench();
        let busy = (1..=12).map(|pid| {
            let mut row = gpu_process(pid, "busy", &[]);
            row.cpu_percent = Some(50.0);
            row
        });
        bench.snapshot.processes.rows = busy.collect();
        let model = gpu_process(99, "model", &[(GPU, Some(12 << 30))]);
        bench.snapshot.processes.rows.push(model);
        let told = programs(&bench.snapshot);
        assert_eq!(told.len(), MOST_PROGRAMS + 1);
        assert!(told[MOST_PROGRAMS].starts_with("model 99"), "{told:?}");
    }

    /// One that only starts again, or is late once, does not hang.
    #[test]
    fn a_driver_that_keeps_a_question_is_silent_since_its_last_answer() {
        let mut bench = bench();
        let nvml = |state| ReaderStatus {
            state,
            last_answer_ns: Some(100 * S),
            ..ReaderStatus::starting(AdapterId::Nvml)
        };
        let mut silent_since = |second, state| {
            bench.readers = vec![nvml(state)];
            bench.beat(second, 10.0, 90.0);
            bench.moments.try_iter().last().unwrap().silent_since_ms
        };
        assert_eq!(silent_since(110, ReaderState::Stuck), None);
        assert_eq!(silent_since(130, ReaderState::Restarting), None);
        assert_eq!(silent_since(150, ReaderState::Stuck), Some(100_000));
    }

    #[test]
    fn a_recording_that_is_shown_is_not_this_machine() {
        let mut bench = bench();
        bench.black_box = BlackBox::new(None);
        bench.beat(1, 97.0, 300.0);
        assert_eq!(bench.schedule.look(0).nudged, []);
    }
}
