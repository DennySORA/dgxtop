//! `PresentationService` view building.
//!
//! Contract between the Manager control loop (which owns state and calls
//! [`build_view_model_measured`]) and the projection builders (pure functions over
//! immutable inputs). Builders never perform I/O and never block.

mod banners;
mod budget;
mod cell;
mod cpu;
mod disk;
mod gpu;
mod gpu_derived;
pub(crate) mod gpu_directory;
mod history;
mod history_charts;
mod index;
mod labels;
mod memory;
mod network;
mod ordering;
mod plan;
mod pressure;
mod process_shares;
mod processes;
mod reader;
mod run_history;
mod settings;
mod slowdown_banner;
#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests;

pub use crate::slowdown::GpuSlowdown;
pub use cell::build_metric_cell;
pub(crate) use history_charts::history_charts;
pub use plan::visible_modules;
pub(crate) use run_history::{ended_runs_kept, run_request};

use std::sync::Arc;

use dgxtop_core::canonical::{CatalogSnapshot, ImmutableSnapshot};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::config::{HeldByCommandLine, Settings};
use dgxtop_core::identity::ModuleId;
use dgxtop_core::metric::ids;
use dgxtop_core::naming::{adapters, entity};
use dgxtop_core::ports::TrendReader;
use dgxtop_core::process_model::ProcessHistoryModel;
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{
    DiskHistory, GpuView, HeaderView, HistoryView, HostStatus, IntervalView, ModuleViews,
    OverloadState, SessionState, ViewModel,
};

use banners::BannerFacts;
use gpu::{CardDetail, GpuEnvironment};
use gpu_directory::GpuDirectory;
use labels::note_text;
use plan::{ViewPlan, ViewportLayout};
use reader::MetricReader;
use settings::build_settings_view;

/// Static host facts shown in the header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostFacts {
    pub host_name: String,
    pub kernel: Option<String>,
    pub cpu_model: Option<String>,
    pub version: String,
    /// `Some("replay")` when running a replay fixture (simulated data).
    pub namespace_label: Option<String>,
    /// Local time's offset from UTC at startup, seconds east, for the
    /// times of the Process History (D-76).
    pub utc_offset_s: i32,
    /// Process actions reach every user's processes this run
    /// (`--any-user`, D-127), which the header says.
    pub any_user: bool,
    /// The login names of the host's users, by which process owners are
    /// named (D-138); empty where none is read, and owners keep their uids.
    pub users: UserNames,
}

/// The settings of this run.
#[derive(Debug, Clone, Copy)]
pub struct SettingsInputs<'a> {
    pub current: &'a Settings,
    pub held: HeldByCommandLine,
    /// Why their file could not be read or written.
    pub trouble: Option<&'a str>,
    /// Whether the GPUs are read now.
    pub reads_gpus: bool,
}

/// Everything a projection is built from (all immutable).
#[derive(Clone)]
pub struct PresentationContext<'a> {
    pub frame_revision: u64,
    pub now_boot_ns: u64,
    pub snapshot: &'a ImmutableSnapshot,
    pub catalog: &'a CatalogSnapshot,
    pub session: &'a SessionState,
    /// Terminal size reported by the session (columns, rows).
    pub viewport: (u16, u16),
    pub settings: SettingsInputs<'a>,
    /// Largest projection.
    pub max_bytes: u32,
    pub hosts: &'a [HostStatus],
    pub intervals: &'a [IntervalView],
    pub overload: OverloadState,
    /// What the session's view draws of the Overview History; `None` for a
    /// view that draws none.
    pub history: Option<Arc<HistoryView>>,
    /// Whether that history is kept on disk, and why not when it failed.
    pub disk_history: &'a DiskHistory,
    /// The state's short trends (D-99).
    pub trends: &'a dyn TrendReader,
    /// The GPU process runs and colors the history's process actor
    /// published (D-64, D-76, D-79).
    pub processes: &'a ProcessHistoryModel,
    pub facts: &'a HostFacts,
    /// The GPUs their driver slows down now or did a moment ago (D-146).
    pub slowdowns: &'a [GpuSlowdown],
}

impl std::fmt::Debug for PresentationContext<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PresentationContext")
            .finish_non_exhaustive()
    }
}

/// Builds the header shown on every view.
fn build_header(context: &PresentationContext<'_>, reader: &MetricReader<'_>) -> HeaderView {
    let settings = context.settings.current;
    let healthy = context
        .hosts
        .iter()
        .filter(|host| host.state == dgxtop_core::view::HostState::Healthy)
        .count();
    HeaderView {
        host_name: context.facts.host_name.clone(),
        kernel: context.facts.kernel.clone(),
        uptime_s: Some(context.now_boot_ns / 1_000_000_000),
        version: context.facts.version.clone(),
        namespace_label: context.facts.namespace_label.clone(),
        overload: context.overload,
        configured_interval_ms: settings.interval_ms,
        effective_interval_ms: context
            .intervals
            .iter()
            .map(|interval| interval.effective_ms)
            .min()
            .unwrap_or(settings.interval_ms),
        hosts_healthy: u32::try_from(healthy).unwrap_or(u32::MAX),
        hosts_total: u32::try_from(context.hosts.len()).unwrap_or(u32::MAX),
        read_only: settings.actions.read_only || !settings.actions.enabled,
        any_user: context.facts.any_user,
        theme: settings.theme,
        total_power: reader.cell(ids::HOST_POWER_TOTAL, entity::HOST, entity::SCOPE_HOST),
    }
}

/// Builds one immutable projection for one session.
///
/// Only the modules visible in the session's view (and enabled) are filled,
/// and the result is kept within `max_bytes`. Returns it with the size it is
/// accounted at ([`ViewModel::accounted_bytes`]), so the caller can size its
/// byte permit without measuring the projection a second time.
#[must_use]
pub fn build_view_model_measured(context: &PresentationContext<'_>) -> (ViewModel, usize) {
    let settings = context.settings.current;
    let plan = ViewPlan::new(context.session.view, &settings.enabled_modules);
    let layout = ViewportLayout::new(context.viewport);
    let reader = MetricReader::new(context.snapshot, context.catalog, context.now_boot_ns)
        .with_trends(context.trends);
    let directory = GpuDirectory::new(context.catalog, *reader.index());
    let inputs = ModuleInputs {
        reader: &reader,
        directory: &directory,
        processes: context.processes,
        layout,
    };
    let facts = BannerFacts {
        disabled_in_view: plan.disabled(),
        conflict_count: banners::count_conflicts(context.snapshot),
    };
    let mut model = ViewModel {
        frame_revision: context.frame_revision,
        snapshot_revision: context.snapshot.revision,
        generated_boot_ns: context.now_boot_ns,
        header: build_header(context, &reader),
        session: context.session.clone(),
        modules: build_modules(context, &plan, &inputs),
        banners: banners::build_banners(context, &facts),
        settings: settings.clone(),
        held: context.settings.held,
        settings_trouble: context.settings.trouble.map(note_text),
        enabled_modules: settings
            .enabled_modules
            .iter()
            .filter_map(|module| ModuleId::new(module.as_str()).ok())
            .collect(),
        folded: settings.folded.clone(),
        permit: None,
    };
    let max_bytes = usize::try_from(context.max_bytes).unwrap_or(usize::MAX);
    let size = budget::fit_projection(&mut model, max_bytes);
    (model, size)
}

/// Shared, read-only inputs of the module builders of one projection.
struct ModuleInputs<'a> {
    reader: &'a MetricReader<'a>,
    directory: &'a GpuDirectory<'a>,
    /// The GPU processes' colors and runs.
    processes: &'a ProcessHistoryModel,
    layout: ViewportLayout,
}

fn build_modules(
    context: &PresentationContext<'_>,
    plan: &ViewPlan,
    inputs: &ModuleInputs<'_>,
) -> ModuleViews {
    let reader = inputs.reader;
    let layout = inputs.layout;
    let settings = context.settings.current;
    let mut modules = ModuleViews::default();
    if plan.shows(plan::CPU) {
        let model = context.facts.cpu_model.as_deref();
        modules.cpu = Some(Arc::new(cpu::build_cpu_view(
            reader,
            model,
            layout.chart_points(),
        )));
    }
    if plan.shows(plan::GPU) {
        modules.gpu = Some(Arc::new(build_gpu(context, inputs)));
    }
    if plan.shows(plan::MEMORY) {
        // The used chart spans the wider top panel (D-43).
        modules.memory = Some(Arc::new(memory::build_memory_view(
            reader,
            inputs.directory,
            inputs.processes,
            layout.chart_points(),
        )));
    }
    if plan.shows(plan::DISK) {
        modules.disk = Some(Arc::new(disk::build_disk_view(
            reader,
            layout.half_chart_points(),
        )));
    }
    if plan.shows(plan::NETWORK) {
        modules.network = Some(Arc::new(network::build_network_view(
            reader,
            settings.network_max_visible,
            layout.half_chart_points(),
        )));
    }
    if plan.shows(plan::PROCESSES) {
        modules.processes = Some(Arc::new(processes::build_processes_view(
            &context.snapshot.process_table,
            &processes::RowNames {
                directory: inputs.directory,
                colors: inputs.processes,
                users: &context.facts.users,
            },
        )));
    }
    if plan.shows(plan::HISTORY) {
        modules.history.clone_from(&context.history);
        let opened = run_request(context.session, context.viewport);
        modules.process_history = Some(Arc::new(run_history::build_process_history_view(
            &run_history::RunHistoryInputs {
                model: inputs.processes,
                opened: opened.as_ref(),
                utc_offset_s: context.facts.utc_offset_s,
                bar: context.session.process_bar,
                scales: &run_history::RunScales::read(reader, inputs.directory),
                gpu_names: &run_history::gpu_names(inputs.directory),
                users: &context.facts.users,
                filter: &context.session.filter,
            },
        )));
    }
    if plan.shows(plan::SETTINGS) {
        modules.settings = Some(Arc::new(build_settings_view(settings, context.hosts)));
    }
    modules
}

/// The Overview charts each card's utilization; the GPU view tells
/// everything of each, with the power the history recorded where it scales
/// the power bar (D-118).
fn build_gpu(context: &PresentationContext<'_>, inputs: &ModuleInputs<'_>) -> GpuView {
    let layout = inputs.layout;
    let detail = if context.session.view == ViewKind::GpuDetail {
        CardDetail {
            utilization_points: 0,
            power_points: layout.chart_points(),
            deep: true,
        }
    } else {
        CardDetail {
            utilization_points: layout.gpu_summary_points(inputs.directory.gpus().len()),
            power_points: 0,
            deep: false,
        }
    };
    let environment = GpuEnvironment {
        nvml_status: context
            .hosts
            .iter()
            .find(|host| host.adapter_id == adapters::NVML),
        gpu_enabled: context.settings.reads_gpus,
    };
    let mut view = gpu::build_gpu_view(inputs.reader, inputs.directory, environment, detail);
    if let Some(history) = &context.history {
        gpu::add_recorded_power(&mut view, history);
    }
    view
}
