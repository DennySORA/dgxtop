//! What an adapter is asked and what it answers: the catalog of what the
//! machine has, and the readings of one read group.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::identity::{
    AdapterId, EntityId, MetricKey, OriginId, OriginIdentity, OriginRelation, ReadGroup, SourceId,
};
use crate::metric::{NativeUnit, Scalar};
use crate::quality::{Availability, Quality, RawKind, ReadStatus, SampleKind, Support};
use crate::shared_text::SharedText;

/// Most records in one page of a read group.
pub const MAX_RECORDS_PER_BATCH: usize = 256;
/// Most processes one read is about.
pub const MAX_NAMED_PROCESSES: usize = 256;
/// Most reason codes of a record.
pub const MAX_REASON_CODES: usize = 32;
/// Most entities and sources in one page of a catalog.
pub const MAX_CATALOG_PAGE: usize = 256;

/// Where a raw value came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub adapter_id: AdapterId,
    pub source_id: SourceId,
    pub origin_id: Option<OriginId>,
    pub origin_relation: OriginRelation,
    pub channel: SharedText,
    pub generation: u32,
}

impl Provenance {
    #[must_use]
    pub fn origin(&self) -> OriginIdentity {
        OriginIdentity {
            origin_id: self.origin_id.clone(),
            relation: self.origin_relation,
        }
    }
}

/// One raw reading. `value` is present exactly when `read_status` is `Ok`;
/// a failure never becomes 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub cycle_id: u64,
    pub key: MetricKey,
    pub provenance: Provenance,
    pub sample_kind: SampleKind,
    pub read_status: ReadStatus,
    pub quality: Quality,
    pub native_unit: NativeUnit,
    pub value: Option<Scalar>,
    pub read_finished_boot_ns: u64,
    pub device_sample_boot_ns: Option<u64>,
    pub source_update_interval_ms: Option<u32>,
    pub reason_codes: Vec<String>,
}

/// How much of a read an answer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    Ok,
    /// Some sources failed or more pages follow (see `error_code`).
    Partial,
    Failed,
}

/// `error_code` of a page that is not the last one of its read group.
pub const PAGE_CONTINUES: &str = "PAGE_CONTINUES";

/// The answer to a [`ReadPlan`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservationBatch {
    pub adapter_id: AdapterId,
    pub cycle_id: u64,
    pub read_group: ReadGroup,
    pub started_boot_ns: u64,
    pub finished_boot_ns: u64,
    pub records: Vec<Observation>,
    pub status: BatchStatus,
    pub error_code: Option<String>,
}

impl ObservationBatch {
    /// Whether more pages of this read group follow.
    #[must_use]
    pub fn continues(&self) -> bool {
        self.status == BatchStatus::Partial && self.error_code.as_deref() == Some(PAGE_CONTINUES)
    }
}

/// Asks for the readings of one read group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadPlan {
    pub request_id: Uuid,
    pub adapter_id: AdapterId,
    pub host_generation: u32,
    pub cycle_id: u64,
    /// The group and its page ([`paged_group`]).
    pub read_group: ReadGroup,
    /// PIDs a read of procfs's `process` group is about, in order: a
    /// process nobody named is not reported. Empty for every other group.
    pub processes: Vec<i32>,
    pub deadline_boot_ns: u64,
}

/// Asks what the machine has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverRequest {
    pub request_id: Uuid,
    pub adapter_id: AdapterId,
    pub host_generation: u32,
    pub deadline_boot_ns: u64,
    /// The catalog generation the Manager holds: an adapter whose catalog
    /// is still that one answers without its content.
    pub previous_generation: u32,
    pub page: u32,
}

/// Kind of a discovered entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Host,
    CpuPackage,
    CpuCore,
    Soc,
    SystemMemory,
    Gpu,
    GpuLink,
    BlockDevice,
    Filesystem,
    NetworkInterface,
    PowerDomain,
    Sensor,
    Process,
}

/// A bounded detail of an entity (UUID, driver version, mount point, uid ...).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Attribute {
    pub key: String,
    pub value: String,
}

/// Most attributes of an entity: a GPU carries its identity, its firmware
/// and the driver and CUDA stack it runs on (D-48).
pub const MAX_ATTRIBUTES: usize = 32;

/// One discovered entity; its details are bounded and never a time series.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityRecord {
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub parent_id: Option<EntityId>,
    pub generation: u32,
    pub removed_boot_ns: Option<u64>,
    /// Sanitized display name (driver/product label).
    pub display_name: String,
    pub attributes: Vec<Attribute>,
}

impl EntityRecord {
    #[must_use]
    pub fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.key == key)
            .map(|attribute| attribute.value.as_str())
    }
}

/// One discovered source channel: identity, origin, units and the
/// `MetricKey` it is a candidate for. `metric` is `None` when the purpose is
/// unproven; such a source feeds no value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceDescriptor {
    pub source_id: SourceId,
    pub adapter_id: AdapterId,
    pub generation: u32,
    pub entity_id: EntityId,
    pub channel: String,
    pub metric: Option<MetricKey>,
    pub origin: OriginIdentity,
    pub native_unit: NativeUnit,
    pub raw_kind: RawKind,
    pub sample_kind: SampleKind,
    pub read_group: ReadGroup,
    pub update_interval_ms: Option<u32>,
    /// Policy order from the profile (lower first); not a probability.
    pub profile_rank: u16,
    /// Counter modulus when the driver declares one (e.g. powercap `max_energy_range_uj`).
    pub counter_modulus: Option<u64>,
}

/// Whether one metric can be read on one scope, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    #[expect(
        clippy::struct_field_names,
        reason = "`id` alone would read as the entity's"
    )]
    pub capability_id: String,
    pub entity_id: Option<EntityId>,
    pub support: Support,
    pub reason: Option<String>,
}

/// One page of the answer to a [`DiscoverRequest`]. A page never deletes
/// sources that it did not report; removals are explicit and take effect
/// with the page that is `complete`, together with the generation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CatalogDelta {
    pub generation: u32,
    pub availability: Option<Availability>,
    pub entities: Vec<EntityRecord>,
    pub sources: Vec<SourceDescriptor>,
    pub removed_sources: Vec<SourceId>,
    pub removed_entities: Vec<EntityId>,
    pub capabilities: Vec<Capability>,
    pub complete: bool,
    pub next_page: Option<u32>,
    pub error_code: Option<String>,
}

/// Read group spellings shared by adapters, scheduler and collectors.
pub mod groups {
    /// 1 s counters/gauges (cpu, memory, diskstats, network, GPU fast, sensors).
    pub const FAST: &str = "fast";
    /// 5 s filesystem capacity.
    pub const CAPACITY: &str = "capacity";
    /// 5 s slow health (GPU ECC, energy, retired pages).
    pub const SLOW_HEALTH: &str = "slow_health";
    /// 1 s paged process resources (procfs) / GPU process lists (nvml).
    pub const PROCESS: &str = "process";
}

/// Splits `group:page` into (`group`, page); a bare group is page 0.
#[must_use]
pub fn split_page(read_group: &str) -> (&str, u32) {
    match read_group.rsplit_once(':') {
        Some((group, page)) => page
            .parse::<u32>()
            .map_or((read_group, 0), |index| (group, index)),
        None => (read_group, 0),
    }
}

/// Encodes `group:page` (page 0 stays the bare group name).
#[must_use]
pub fn paged_group(group: &str, page: u32) -> String {
    if page == 0 {
        group.to_owned()
    } else {
        format!("{group}:{page}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_encoding_round_trips() {
        assert_eq!(split_page("process"), ("process", 0));
        assert_eq!(split_page("process:3"), ("process", 3));
        assert_eq!(split_page("weird:x"), ("weird:x", 0));
        assert_eq!(paged_group("process", 0), "process");
        assert_eq!(paged_group("process", 2), "process:2");
    }
}
