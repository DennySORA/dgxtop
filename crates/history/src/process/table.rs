//! What a sample of the runs takes beside its process table (D-76), from the
//! snapshot and the catalog the table was committed with: the labels of the
//! GPUs its processes use and their own utilization, the host's clock ticks,
//! which place a run's start, and what the host receives and sends over its
//! interfaces other than the loopback.

use std::collections::BTreeMap;

use dgxtop_core::canonical::{CatalogSnapshot, ImmutableSnapshot, SnapshotEntry};
use dgxtop_core::identity::{EntityId, MetricKey};
use dgxtop_core::metric::{Scalar, ids};
use dgxtop_core::naming::{collectors, entity};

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
    pub(super) fn of(snapshot: &ImmutableSnapshot, catalog: &CatalogSnapshot) -> Self {
        let mut context = Self {
            clk_tck: catalog.clk_tck(),
            ..Self::default()
        };
        for link in snapshot.process_table.rows.iter().flat_map(|row| &row.gpu) {
            if !context.gpus.contains_key(&link.gpu_entity_id) {
                let gpu = GpuNow {
                    label: catalog.gpu_label(&link.gpu_entity_id),
                    utilization: None,
                };
                context.gpus.insert(link.gpu_entity_id.clone(), gpu);
            }
        }
        for (key, value) in current_values(snapshot, collectors::GPU) {
            if key.metric_id.as_str() == ids::GPU_UTILIZATION_COMPUTE
                && key.scope.as_str() == entity::SCOPE_GPU
                && let Some(gpu) = context.gpus.get_mut(&key.entity_id)
            {
                gpu.utilization = Some(value);
            }
        }
        for (key, value) in current_values(snapshot, collectors::NETWORK) {
            let sum = match key.metric_id.as_str() {
                ids::NET_RX_BPS => &mut context.host_network[0],
                ids::NET_TX_BPS => &mut context.host_network[1],
                _ => continue,
            };
            if !catalog.is_loopback(&key.entity_id) {
                *sum = Some(sum.unwrap_or(0.0) + value);
            }
        }
        context
    }
}

/// The values of `collector` that are not stale at the commit.
fn current_values<'s>(
    snapshot: &'s ImmutableSnapshot,
    collector: &str,
) -> impl Iterator<Item = (&'s MetricKey, f64)> {
    let now = snapshot.committed_boot_ns;
    let is_current = move |entry: &SnapshotEntry| {
        entry.sample.selection_state.has_value()
            && entry
                .stale_after_boot_ns
                .is_none_or(|deadline| now < deadline)
    };
    snapshot
        .domains
        .iter()
        .filter(move |(id, _)| id.as_str() == collector)
        .flat_map(|(_, domain)| &domain.samples)
        .filter(move |(_, entry)| is_current(entry))
        .filter_map(|(key, entry)| Some((key, entry.sample.value.map(Scalar::to_f64_lossy)?)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::canonical::ProcessRow;
    use dgxtop_core::naming::attributes;
    use dgxtop_core::observation::{EntityKind, EntityRecord};
    use dgxtop_core::testing::{
        catalog_of, entity_record, gpu_process, metric_key, process_table, snapshot_entry,
        snapshot_of,
    };

    use super::*;

    const NOW: u64 = 50_000;

    fn interface(id: &str, name: &str) -> EntityRecord {
        let attributes = [(attributes::IFNAME, name)];
        entity_record(id, EntityKind::NetworkInterface, name, &attributes)
    }

    /// A host with two interfaces and the loopback, a GB10 with its NVML
    /// index and a GPU the catalog does not know, its clock at 100 ticks.
    fn host(rows: Vec<ProcessRow>) -> (ImmutableSnapshot, CatalogSnapshot) {
        let catalog = catalog_of(vec![
            entity_record(
                entity::HOST,
                EntityKind::Host,
                "host",
                &[(attributes::CLK_TCK, "100")],
            ),
            entity_record(
                "gpu:GPU-aaaa1111",
                EntityKind::Gpu,
                "NVIDIA GB10",
                &[(attributes::NVML_INDEX, "0")],
            ),
            interface("netif:ns:1", "lo"),
            interface("netif:ns:2", "enp1s0"),
            interface("netif:ns:3", "wlan0"),
        ]);
        let rate = |id: &str, metric: &str, value: Option<f64>| {
            let key = metric_key(id, metric, entity::SCOPE_INTERFACE);
            (collectors::NETWORK, snapshot_entry(&key, value, NOW))
        };
        let gpu = metric_key(
            "gpu:GPU-aaaa1111",
            ids::GPU_UTILIZATION_COMPUTE,
            entity::SCOPE_GPU,
        );
        let mut snapshot = snapshot_of(
            2,
            vec![
                rate("netif:ns:1", ids::NET_RX_BPS, Some(9e9)),
                rate("netif:ns:2", ids::NET_RX_BPS, Some(1000.0)),
                rate("netif:ns:3", ids::NET_RX_BPS, Some(24.0)),
                rate("netif:ns:2", ids::NET_TX_BPS, Some(500.0)),
                rate("netif:ns:3", ids::NET_TX_BPS, None),
                (collectors::GPU, snapshot_entry(&gpu, Some(87.0), NOW)),
            ],
        );
        snapshot.committed_boot_ns = NOW;
        snapshot.process_table = Arc::new(process_table(2, NOW, rows));
        (snapshot, catalog)
    }

    /// The GPUs a process uses are labelled by NVML index, else by UUID, and
    /// give their own utilization where they have one; the clock ticks come
    /// from the host entity and are never defaulted.
    #[test]
    fn the_gpus_in_use_and_the_clock_come_from_the_commit() {
        let (snapshot, mut catalog) = host(vec![
            gpu_process(10, "train", &[("gpu:GPU-aaaa1111", Some(1))]),
            gpu_process(11, "render", &[("gpu:GPU-cccc3333-x", None)]),
        ]);
        let context = TableContext::of(&snapshot, &catalog);
        let gpus: Vec<(&str, Option<f64>)> = context
            .gpus
            .values()
            .map(|gpu| (gpu.label.as_str(), gpu.utilization))
            .collect();
        assert_eq!(gpus, vec![("GPU 0", Some(87.0)), ("GPU cccc3333", None)]);
        assert_eq!(context.clk_tck, Some(100));
        catalog.entities.clear();
        assert_eq!(TableContext::of(&snapshot, &catalog).clk_tck, None);
        let (idle, catalog) = host(Vec::new());
        assert!(TableContext::of(&idle, &catalog).gpus.is_empty());
    }

    /// The host's traffic is the sum over its interfaces but the loopback;
    /// an interface without a value adds nothing, one past its deadline no
    /// more, and none reporting is unknown, never zero.
    #[test]
    fn the_host_network_sums_the_interfaces_but_the_loopback() {
        let (mut snapshot, catalog) = host(Vec::new());
        let network =
            |snapshot: &ImmutableSnapshot| TableContext::of(snapshot, &catalog).host_network;
        assert_eq!(network(&snapshot), [Some(1024.0), Some(500.0)]);
        for domain in snapshot.domains.values_mut() {
            for entry in Arc::make_mut(domain).samples.values_mut() {
                if entry.sample.key.entity_id.as_str() == "netif:ns:3" {
                    Arc::make_mut(entry).stale_after_boot_ns = Some(NOW);
                }
            }
        }
        assert_eq!(network(&snapshot), [Some(1000.0), Some(500.0)]);
        snapshot.domains.clear();
        assert_eq!(network(&snapshot), [None, None]);
    }
}
