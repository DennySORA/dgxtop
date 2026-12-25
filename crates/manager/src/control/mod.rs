//! The Manager control core: every service and the plumbing between them,
//! driven by one thread.
//!
//! Handlers here only route typed inputs to the owning service and apply the
//! results and gaps in one place.
//! Nothing in this module performs I/O: all work leaves through `Dispatch`
//! ports and comes back as completions.

mod commands;
mod completions;
mod shutdown;
mod stop;
mod timers;

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dgxtop_core::action::{Actor, StopRequest};
use dgxtop_core::budget::{ByteLedger, QueueGate};
use dgxtop_core::canonical::GapRecord;
use dgxtop_core::clock::{TimeProvider, ms_to_ns};
use dgxtop_core::commands::Setting;
use dgxtop_core::config::Config;
use dgxtop_core::identity::AdapterId;
use dgxtop_core::naming::{self, adapters, groups};
use dgxtop_core::ports::{CatalogReader, Dispatch, LogLevel, Logger, TrendReader};

use crate::archive::ArchiveTracker;
use crate::catalog::DeviceCatalog;
use crate::config::ConfigurationService;
use crate::followed::FollowedProcesses;
use crate::history::{HistoryService, HistorySettings};
use crate::hosts::HostTable;
use crate::ingestion::{IngestionPorts, IngestionService, IngestionSettings, collection_limits};
use crate::overload::OverloadController;
use crate::pacing::FramePacing;
use crate::policy::QualityPolicyService;
use crate::presentation::HostFacts;
use crate::process_link::ProcessHistoryLink;
use crate::projection::PresentationService;
use crate::scheduler::SamplingScheduler;
use crate::screen::Screen;
use crate::session::Session;
use crate::setup::{ManagerPorts, ManagerSetup};
use crate::shutdown::{ShutdownSignal, ShutdownTrigger};
use crate::slowdown::GpuSlowdowns;

/// Total time the shutdown waits for the configuration and the histories.
const SHUTDOWN_WAIT_NS: u64 = 3_000_000_000;
/// Cadence of state maintenance requests (retention, minute rollover).
const MAINTAIN_NS: u64 = 1_000_000_000;
/// Safety timeout of a collector job: this many fast periods (≥ 10 s).
const JOB_TIMEOUT_PERIODS: u64 = 4;

#[derive(Debug)]
struct Timers {
    next_overload_ns: u64,
    next_maintain_ns: u64,
}

#[derive(Debug)]
struct Draining {
    reason: String,
    started_ns: u64,
    deadline_ns: u64,
    real_deadline: Instant,
}

#[derive(Debug)]
enum Phase {
    Running,
    Draining(Draining),
    Finished,
}

/// Fill ratios of the Manager's own queues, measured by the loop owner.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct QueueLevels {
    pub(crate) commands: f64,
    pub(crate) ingestion: f64,
}

pub(crate) struct ControlCore {
    clock: Arc<dyn TimeProvider>,
    logger: Arc<dyn Logger>,
    facts: HostFacts,
    hosts: HostTable,
    catalog: DeviceCatalog,
    policy: QualityPolicyService,
    scheduler: SamplingScheduler,
    ingestion: IngestionService,
    /// The state's short trends (D-99): read, never recorded here.
    trends: Arc<dyn TrendReader>,
    /// How often the process table is read (its memory values hold a few
    /// such periods, D-64).
    process_period_ms: u64,
    process_history: ProcessHistoryLink,
    /// The processes the process table is about.
    followed: FollowedProcesses,
    history: HistoryService,
    config: ConfigurationService,
    /// Changes asked for while another is being saved.
    settings_waiting: VecDeque<Setting>,
    /// The change being saved.
    setting_saved: Option<Setting>,
    actor: Actor,
    stops: Box<dyn Dispatch<StopRequest>>,
    screen: Screen,
    presentation: PresentationService,
    archive: ArchiveTracker,
    overload: OverloadController,
    /// The GPUs their driver slows down, held past each reading (D-146).
    slowdowns: GpuSlowdowns,
    shutdown: Arc<ShutdownSignal>,
    ingress: QueueGate,
    ledger: ByteLedger,
    timers: Timers,
    phase: Phase,
    slice: Duration,
}

/// What the ingestion keeps to: this host's identity, the collection
/// limits and how long a job may take.
fn ingestion_settings(setup: &ManagerSetup, effective: &Config, fast_ms: u32) -> IngestionSettings {
    IngestionSettings {
        host_id: setup.host_id.clone(),
        boot_id: setup.boot_id.clone(),
        limits: collection_limits(effective),
        max_pending_per_collector: usize::try_from(effective.queues.collection_batches)
            .unwrap_or(1),
        job_timeout_ns: ms_to_ns(u64::from(fast_ms)).saturating_mul(JOB_TIMEOUT_PERIODS),
    }
}

/// The history reads' bounds, from the configuration in effect.
fn history_settings(setup: &ManagerSetup, effective: &Config) -> HistorySettings {
    HistorySettings {
        max_inflight: usize::try_from(effective.queues.history_requests).unwrap_or(1),
        deadline_ms: effective.runtime.history_deadline_ms,
        max_points: effective.store.max_history_points,
        utc_offset_s: setup.facts.utc_offset_s,
        kept_on_disk: effective.store.archive_enabled,
    }
}

impl ControlCore {
    pub(crate) fn new(
        setup: ManagerSetup,
        ports: ManagerPorts,
        session: Session,
        shutdown: Arc<ShutdownSignal>,
    ) -> Self {
        let now = ports.clock.now_boot_ns();
        let effective = setup.effective_config.clone();
        let scheduler = SamplingScheduler::new(ports.adapters, &setup.adapters, &effective, now);
        let fast_ms = scheduler.effective_fast_interval_ms();
        let periods = scheduler.effective_periods();
        let process_ms = process_list_period_ms(&periods).unwrap_or_else(|| u64::from(fast_ms));
        let policy = QualityPolicyService::new(&effective, periods, setup.namespace);
        let ingestion = IngestionService::new(
            IngestionPorts {
                collectors: ports.collectors,
                state: ports.state,
                snapshots: ports.snapshots,
                registry: ports.collector_registry,
            },
            ingestion_settings(&setup, &effective, fast_ms),
        );
        let history = HistoryService::new(
            ports.history,
            Arc::clone(&ports.clock),
            &history_settings(&setup, &effective),
            fast_ms,
        );
        let process_history = ProcessHistoryLink::new(ports.process_history);
        let catalog = DeviceCatalog::new(setup.host_id, setup.boot_id, effective.store.max_sources);
        let config = ConfigurationService::new(
            ports.config,
            setup.saved_config,
            setup.effective_config,
            setup.value_origins,
            setup.config_file,
        );
        Self {
            hosts: HostTable::new(&setup.adapters),
            trends: ports.trends,
            process_period_ms: process_ms,
            process_history,
            followed: FollowedProcesses::default(),
            screen: Screen::new(session),
            presentation: PresentationService::new(
                ports.ledger.clone(),
                effective.runtime.max_projection_bytes,
            ),
            archive: ArchiveTracker::default(),
            overload: OverloadController::new(&effective.runtime, now),
            slowdowns: GpuSlowdowns::default(),
            slice: Duration::from_millis(u64::from(effective.runtime.control_slice_ms)),
            clock: ports.clock,
            logger: ports.logger,
            facts: setup.facts,
            catalog,
            policy,
            scheduler,
            ingestion,
            history,
            config,
            settings_waiting: VecDeque::new(),
            setting_saved: None,
            actor: setup.actor,
            stops: ports.stops,
            shutdown,
            ingress: ports.ingress,
            ledger: ports.ledger,
            timers: Timers {
                next_overload_ns: now,
                next_maintain_ns: now,
            },
            phase: Phase::Running,
        }
    }

    /// Per-iteration CPU budget of the control thread.
    pub(crate) const fn slice(&self) -> Duration {
        self.slice
    }

    pub(crate) fn now_boot_ns(&self) -> u64 {
        self.clock.now_boot_ns()
    }

    pub(crate) const fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Running)
    }

    pub(crate) const fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Finished)
    }

    pub(crate) fn shutdown_trigger(&self) -> ShutdownTrigger {
        ShutdownTrigger::new(Arc::clone(&self.shutdown))
    }

    /// The device catalog as of every later moment (D-140).
    pub(crate) fn catalog_reader(&self) -> Arc<dyn CatalogReader> {
        self.catalog.reader()
    }

    /// The control thread is gone (normally or by a panic): the screen may
    /// not keep waiting for it.
    pub(crate) fn release_screen(&self) {
        self.shutdown.request("manager stopped");
        self.screen.session().end();
    }

    /// The frame pacing in force: the viewer's frame rate for the current
    /// overload state, and whether a collection cycle is still committing.
    pub(crate) fn frame_pacing(&self) -> FramePacing {
        let fps = self.overload.max_fps(self.config.effective().viewer.fps);
        FramePacing {
            input_interval_ns: crate::projection::projection_interval_ns(
                self.overload.state() == dgxtop_core::view::OverloadState::Normal,
                fps,
            ),
            data_interval_ns: crate::projection::frame_interval_ns(fps),
            cycle_settling: self.ingestion.is_collecting()
                || self.scheduler.awaited_reads().next().is_some(),
        }
    }

    /// Earliest instant at which some timer or deadline needs the loop.
    pub(crate) fn next_deadline(&self) -> Option<u64> {
        let frame = self.screen.next_frame_ns(&self.frame_pacing());
        let draining = match &self.phase {
            Phase::Draining(draining) => Some(draining.deadline_ns),
            _ => None,
        };
        let running = self.is_running();
        [
            running.then(|| self.scheduler.next_deadline()).flatten(),
            running.then(|| self.ingestion.next_deadline()).flatten(),
            running.then(|| self.history.next_deadline()).flatten(),
            running.then_some(self.timers.next_overload_ns),
            running.then_some(self.timers.next_maintain_ns),
            running.then_some(frame),
            self.config.next_deadline(),
            draining,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Reads the groups the process table is built from once more, now
    /// (D-109): the procfs processes and the GPUs' process lists.
    fn reread_processes(&mut self) {
        let now = self.clock.now_boot_ns();
        for adapter in [adapters::PROCFS, adapters::NVML] {
            if let Ok(adapter_id) = AdapterId::new(adapter) {
                self.scheduler
                    .request_early_read(&adapter_id, groups::PROCESS, now);
            }
        }
    }

    /// Records a visible gap in the state.
    fn record_gap(&self, gap: GapRecord) {
        if self.ingestion.record_gap(gap).is_err() {
            self.logger.log(
                LogLevel::Warn,
                "manager.gaps",
                "gap not recorded: the store queue is full",
            );
        }
    }

    /// Re-publishes the policy after period or quality changes; new periods
    /// also set how long a process table's values hold in the process
    /// memory record (each table hands its period to the history).
    fn refresh_policy(&mut self) {
        let periods = self.scheduler.effective_periods();
        if let Some(process_ms) = process_list_period_ms(&periods) {
            self.process_period_ms = process_ms;
        }
        self.policy.update(self.config.effective(), periods);
    }
}

/// The period of the procfs process group, which rebuilds the process table.
fn process_list_period_ms(periods: &BTreeMap<String, u32>) -> Option<u64> {
    periods
        .get(&naming::period_key(adapters::PROCFS, groups::PROCESS))
        .map(|period| u64::from(*period))
}

#[cfg(test)]
mod tests;
