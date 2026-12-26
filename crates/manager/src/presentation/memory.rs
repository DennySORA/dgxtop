//! The Memory panel: RAM and swap, what moves in and out of swap, the stall
//! pressure and the OOM kills (D-135); and where GPUs allocate from the RAM,
//! what they hold of it, process by process (D-64).
//!
//! The memory of a GPU's own is never counted here.

use std::collections::BTreeSet;

use dgxtop_core::entity::MEMORY;
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::pressure::PressureResource;
use dgxtop_core::process_model::{ProcessHistoryModel, TrackedProcess};
use dgxtop_core::view::{MemoryView, MetricCell, ProcessShare, ProcessTrend};

use super::cells::{Cells, worked_out};
use super::gpus::unified_gpus;
use super::pressure::pressure_view;
use super::processes::display_name;

pub(crate) fn memory_view(
    cells: &Cells<'_>,
    processes: &ProcessHistoryModel,
    width: usize,
) -> MemoryView {
    let cell = |metric| cells.cell(metric, MEMORY);
    let unified = unified_gpus(cells.snapshot);
    let tracked = &processes.tracked;
    let trend_of = |process: &TrackedProcess| {
        let trend = cells.trends.process_memory(&process.key, &unified, width);
        let holds_some = trend.steps.iter().any(Option::is_some);
        holds_some.then_some(ProcessTrend {
            slot: process.slot,
            trend,
        })
    };
    MemoryView {
        total: cell(Metric::MemoryTotal),
        available: cell(Metric::MemoryAvailable),
        used: cell(Metric::MemoryUsed),
        buffers: cell(Metric::MemoryBuffers),
        cached: cell(Metric::MemoryCached),
        swap_total: cell(Metric::MemorySwapTotal),
        swap_used: cell(Metric::MemorySwapUsed),
        swap_in: cell(Metric::MemorySwapInBps),
        swap_out: cell(Metric::MemorySwapOutBps),
        pressure: pressure_view(cells, PressureResource::Memory, MEMORY),
        oom_kills: cell(Metric::MemoryOomKills),
        gpu_resident: held_by_gpus(cells, &unified),
        used_trend: cells.trend(Metric::MemoryUsed, MEMORY, width),
        gpu_resident_trend: cells.trends.gpu_memory(&unified, width),
        gpu_processes: tracked
            .iter()
            .filter_map(|process| share_of(process, &unified))
            .collect(),
        gpu_other_bytes: processes.other_bytes_on(|gpu| unified.contains(gpu)),
        gpu_process_trends: tracked.iter().filter_map(trend_of).collect(),
    }
}

/// What the GPUs hold of the RAM together; `None` where none shares it. A
/// GPU without a value leaves the sum unknown, never a part of it.
fn held_by_gpus(cells: &Cells<'_>, unified: &BTreeSet<EntityId>) -> Option<MetricCell> {
    let metric = Metric::GpuMemoryProcessAllocated;
    let held = unified.iter().map(|gpu| cells.cell(metric, gpu.as_str()));
    let held: Vec<MetricCell> = held.collect();
    let parts: Vec<&MetricCell> = held.iter().collect();
    let sum = || {
        let bytes = held.iter().map(|cell| cell.value?.whole());
        bytes.sum::<Option<u64>>().map(Scalar::Whole)
    };
    (!parts.is_empty()).then(|| worked_out(Unit::Bytes, &parts, sum))
}

/// What a process with a color holds of the RAM now.
fn share_of(process: &TrackedProcess, unified: &BTreeSet<EntityId>) -> Option<ProcessShare> {
    let bytes = process.bytes_on(|gpu| unified.contains(gpu));
    (bytes > 0).then(|| ProcessShare {
        slot: process.slot,
        name: display_name(&process.name),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{Entity, EntityKind, SCOPE_GPU, SCOPE_SYSTEM, attributes};
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::Snapshot;
    use dgxtop_core::testing::{
        add, counted, gpu_process, measured, missing, process_table, put, snapshot,
        test_process_key,
    };
    use dgxtop_core::view::CellState;
    use dgxtop_state::Trends;

    use crate::presentation::testkit::a_second_of;

    use super::*;

    const UNIFIED: &str = "gpu:GPU-a";
    const TWIN: &str = "gpu:GPU-b";
    const DISCRETE: &str = "gpu:GPU-c";

    fn host(gpus: &[(&str, &str)]) -> Snapshot {
        let mut snapshot = snapshot();
        for (gpu, model) in gpus {
            let gpu = Entity::new(*gpu, EntityKind::Gpu, "GPU");
            add(&mut snapshot, gpu.with(attributes::MEMORY_MODEL, *model));
        }
        snapshot
    }

    fn holds(snapshot: &mut Snapshot, gpu: &str, bytes: u64) {
        let metric = Metric::GpuMemoryProcessAllocated;
        put(snapshot, metric, gpu, SCOPE_GPU, counted(bytes, 1));
    }

    fn view(snapshot: &Snapshot, trends: &Trends, processes: &ProcessHistoryModel) -> MemoryView {
        let cells = Cells {
            snapshot,
            trends,
            now_ns: 2,
        };
        memory_view(&cells, processes, 30)
    }

    /// Only a GPU without memory of its own takes RAM.
    #[test]
    fn unified_gpus_tell_the_ram_their_processes_hold() {
        let mut snapshot = host(&[
            (UNIFIED, "unified"),
            (TWIN, "unified"),
            (DISCRETE, "dedicated"),
        ]);
        let resident = |snapshot: &Snapshot| {
            view(
                snapshot,
                &Trends::default(),
                &ProcessHistoryModel::default(),
            )
            .gpu_resident
        };
        for (gpu, gib) in [(UNIFIED, 6), (TWIN, 4), (DISCRETE, 30)] {
            holds(&mut snapshot, gpu, gib << 30);
        }
        let held = resident(&snapshot).unwrap();
        assert_eq!(held.value, Some(Scalar::Whole(10 << 30)));

        let metric = Metric::GpuMemoryProcessAllocated;
        let unknown = missing(Missing::NoProcessMemoryVisible, 1);
        put(&mut snapshot, metric, TWIN, SCOPE_GPU, unknown);
        let held = resident(&snapshot).unwrap();
        assert_eq!((held.value, held.state), (None, CellState::Unavailable));

        assert_eq!(resident(&host(&[(DISCRETE, "dedicated")])), None);
    }

    /// The bar and the chart part the RAM the GPUs hold by the processes
    /// with a color (D-64), and tell the rest of the same list (D-142).
    #[test]
    fn the_ram_gpus_hold_is_parted_by_process() {
        let mut snapshot = host(&[(UNIFIED, "unified"), (DISCRETE, "dedicated")]);
        put(
            &mut snapshot,
            Metric::MemoryUsed,
            MEMORY,
            SCOPE_SYSTEM,
            measured(8.0, 1),
        );
        holds(&mut snapshot, UNIFIED, 6);
        holds(&mut snapshot, DISCRETE, 1);
        let rows = vec![
            gpu_process(1, "train", &[(UNIFIED, Some(5))]),
            gpu_process(2, "render", &[(DISCRETE, Some(1))]),
        ];
        snapshot.processes = process_table(1, rows);
        let trends = a_second_of(&snapshot);

        let tracked = |slot, pid: i32, name: &str, gpu: &str, bytes| TrackedProcess {
            slot,
            key: test_process_key(pid.into()),
            pid,
            name: name.to_owned(),
            current: vec![(gpu.into(), bytes)],
        };
        let mut processes = ProcessHistoryModel {
            tracked: vec![
                tracked(2, 1, "train", UNIFIED, 5),
                tracked(3, 2, "render", DISCRETE, 1),
            ],
            other_gpu_bytes: vec![(UNIFIED.into(), 1), (DISCRETE.into(), 9)],
            ..ProcessHistoryModel::default()
        };
        let memory = view(&snapshot, &trends, &processes);
        let train = ProcessShare {
            slot: 2,
            name: "train".to_owned(),
            bytes: 5,
        };
        assert_eq!(memory.gpu_processes, [train]);
        assert_eq!(memory.gpu_other_bytes, Some(1));
        assert_eq!(memory.used_trend.steps, [Some(8.0); 4]);
        assert_eq!(memory.gpu_resident_trend.steps, [Some(6.0); 4]);
        let parts = memory.gpu_process_trends;
        assert_eq!(parts.len(), 1);
        assert_eq!(
            (parts[0].slot, &parts[0].trend.steps[..]),
            (2, &[Some(5.0); 4][..])
        );

        processes.other_gpu_bytes = vec![(DISCRETE.into(), 9)];
        assert_eq!(view(&snapshot, &trends, &processes).gpu_other_bytes, None);
    }

    /// No swap is a figure; a figure that could not be read is none.
    #[test]
    fn a_zero_is_told_apart_from_a_missing_figure() {
        let mut snapshot = snapshot();
        put(
            &mut snapshot,
            Metric::MemorySwapTotal,
            MEMORY,
            SCOPE_SYSTEM,
            counted(0, 1),
        );
        let failed = missing(Missing::TimedOut, 1);
        put(
            &mut snapshot,
            Metric::MemoryCached,
            MEMORY,
            SCOPE_SYSTEM,
            failed,
        );
        let memory = view(
            &snapshot,
            &Trends::default(),
            &ProcessHistoryModel::default(),
        );
        assert_eq!(memory.swap_total.value_f64(), Some(0.0));
        assert_eq!(memory.cached.state, CellState::ReadFailed);
        assert_eq!(memory.used.state, CellState::Unavailable);
    }
}
