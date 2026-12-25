//! Network adapter (`network`, read group `fast`, paged).
//!
//! Per-interface kernel counters from `/sys/class/net/<if>/statistics/*` on
//! entity `netif:<netns>:<ifindex>` (netns from `/proc/self/ns/net`), scope
//! `interface`. Loopback is included and marked by the `loopback` attribute.
//! A removed interface is removed from the catalog; a re-created one (new
//! ifindex, even under the same name) is a new entity and generation, so a
//! counter base is never continued.

mod interfaces;

use std::collections::BTreeMap;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::HostId;
use dgxtop_core::naming::{adapters, groups};
use dgxtop_core::observation::{
    Capability, CatalogDelta, DiscoverRequest, Observation, ObservationBatch, ReadPlan,
};
use dgxtop_core::ports::TelemetryPort;
use dgxtop_core::quality::{Availability, Support};

use self::interfaces::{
    FAMILY_INTERFACE, InterfaceDiscovery, InterfaceRead, NET_CLASS, NetLocator, add_interface,
    read_interface,
};
use crate::common::{RecordFactory, SystemFiles};
#[cfg(any(test, feature = "testing"))]
use crate::procfs::CatalogStats;
use crate::procfs::availability_of;
use crate::procfs::catalog::{CatalogBook, CatalogConfig, KeyContext, LiveSource, SnapshotBuilder};
use crate::procfs::mechanics::{
    GroupPagers, PlanTarget, ReadSnapshot, ReprobeGate, io_failure, namespace_link, plan_target,
    rejected_discovery, rejected_plan,
};
use crate::registry::{AdapterOptions, compile_time_adapter_id};

pub use self::interfaces::LOOPBACK_ATTRIBUTE;

const NET_NAMESPACE_PATH: &str = "/proc/self/ns/net";

/// Read-only network interface telemetry adapter.
pub struct NetworkAdapter {
    clock: Arc<dyn TimeProvider>,
    host_id: HostId,
    files: Arc<dyn SystemFiles>,
    options: AdapterOptions,
    book: CatalogBook<NetLocator>,
    net_namespace: Option<String>,
    read_gate: ReprobeGate,
    pagers: GroupPagers,
}

impl std::fmt::Debug for NetworkAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NetworkAdapter")
            .finish_non_exhaustive()
    }
}

impl NetworkAdapter {
    pub fn new(
        clock: Arc<dyn TimeProvider>,
        host_id: HostId,
        files: Arc<dyn SystemFiles>,
        options: AdapterOptions,
    ) -> Self {
        let config = CatalogConfig {
            adapter_id: compile_time_adapter_id(adapters::NETWORK),
            source_limit: usize::try_from(options.source_limit()).unwrap_or(usize::MAX),
            page_size: options.effective_page_size(),
        };
        Self {
            clock,
            host_id,
            files,
            book: CatalogBook::new(config),
            net_namespace: None,
            read_gate: ReprobeGate::new(options.unsupported_probe_ms),
            pagers: GroupPagers::default(),
            options,
        }
    }

    /// Size of the catalog bookkeeping (boundedness tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn catalog_stats(&self) -> CatalogStats {
        self.book.stats()
    }

    fn discover_snapshot(&mut self, request: &DiscoverRequest) -> CatalogDelta {
        let keys = KeyContext {
            host_id: self.host_id.clone(),
            boot_id: self.clock.boot_id(),
        };
        if self.net_namespace.is_none() {
            self.net_namespace = namespace_link(&*self.files, NET_NAMESPACE_PATH);
        }
        let Self {
            book,
            files,
            net_namespace,
            ..
        } = self;
        let mut builder = book.begin_snapshot();
        let availability = if let Some(namespace) = net_namespace.as_deref() {
            let discovery = InterfaceDiscovery {
                keys: &keys,
                files: &**files,
                net_namespace: namespace,
            };
            enumerate(&mut builder, &discovery)
        } else {
            builder.carry_over_family(FAMILY_INTERFACE);
            builder.error("NET_NAMESPACE_UNKNOWN");
            Availability::Unavailable
        };
        builder.capability(statistics_capability(availability));
        builder.finish(request, availability)
    }

    fn read_fast(
        &mut self,
        plan: &ReadPlan,
        target: &PlanTarget,
        now_boot_ns: u64,
    ) -> ObservationBatch {
        if !self.book.is_discovered() {
            return RecordFactory::failed_batch(plan, now_boot_ns, "CATALOG_NOT_DISCOVERED");
        }
        let page_size = self.options.effective_page_size();
        let Self {
            pagers,
            book,
            files,
            clock,
            read_gate,
            ..
        } = self;
        pagers.serve(plan, target, page_size, now_boot_ns, || {
            let sources = book.sources_of(groups::FAST);
            let context = InterfaceRead {
                plan,
                files: &**files,
                clock: &**clock,
            };
            read_sources(&context, &sources, read_gate)
        })
    }
}

/// Adds every `/sys/class/net` entry; an unreadable class directory carries
/// the previous interfaces over.
fn enumerate(
    builder: &mut SnapshotBuilder<'_, NetLocator>,
    discovery: &InterfaceDiscovery<'_>,
) -> Availability {
    match discovery.files.read_dir(NET_CLASS) {
        Ok(entries) => {
            for entry in entries {
                add_interface(builder, discovery, &entry.name);
            }
            Availability::Available
        }
        Err(error) => {
            builder.carry_over_family(FAMILY_INTERFACE);
            builder.error(format!("SYSFS_NET_UNREADABLE:{}", io_failure(&error).1));
            availability_of(Some(&error))
        }
    }
}

fn statistics_capability(availability: Availability) -> Capability {
    let support = if availability == Availability::Available {
        Support::Supported
    } else {
        Support::Unknown
    };
    Capability {
        capability_id: "network.statistics".to_owned(),
        entity_id: None,
        support,
        reason: None,
    }
}

/// The counters of each interface, in the order the interfaces come up.
fn group_by_interface<'a>(
    sources: &[&'a LiveSource<NetLocator>],
) -> Vec<Vec<&'a LiveSource<NetLocator>>> {
    let mut index: BTreeMap<(&'a str, u32), usize> = BTreeMap::new();
    let mut interfaces: Vec<Vec<&'a LiveSource<NetLocator>>> = Vec::new();
    for source in sources {
        let key = (source.locator.ifname.as_str(), source.locator.ifindex);
        let position = *index.entry(key).or_insert_with(|| {
            interfaces.push(Vec::new());
            interfaces.len() - 1
        });
        interfaces[position].push(*source);
    }
    interfaces
}

fn read_sources(
    context: &InterfaceRead<'_>,
    sources: &[&LiveSource<NetLocator>],
    gate: &mut ReprobeGate,
) -> ReadSnapshot {
    let started_boot_ns = context.clock.now_boot_ns();
    let mut records: Vec<Observation> = Vec::with_capacity(sources.len());
    for interface in &group_by_interface(sources) {
        records.extend(read_interface(context, interface, gate));
    }
    ReadSnapshot {
        records,
        started_boot_ns,
        finished_boot_ns: context.clock.now_boot_ns(),
        final_error: None,
    }
}

impl TelemetryPort for NetworkAdapter {
    fn discover(&mut self, request: &DiscoverRequest) -> CatalogDelta {
        let now_boot_ns = self.clock.now_boot_ns();
        if let Some(code) = rejected_discovery(request, now_boot_ns) {
            return self.book.unavailable_page(code);
        }
        if request.page > 0 {
            return self.book.serve_page(request);
        }
        self.discover_snapshot(request)
    }

    fn read(&mut self, plan: &ReadPlan) -> ObservationBatch {
        let now_boot_ns = self.clock.now_boot_ns();
        if let Some(rejected) = rejected_plan(plan, now_boot_ns) {
            return rejected;
        }
        let target = plan_target(plan);
        if target.group != groups::FAST {
            return RecordFactory::failed_batch(plan, now_boot_ns, "UNKNOWN_READ_GROUP");
        }
        self.read_fast(plan, &target, now_boot_ns)
    }
}
