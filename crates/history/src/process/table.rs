//! What a sample of the runs takes beside the process table (D-76): the
//! labels of the GPUs its processes use and their own utilization, the
//! host's clock ticks, which place a run's start, and what the host receives
//! and sends over its interfaces other than the loopback.

use std::collections::BTreeMap;

use dgxtop_core::entity::{self, Entity, attributes};
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::Metric;
use dgxtop_core::num::sum_present;
use dgxtop_core::snapshot::{Entry, Snapshot};

/// The kernel's name of the interface that never leaves the host.
const LOOPBACK: &str = "lo";

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TableContext {
    /// Clock ticks per second; `None` where the host does not say.
    pub(super) clk_tck: Option<u64>,
    /// The GPUs the table's processes use.
    pub(super) gpus: BTreeMap<EntityId, GpuNow>,
    /// Received and sent, bytes per second; `None` where no interface
    /// reports.
    pub(super) host_network: [Option<f64>; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct GpuNow {
    pub(super) label: String,
    /// Its own utilization, every process's (D-120).
    pub(super) utilization: Option<f64>,
}

impl TableContext {
    /// `now_ns` (boot clock) tells which values of `snapshot` are current.
    pub(super) fn of(snapshot: &Snapshot, now_ns: u64) -> Self {
        let mut gpus = BTreeMap::new();
        for link in snapshot.processes.rows.iter().flat_map(|row| &row.gpus) {
            if !gpus.contains_key(&link.gpu) {
                gpus.insert(link.gpu.clone(), gpu_now(snapshot, &link.gpu, now_ns));
            }
        }
        let host = snapshot.entity(&entity::HOST.into());
        Self {
            clk_tck: host.and_then(|host| host.number(attributes::CLK_TCK)),
            gpus,
            host_network: [Metric::NetRxBps, Metric::NetTxBps].map(|metric| {
                let interfaces = snapshot.values.of(metric).iter();
                let outward = interfaces.filter(|entry| !is_of_the_loopback(snapshot, entry));
                sum_present(outward.map(|entry| entry.level(now_ns)))
            }),
        }
    }
}

fn gpu_now(snapshot: &Snapshot, gpu: &EntityId, now_ns: u64) -> GpuNow {
    let of_all_processes = Metric::GpuUtilizationCompute;
    let utilization = snapshot
        .values
        .get(of_all_processes, gpu.as_str(), entity::SCOPE_GPU);
    GpuNow {
        label: snapshot
            .entity(gpu)
            .map_or_else(|| entity::gpu_label(gpu, None), Entity::gpu_label),
        utilization: utilization.and_then(|entry| entry.level(now_ns)),
    }
}

fn is_of_the_loopback(snapshot: &Snapshot, entry: &Entry) -> bool {
    let interface = snapshot.entity(&entry.series.entity);
    interface.is_some_and(|interface| interface.name == LOOPBACK)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{EntityKind, SCOPE_INTERFACE};
    use dgxtop_core::process_table::ProcessRow;
    use dgxtop_core::reading::Missing;
    use dgxtop_core::testing::{self, gpu_process, measured, missing, process_table, put};

    use super::*;

    const NOW: u64 = 50_000;
    const GB10: &str = "gpu:GPU-aaaa1111";

    /// A host with two interfaces and the loopback, a GB10 with its NVML
    /// index and a GPU nobody described, its clock at 100 ticks.
    fn host(rows: Vec<ProcessRow>) -> Snapshot {
        let mut snapshot = testing::snapshot();
        let interface = |id: &str, name: &str| Entity::new(id, EntityKind::NetworkInterface, name);
        for part in [
            Entity::new(entity::HOST, EntityKind::Host, "host").with(attributes::CLK_TCK, "100"),
            Entity::new(GB10, EntityKind::Gpu, "NVIDIA GB10").with(attributes::NVML_INDEX, "0"),
            interface("netif:ns:1", "lo"),
            interface("netif:ns:2", "enp1s0"),
            interface("netif:ns:3", "wlan0"),
        ] {
            snapshot.entities.insert(part.id.clone(), part);
        }
        let silent = missing(Missing::TimedOut, NOW);
        for (interface, metric, rate) in [
            ("netif:ns:1", Metric::NetRxBps, measured(9e9, NOW)),
            ("netif:ns:2", Metric::NetRxBps, measured(1000.0, NOW)),
            ("netif:ns:3", Metric::NetRxBps, measured(24.0, NOW)),
            ("netif:ns:2", Metric::NetTxBps, measured(500.0, NOW)),
            ("netif:ns:3", Metric::NetTxBps, silent),
        ] {
            put(&mut snapshot, metric, interface, SCOPE_INTERFACE, rate);
        }
        let busy = measured(87.0, NOW);
        let metric = Metric::GpuUtilizationCompute;
        put(&mut snapshot, metric, GB10, entity::SCOPE_GPU, busy);
        snapshot.processes = process_table(NOW, rows);
        snapshot
    }

    /// The GPUs a process uses are labelled by NVML index, else by UUID, and
    /// give their own utilization where they have one; the clock ticks come
    /// from the host and are never defaulted.
    #[test]
    fn the_gpus_in_use_and_the_clock_come_from_the_snapshot() {
        let mut snapshot = host(vec![
            gpu_process(10, "train", &[(GB10, Some(1))]),
            gpu_process(11, "render", &[("gpu:GPU-cccc3333-x", None)]),
        ]);
        let context = TableContext::of(&snapshot, NOW);
        let gpus: Vec<(&str, Option<f64>)> = context
            .gpus
            .values()
            .map(|gpu| (gpu.label.as_str(), gpu.utilization))
            .collect();
        assert_eq!(gpus, [("GPU 0", Some(87.0)), ("GPU cccc3333", None)]);
        assert_eq!(context.clk_tck, Some(100));
        snapshot.entities.clear();
        assert_eq!(TableContext::of(&snapshot, NOW).clk_tck, None);
        assert!(TableContext::of(&host(Vec::new()), NOW).gpus.is_empty());
    }

    /// The host's traffic is the sum over its interfaces but the loopback;
    /// an interface without a value adds nothing, a stale one no more, and
    /// none reporting is unknown, never zero.
    #[test]
    fn the_host_network_sums_the_interfaces_but_the_loopback() {
        let mut snapshot = host(Vec::new());
        let network = |snapshot: &Snapshot| TableContext::of(snapshot, NOW).host_network;
        assert_eq!(network(&snapshot), [Some(1024.0), Some(500.0)]);
        let mut stale = measured(24.0, NOW);
        stale.stale_ns = NOW;
        let metric = Metric::NetRxBps;
        put(&mut snapshot, metric, "netif:ns:3", SCOPE_INTERFACE, stale);
        assert_eq!(network(&snapshot), [Some(1000.0), Some(500.0)]);
        snapshot.values.retain(|_| false);
        assert_eq!(network(&snapshot), [None, None]);
    }
}
