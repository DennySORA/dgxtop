//! The processes on a GPU, out of the driver's two lists and its samples.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use dgxtop_core::identity::Pid;
use dgxtop_core::process_table::GpuUsageKind;
use dgxtop_core::reading::{GpuProcess, Missing};

/// More than one GPU serves; the ones with the lowest numbers are kept.
const MAX_PROCESSES: usize = 1_024;

/// A process as a list has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Listed {
    pub(super) pid: u32,
    /// `None` where the driver does not tell.
    pub(super) memory_bytes: Option<u64>,
}

/// What the driver saw one process do in a moment that ended `at_us`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sampled {
    pub(super) pid: u32,
    /// On the driver's own clock.
    pub(super) at_us: u64,
    pub(super) cores_percent: u32,
    pub(super) encoder_percent: u32,
    pub(super) decoder_percent: u32,
}

/// The processes of both lists, each once: one that computes and draws is in
/// both, with the same memory.
pub(super) fn merged(compute: &[Listed], graphics: &[Listed]) -> Vec<GpuProcess> {
    let compute = compute.iter().map(|it| (it, GpuUsageKind::Compute));
    let graphics = graphics.iter().map(|it| (it, GpuUsageKind::Graphics));
    let mut processes: BTreeMap<Pid, GpuProcess> = BTreeMap::new();
    for (listed, usage) in compute.chain(graphics) {
        // One of another PID namespace has no number here.
        let Ok(pid) = Pid::new(listed.pid.into()) else {
            continue;
        };
        match processes.entry(pid) {
            Entry::Vacant(entry) => {
                entry.insert(GpuProcess {
                    pid,
                    usage,
                    memory_bytes: listed.memory_bytes,
                    utilization_percent: None,
                    encoder_percent: None,
                    decoder_percent: None,
                });
            }
            Entry::Occupied(mut entry) => {
                let process = entry.get_mut();
                process.memory_bytes = process.memory_bytes.max(listed.memory_bytes);
                if process.usage != usage {
                    process.usage = GpuUsageKind::ComputeAndGraphics;
                }
            }
        }
    }
    processes.into_values().take(MAX_PROCESSES).collect()
}

/// Gives each process its newest sample, whole. One without a sample did
/// nothing the driver saw.
pub(super) fn take_samples(processes: &mut [GpuProcess], samples: &[Sampled]) {
    for process in processes {
        let own = samples
            .iter()
            .filter(|sample| Pid::new(sample.pid.into()) == Ok(process.pid));
        if let Some(newest) = own.max_by_key(|sample| sample.at_us) {
            process.utilization_percent = share(newest.cores_percent);
            process.encoder_percent = share(newest.encoder_percent);
            process.decoder_percent = share(newest.decoder_percent);
        }
    }
}

/// The driver sometimes tells more than all of it, which is no share.
fn share(percent: u32) -> Option<f64> {
    (percent <= 100).then(|| percent.into())
}

/// What the processes hold together, by the figures the driver gives.
pub(super) fn memory_held(listed: usize, processes: &[GpuProcess]) -> Result<u64, Missing> {
    let known = processes.iter().filter_map(|process| process.memory_bytes);
    if listed > 0 && known.clone().next().is_none() {
        return Err(Missing::NoProcessMemoryVisible);
    }
    Ok(known.sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn listed(pid: u32, memory_bytes: Option<u64>) -> Listed {
        Listed { pid, memory_bytes }
    }

    const fn sampled(pid: u32, at_us: u64, percent: [u32; 3]) -> Sampled {
        Sampled {
            pid,
            at_us,
            cores_percent: percent[0],
            encoder_percent: percent[1],
            decoder_percent: percent[2],
        }
    }

    #[test]
    fn one_that_computes_and_draws_holds_its_memory_once() {
        let compute = [listed(7, Some(100)), listed(3, None), listed(9, None)];
        let graphics = [listed(7, Some(120)), listed(3, Some(5)), listed(4, Some(1))];
        let processes = merged(&compute, &graphics);
        let told: Vec<_> = processes
            .iter()
            .map(|it| (it.pid.get(), it.usage, it.memory_bytes))
            .collect();
        assert_eq!(
            told,
            [
                (3, GpuUsageKind::ComputeAndGraphics, Some(5)),
                (4, GpuUsageKind::Graphics, Some(1)),
                (7, GpuUsageKind::ComputeAndGraphics, Some(120)),
                (9, GpuUsageKind::Compute, None),
            ]
        );
        assert_eq!(memory_held(6, &processes), Ok(126));
    }

    /// The same process twice in one list is one that only computes.
    #[test]
    fn numbers_that_are_no_process_here_are_left_out() {
        let compute = [listed(0, Some(1)), listed(5, Some(2)), listed(5, Some(1))];
        let processes = merged(&compute, &[listed(u32::MAX, Some(1))]);
        assert_eq!(processes.len(), 1);
        assert_eq!(processes[0].usage, GpuUsageKind::Compute);
        let many: Vec<Listed> = (1..3_000).rev().map(|pid| listed(pid, None)).collect();
        let processes = merged(&many, &[]);
        assert_eq!(processes.len(), MAX_PROCESSES);
        assert_eq!(processes[0].pid.get(), 1);
    }

    #[test]
    fn nothing_on_a_gpu_holds_nothing_and_an_unknown_figure_is_no_zero() {
        assert_eq!(memory_held(0, &[]), Ok(0));
        let unknown = merged(&[listed(5, None)], &[]);
        let nobody_knows = Err(Missing::NoProcessMemoryVisible);
        assert_eq!(memory_held(1, &unknown), nobody_knows);
        assert_eq!(
            memory_held(1, &merged(&[listed(0, Some(4))], &[])),
            nobody_knows
        );
    }

    #[test]
    fn a_process_has_its_newest_sample_whole() {
        let mut processes = merged(&[listed(1, None), listed(2, None), listed(3, None)], &[]);
        let samples = [
            sampled(1, 20, [40, 0, 7]),
            sampled(1, 10, [90, 80, 70]),
            sampled(2, 20, [900, 100, 0]),
            sampled(4, 20, [1, 1, 1]),
        ];
        take_samples(&mut processes, &samples);
        let told: Vec<_> = processes
            .iter()
            .map(|it| {
                (
                    it.utilization_percent,
                    it.encoder_percent,
                    it.decoder_percent,
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                (Some(40.0), Some(0.0), Some(7.0)),
                (None, Some(100.0), Some(0.0)),
                (None, None, None),
            ]
        );
    }
}
