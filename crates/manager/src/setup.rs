//! Construction inputs handed over by the composition root.
//!
//! Every port is a `dgxtop_core` abstraction: the Manager never names a
//! runtime, store, adapter or UI type. Each service receives only the ports
//! it needs (the scheduler the adapter port, ingestion the collector/state
//! ports, ...).

use std::collections::BTreeSet;
use std::sync::Arc;

use crossbeam_channel::Sender;
use dgxtop_core::action::{Actor, StopRequest};
use dgxtop_core::budget::{ByteLedger, QueueGate};
use dgxtop_core::canonical::CollectionPlan;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::config::Settings;
use dgxtop_core::identity::{AdapterId, BootId, HostId};
use dgxtop_core::ports::{
    AdapterJob, Collector, ControlCompletion, Dispatch, IngestionCompletion, Logger,
    OverviewReader, ProcessHistoryPort, SnapshotReader, StateJob, TrendReader,
};
use dgxtop_core::quality::Namespace;

use crate::error::ManagerError;
use crate::presentation::HostFacts;
use crate::settings::StartSettings;

/// Capacity of the data-path completion inbox (adapter replies, collector
/// results, state acks, host status). Payload bytes are bounded separately by
/// the ingress `QueueGate` permits the batches carry.
pub const INGESTION_INBOX_CAPACITY: usize = 256;
/// Capacity of the control completion inbox (saved settings, stops): far
/// more than a user causes at once, so a worker's send never waits long.
pub const CONTROL_INBOX_CAPACITY: usize = 256;

/// Every port the Manager uses. Dispatch ports must never block.
pub struct ManagerPorts {
    pub clock: Arc<dyn TimeProvider>,
    pub adapters: Box<dyn Dispatch<AdapterJob>>,
    pub collectors: Box<dyn Dispatch<CollectionPlan>>,
    pub collector_registry: Vec<Arc<dyn Collector>>,
    /// The live state's actor: commits, gaps, maintenance (D-79).
    pub state: Box<dyn Dispatch<StateJob>>,
    pub snapshots: Arc<dyn SnapshotReader>,
    /// The state's short trends (D-99).
    pub trends: Arc<dyn TrendReader>,
    /// The Overview History's bars.
    pub overview: Arc<dyn OverviewReader>,
    /// Takes the settings to save, whose result comes back as
    /// [`ControlCompletion::SettingsSaved`]; `None` in a run that saves none.
    pub settings: Option<Sender<Settings>>,
    /// Ends processes; its reports come back as
    /// [`ControlCompletion::Stop`].
    pub stops: Box<dyn Dispatch<StopRequest>>,
    /// The GPU process runs and colors (D-76, D-79).
    pub process_history: Arc<dyn ProcessHistoryPort>,
    /// Probes the processes the runs follow, asked after each new table;
    /// `None` where they are not on this host (a replay).
    pub process_probe: Option<Box<dyn Dispatch<()>>>,
    pub logger: Arc<dyn Logger>,
    pub ledger: ByteLedger,
    /// Ingress admission gate shared with the runtime (observed for overload).
    pub ingress: QueueGate,
}

impl std::fmt::Debug for ManagerPorts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagerPorts")
            .finish_non_exhaustive()
    }
}

/// Static facts and settings of this run.
#[derive(Debug, Clone)]
pub struct ManagerSetup {
    pub settings: StartSettings,
    /// Milliseconds between two readings of what changes slowly.
    pub slow_interval_ms: u32,
    pub host_id: HostId,
    pub boot_id: BootId,
    /// Who ends the processes the user asks to end.
    pub actor: Actor,
    pub adapters: Vec<AdapterId>,
    pub facts: HostFacts,
    /// Namespace accepted into canonical state (`live`, or `replay` in `--replay`).
    pub namespace: Namespace,
}

/// Senders the composition root hands to the runtime workers.
#[derive(Debug, Clone)]
pub struct ManagerInboxes {
    pub ingestion: Sender<IngestionCompletion>,
    pub control: Sender<ControlCompletion>,
}

/// Rejects inconsistent setups before any thread starts.
pub(crate) fn validate(setup: &ManagerSetup, ports: &ManagerPorts) -> Result<(), ManagerError> {
    if ports.clock.boot_id() != setup.boot_id {
        return Err(invalid("setup boot_id differs from the clock's boot id"));
    }
    validate_adapters(setup)?;
    validate_collectors(&ports.collector_registry)
}

fn validate_adapters(setup: &ManagerSetup) -> Result<(), ManagerError> {
    let mut seen = BTreeSet::new();
    for adapter_id in &setup.adapters {
        if !seen.insert(adapter_id) {
            return Err(invalid(format!("duplicate adapter {adapter_id}")));
        }
    }
    Ok(())
}

fn validate_collectors(registry: &[Arc<dyn Collector>]) -> Result<(), ManagerError> {
    let mut seen = BTreeSet::new();
    for collector in registry {
        if !seen.insert(collector.id().clone()) {
            return Err(invalid(format!("duplicate collector {}", collector.id())));
        }
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> ManagerError {
    ManagerError::InvalidSetup(message.into())
}
