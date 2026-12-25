//! The short trends (D-79, D-99): the latest points of the series the views
//! draw, one point for each new reading. A reading without a value is a gap.
//!
//! Beside each point of the RAM in use stands what each GPU's processes
//! hold and what each process of the table holds on each GPU (D-64), so the
//! memory chart draws the RAM unified GPUs take, and each process's part of
//! it, on its own time axis. Which GPUs share the RAM is a fact of the
//! catalog, so the reader names them.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use dgxtop_core::clock::ms_to_ns;
use dgxtop_core::entity::SCOPE_HOST;
use dgxtop_core::identity::{EntityId, ProcessKey, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::ReadGroup;
use dgxtop_core::snapshot::{Entry, Snapshot};
use dgxtop_core::view::Trend;

/// Points kept of a series: 4 minutes at one a second.
pub const TREND_POINTS: usize = 240;
/// Uses of a GPU by a process kept beside the RAM; of more the largest.
const MAX_PROCESS_SERIES: usize = 256;

/// The series kept: those the Overview and the System view draw.
const DRAWN: [Metric; 22] = [
    Metric::CpuUtilizationTotal,
    Metric::MemoryUsed,
    Metric::DiskReadBps,
    Metric::DiskWriteBps,
    Metric::NetRxBps,
    Metric::NetTxBps,
    Metric::GpuUtilizationCompute,
    Metric::GpuTemperature,
    Metric::GpuPowerDraw,
    Metric::GpuMemoryFbUsed,
    Metric::GpuMemoryProcessAllocated,
    Metric::MemoryPrograms,
    Metric::MemoryDevices,
    Metric::MemoryShared,
    Metric::MemoryKernel,
    Metric::MemoryFiles,
    Metric::MemoryFree,
    Metric::CpuTemperaturePackage,
    Metric::CpuTemperatureCluster,
    Metric::SocTemperature,
    Metric::DiskTemperature,
    SLOW,
];
/// Read more seldom than the other temperatures it stands beside, so it has
/// a point whenever they do: the value that is still current.
const SLOW: Metric = Metric::BoardTemperature;

type Points = VecDeque<Option<f64>>;

#[derive(Debug, Default)]
struct Line {
    points: Points,
    /// Reading of the newest point, or when a slow series got it.
    read_ns: u64,
    /// Beat the series was last seen in.
    seen: u64,
}

/// The latest points of every drawn series.
#[derive(Debug, Default)]
pub struct Trends {
    lines: BTreeMap<Series, Line>,
    /// Beside the RAM in use, point for point: what the processes of each
    /// GPU hold,
    gpus: BTreeMap<EntityId, Points>,
    /// and what each process holds on each GPU; a gap while it holds
    /// nothing.
    processes: BTreeMap<(ProcessKey, EntityId), Points>,
    beat: u64,
}

impl Trends {
    /// The latest `width` points of `series`, oldest first.
    #[must_use]
    pub fn trend(&self, series: &Series, width: usize) -> Trend {
        let points = self.lines.get(series).map(|line| &line.points);
        latest(points.as_slice(), width, |column| column[0])
    }

    /// What the processes of `gpus` hold together, beside the RAM in use. A
    /// GPU without a value makes a gap, never a part of the sum.
    #[must_use]
    pub fn gpu_memory(&self, gpus: &BTreeSet<EntityId>, width: usize) -> Trend {
        let held: Option<Vec<&Points>> = gpus.iter().map(|gpu| self.gpus.get(gpu)).collect();
        latest(&held.unwrap_or_default(), width, |column| {
            column.iter().copied().sum()
        })
    }

    /// What `process` holds on `gpus`, beside the RAM in use, from the first
    /// point it holds something on.
    #[must_use]
    pub fn process_memory(
        &self,
        process: &ProcessKey,
        gpus: &BTreeSet<EntityId>,
        width: usize,
    ) -> Trend {
        let held = self.processes.iter();
        let held = held.filter(|((key, gpu), _)| key == process && gpus.contains(gpu));
        let held: Vec<&Points> = held.map(|(_, points)| points).collect();
        latest(&held, width, |column| {
            column
                .iter()
                .flatten()
                .copied()
                .reduce(|sum, more| sum + more)
        })
    }

    /// Takes the readings of `snapshot` that are new at `now_ns`.
    pub fn record(&mut self, snapshot: &Snapshot, now_ns: u64) {
        self.beat += 1;
        let mut is_ram_new = false;
        for metric in DRAWN {
            for entry in snapshot.values.of(metric) {
                let of_a_core = metric == Metric::CpuUtilizationTotal
                    && entry.series.scope.as_str() != SCOPE_HOST;
                let point = if metric == SLOW {
                    (now_ns, entry.level(now_ns))
                } else {
                    (entry.read_ns, level(entry))
                };
                if !of_a_core && self.draw(&entry.series, point, snapshot.interval_ms) {
                    is_ram_new |= metric == Metric::MemoryUsed;
                }
            }
        }
        let beat = self.beat;
        self.lines.retain(|_, line| line.seen == beat);
        if is_ram_new {
            self.draw_beside(snapshot);
        }
    }

    /// Whether `value`, read at `read_ns`, is a new point of `series`.
    fn draw(
        &mut self,
        series: &Series,
        (read_ns, value): (u64, Option<f64>),
        interval_ms: u32,
    ) -> bool {
        if !self.lines.contains_key(series) {
            self.lines.insert(series.clone(), Line::default());
        }
        let Some(line) = self.lines.get_mut(series) else {
            return false;
        };
        line.seen = self.beat;
        let is_new = if series.metric == SLOW {
            // Beats come a little early or late.
            let period = ReadGroup::Sensors.period_ms(interval_ms) - interval_ms / 2;
            read_ns.saturating_sub(line.read_ns) >= ms_to_ns(u64::from(period))
        } else {
            read_ns != line.read_ns
        };
        if is_new {
            line.read_ns = read_ns;
            push(&mut line.points, value);
        }
        is_new
    }

    fn draw_beside(&mut self, snapshot: &Snapshot) {
        let allocated = snapshot.values.of(Metric::GpuMemoryProcessAllocated);
        self.gpus
            .retain(|gpu, _| allocated.iter().any(|entry| entry.series.entity == *gpu));
        for entry in allocated {
            let points = self.gpus.entry(entry.series.entity.clone()).or_default();
            push(points, level(entry));
        }

        let mut held = holdings(snapshot);
        for (key, points) in &mut self.processes {
            push(points, held.remove(key).map(ToF64Lossy::to_f64_lossy));
        }
        self.processes
            .retain(|_, points| points.iter().any(Option::is_some));
        let mut newcomers: Vec<_> = held.into_iter().collect();
        newcomers.sort_by_key(|(_, bytes)| Reverse(*bytes));
        let room = MAX_PROCESS_SERIES.saturating_sub(self.processes.len());
        for (key, bytes) in newcomers.into_iter().take(room) {
            self.processes
                .insert(key, Points::from([Some(bytes.to_f64_lossy())]));
        }
    }
}

/// What each process holds on each GPU, where it holds something.
fn holdings(snapshot: &Snapshot) -> BTreeMap<(ProcessKey, EntityId), u64> {
    let mut held = BTreeMap::new();
    for row in &snapshot.processes.rows {
        for link in &row.gpus {
            if let Some(bytes) = link.memory_bytes.filter(|bytes| *bytes > 0) {
                held.insert((row.key.clone(), link.gpu.clone()), bytes);
            }
        }
    }
    held
}

fn level(entry: &Entry) -> Option<f64> {
    entry.answer.ok().map(Scalar::to_f64_lossy)
}

fn push(points: &mut Points, value: Option<f64>) {
    if points.len() == TREND_POINTS {
        points.pop_front();
    }
    points.push_back(value);
}

/// The latest `width` points of `lines`, which all end now: at each moment
/// what `combine` makes of their points, a gap for a line that had not
/// begun.
fn latest(
    lines: &[&Points],
    width: usize,
    combine: impl Fn(&[Option<f64>]) -> Option<f64>,
) -> Trend {
    let longest = lines.iter().map(|points| points.len()).max().unwrap_or(0);
    let mut column = vec![None; lines.len()];
    let points = (0..longest.min(width))
        .rev()
        .map(|age| {
            for (value, points) in column.iter_mut().zip(lines) {
                let place = points.len().checked_sub(age + 1);
                *value = place.and_then(|place| points.get(place).copied().flatten());
            }
            combine(&column)
        })
        .collect();
    Trend { points }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::entity::{CPU, MEMORY, SCOPE_GPU, SCOPE_SYSTEM};
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::Value;
    use dgxtop_core::testing::{
        counted, gpu_process, measured, missing, process_table, put, snapshot, test_process_key,
    };

    const A: &str = "gpu:GPU-a";
    const B: &str = "gpu:GPU-b";

    fn both() -> BTreeSet<EntityId> {
        BTreeSet::from([A.into(), B.into()])
    }

    /// One beat: the RAM in use, what each GPU's processes hold and the
    /// table.
    fn beat(trends: &mut Trends, at: u64, a: Option<u64>, held: &[(&str, Option<u64>)]) {
        let mut snapshot = snapshot();
        put(
            &mut snapshot,
            Metric::MemoryUsed,
            MEMORY,
            SCOPE_SYSTEM,
            counted(at, at),
        );
        let allocated = a.map_or_else(|| missing(Missing::Failed, at), |a| counted(a, at));
        let metric = Metric::GpuMemoryProcessAllocated;
        put(&mut snapshot, metric, A, SCOPE_GPU, allocated);
        put(&mut snapshot, metric, B, SCOPE_GPU, counted(1, at));
        snapshot.processes = process_table(at, vec![gpu_process(5, "train", held)]);
        trends.record(&snapshot, at);
    }

    #[test]
    fn a_point_is_one_new_reading() {
        let mut trends = Trends::default();
        let mut snapshot = snapshot();
        let metric = Metric::CpuUtilizationTotal;
        put(&mut snapshot, metric, CPU, SCOPE_HOST, measured(10.0, 1));
        put(
            &mut snapshot,
            metric,
            "cpu.core.0",
            "core:0",
            measured(90.0, 1),
        );
        trends.record(&snapshot, 3);
        trends.record(&snapshot, 3);
        put(
            &mut snapshot,
            metric,
            CPU,
            SCOPE_HOST,
            missing(Missing::Failed, 2),
        );
        trends.record(&snapshot, 3);
        put(&mut snapshot, metric, CPU, SCOPE_HOST, measured(30.0, 3));
        trends.record(&snapshot, 3);
        let series = Series::new(metric, CPU, SCOPE_HOST);
        let drawn = trends.trend(&series, 10).points;
        assert_eq!(drawn, [Some(10.0), None, Some(30.0)]);
        assert_eq!(trends.trend(&series, 2).points, [None, Some(30.0)]);
        let core = Series::new(metric, "cpu.core.0", "core:0");
        assert_eq!(trends.trend(&core, 10).points, []);
        snapshot.values.retain(|_| false);
        trends.record(&snapshot, 3);
        assert_eq!(trends.trend(&series, 10).points, [], "it is gone");
    }

    /// The board is read every five seconds, and only while its view shows:
    /// its line has a point a second, the value that still holds.
    #[test]
    fn a_slow_series_keeps_time_with_the_others() {
        const SECOND: u64 = 1_000_000_000;
        let mut trends = Trends::default();
        let mut snapshot = snapshot();
        let chipset = "sensor:chipset";
        put(
            &mut snapshot,
            SLOW,
            chipset,
            SCOPE_SYSTEM,
            Value {
                stale_ns: 3 * SECOND + 1,
                ..measured(45.0, SECOND)
            },
        );
        for tenth in 0..40 {
            snapshot.interval_ms = 100;
            trends.record(&snapshot, SECOND + tenth * SECOND / 10);
        }
        let series = Series::new(SLOW, chipset, SCOPE_SYSTEM);
        let points = trends.trend(&series, 9).points;
        assert_eq!(points, [Some(45.0), Some(45.0), Some(45.0), None]);
    }

    #[test]
    fn a_series_keeps_its_latest_points() {
        let mut trends = Trends::default();
        for at in 1..=TREND_POINTS as u64 + 5 {
            beat(&mut trends, at, Some(1), &[]);
        }
        let series = Series::new(Metric::MemoryUsed, MEMORY, SCOPE_SYSTEM);
        let points = trends.trend(&series, usize::MAX).points;
        assert_eq!(points.len(), TREND_POINTS);
        assert_eq!((points[0], points[239]), (Some(6.0), Some(245.0)));
    }

    #[test]
    fn a_sum_over_the_gpus_is_whole_or_a_gap() {
        let mut trends = Trends::default();
        beat(&mut trends, 1, Some(10), &[]);
        beat(&mut trends, 2, None, &[]);
        beat(&mut trends, 3, Some(30), &[]);
        let sum = trends.gpu_memory(&both(), 9).points;
        assert_eq!(sum, [Some(11.0), None, Some(31.0)]);
        let mut with_unknown = both();
        with_unknown.insert("gpu:GPU-c".into());
        assert_eq!(trends.gpu_memory(&with_unknown, 9).points, []);
        assert_eq!(trends.gpu_memory(&BTreeSet::new(), 9).points, []);
    }

    #[test]
    fn a_process_has_its_part_while_it_holds_something() {
        let mut trends = Trends::default();
        let process = test_process_key(5);
        beat(&mut trends, 1, Some(0), &[]);
        beat(&mut trends, 2, Some(0), &[(A, Some(4))]);
        beat(&mut trends, 3, Some(0), &[(A, Some(4)), (B, Some(2))]);
        beat(&mut trends, 4, Some(0), &[(A, None), (B, Some(0))]);
        let held = |trends: &Trends| trends.process_memory(&process, &both(), 9).points;
        assert_eq!(held(&trends), [Some(4.0), Some(6.0), None]);
        for at in 0..TREND_POINTS as u64 {
            beat(&mut trends, 10 + at, Some(0), &[]);
        }
        assert_eq!(held(&trends), [], "only gaps are left of it");
    }
}
