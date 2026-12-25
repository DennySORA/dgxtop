//! From what is known at one moment to what the screen draws: pure functions
//! that read no file, no store and no clock.
//!
//! Only what the shown view draws is worked out. A device's own words are
//! cleaned on this way, once ([`labels`]).

mod banners;
mod cells;
mod cpu;
mod disk;
mod fans;
mod gpu;
mod gpus;
mod history_charts;
mod labels;
mod memory;
mod network;
mod pressure;
mod processes;
mod ranking;
mod runs;
mod slowdown_banner;
mod system;
#[cfg(test)]
pub(crate) mod testkit;

use std::sync::Arc;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::config::OverviewPanel;
use dgxtop_core::entity::HOST;
use dgxtop_core::metric::Metric;
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail};
use dgxtop_core::reading::AdapterId;
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{
    DiskHistory, GpuView, HeaderView, HistoryView, ModuleViews, ReaderStatus, SessionState,
    SettingsView, ViewModel,
};
use dgxtop_state::Trends;

use self::cells::Cells;
use self::gpu::Depth;
use self::labels::{label_text, note_text};
pub(crate) use self::runs::{ended_runs, run_request};
use crate::history::ChartSpec;
use crate::settings::RunSettings;
use crate::slowdown::GpuSlowdown;

/// Everything a model is made of.
#[derive(Clone, Copy)]
pub(crate) struct Moment<'a> {
    /// Counts the models.
    pub(crate) revision: u64,
    pub(crate) now_ns: u64,
    pub(crate) snapshot: &'a Snapshot,
    pub(crate) trends: &'a Trends,
    pub(crate) readers: &'a [ReaderStatus],
    /// The GPUs their driver slows down, or did a moment ago (D-146).
    pub(crate) slowdowns: &'a [GpuSlowdown],
    pub(crate) session: &'a SessionState,
    /// Of the terminal: a chart gets a point for each at most.
    pub(crate) columns: u16,
    pub(crate) settings: &'a RunSettings,
    /// What the shown view draws of the history.
    pub(crate) history: Option<&'a Arc<HistoryView>>,
    pub(crate) disk_history: &'a DiskHistory,
    pub(crate) processes: &'a ProcessHistoryModel,
    pub(crate) opened_run: Option<&'a RunDetail>,
    /// Who owns a process (D-138).
    pub(crate) users: &'a UserNames,
    /// Local time's offset from UTC, seconds east.
    pub(crate) utc_offset_s: i32,
}

impl<'a> Moment<'a> {
    const fn cells(&self) -> Cells<'a> {
        Cells {
            snapshot: self.snapshot,
            trends: self.trends,
            now_ns: self.now_ns,
        }
    }

    /// The readers in trouble.
    fn unwell(&self) -> impl Iterator<Item = &'a ReaderStatus> {
        let readers = self.readers.iter();
        readers.filter(|reader| reader.state.is_unwell())
    }
}

pub(crate) fn view_model(moment: &Moment<'_>) -> ViewModel {
    let cells = moment.cells();
    ViewModel {
        frame_revision: moment.revision,
        generated_boot_ns: moment.now_ns,
        header: header(moment, &cells),
        session: moment.session.clone(),
        modules: modules(moment, &cells),
        banners: banners::banners(moment),
        settings: moment.settings.current().clone(),
        held: moment.settings.held(),
        settings_trouble: moment.settings.trouble().map(note_text),
        finished: runs::finished_runs(moment.processes),
    }
}

/// The series of the history the shown view draws; `shown` are the ones it
/// draws now.
pub(crate) fn charts(
    snapshot: &Snapshot,
    trends: &Trends,
    now_ns: u64,
    view: ViewKind,
    shown: &[ChartSpec],
) -> Vec<ChartSpec> {
    let cells = Cells {
        snapshot,
        trends,
        now_ns,
    };
    match view {
        ViewKind::GpuDetail => history_charts::unlimited_power(&cells),
        _ => history_charts::history_charts(&cells, shown),
    }
}

fn header(moment: &Moment<'_>, cells: &Cells<'_>) -> HeaderView {
    let host = &moment.snapshot.host;
    let unwell = moment.unwell();
    HeaderView {
        host_name: label_text(&host.name),
        kernel: host.kernel.as_deref().map(label_text),
        // The clock is this machine's, whose boot a recording is not of.
        uptime_s: (!host.is_replay).then_some(moment.now_ns / NANOS_PER_SECOND),
        is_replay: host.is_replay,
        unwell: unwell
            .map(|reader| (reader.adapter, reader.state))
            .collect(),
        total_power: cells.cell(Metric::HostPowerTotal, HOST),
    }
}

fn modules(moment: &Moment<'_>, cells: &Cells<'_>) -> ModuleViews {
    let nothing = ModuleViews::default();
    match moment.session.view {
        ViewKind::Overview => overview(moment, cells),
        ViewKind::GpuDetail => ModuleViews {
            gpu: Some(Arc::new(gpus_view(moment, cells))),
            ..nothing
        },
        ViewKind::History => ModuleViews {
            history: moment.history.cloned(),
            process_history: Some(Arc::new(runs::runs_view(moment, cells))),
            ..nothing
        },
        ViewKind::System => ModuleViews {
            system: Some(Arc::new(system::system_view(
                cells,
                usize::from(moment.columns),
            ))),
            ..nothing
        },
        ViewKind::Settings => ModuleViews {
            settings: Some(Arc::new(settings_view(moment.readers))),
            ..nothing
        },
    }
}

/// The panels the owner lets the Overview show. The charts of the CPU, the
/// GPUs and the RAM are as wide as the terminal, those of the disk and the
/// network stand side by side (D-43).
fn overview(moment: &Moment<'_>, cells: &Cells<'_>) -> ModuleViews {
    let width = usize::from(moment.columns);
    let half = width / 2;
    let settings = moment.settings.current();
    let mut modules = ModuleViews::default();
    if settings.shows(OverviewPanel::Cpu) {
        modules.cpu = Some(Arc::new(cpu::cpu_view(cells, width)));
    }
    if settings.shows(OverviewPanel::Gpu) {
        modules.gpu = Some(Arc::new(gpus_view(moment, cells)));
    }
    if settings.shows(OverviewPanel::Memory) {
        let memory = memory::memory_view(cells, moment.processes, width);
        modules.memory = Some(Arc::new(memory));
    }
    if settings.shows(OverviewPanel::Disk) {
        modules.disk = Some(Arc::new(disk::disk_view(cells, half)));
    }
    if settings.shows(OverviewPanel::Network) {
        let network = network::network_view(cells, settings.network_max_visible, half);
        modules.network = Some(Arc::new(network));
    }
    if settings.shows(OverviewPanel::Processes) {
        let processes = processes::processes_view(moment.snapshot, moment.processes, moment.users);
        modules.processes = Some(Arc::new(processes));
    }
    modules
}

fn gpus_view(moment: &Moment<'_>, cells: &Cells<'_>) -> GpuView {
    if !moment.settings.current().gpu_enabled {
        return gpu::gpus_not_read();
    }
    let points = usize::from(moment.columns);
    let depth = match moment.session.view {
        ViewKind::GpuDetail => Depth::Everything { points },
        _ => Depth::Card { points },
    };
    let mut readers = moment.readers.iter();
    let nvml = readers.find(|reader| reader.adapter == AdapterId::Nvml);
    let mut view = gpu::gpu_view(cells, nvml, depth);
    if let Some(history) = moment.history {
        gpu::add_recorded_power(&mut view, history);
    }
    view
}

fn settings_view(readers: &[ReaderStatus]) -> SettingsView {
    let cleaned = |reader: &ReaderStatus| ReaderStatus {
        detail: reader.detail.as_deref().map(note_text),
        ..reader.clone()
    };
    SettingsView {
        readers: readers.iter().map(cleaned).collect(),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::commands::Setting;
    use dgxtop_core::entity::{Entity, EntityKind, SCOPE_HOST, attributes};
    use dgxtop_core::testing::{add, measured, put};
    use dgxtop_core::view::{BannerLevel, ReaderState};

    use super::testkit::Stage;
    use super::*;

    fn filled(model: &ViewModel) -> Vec<&'static str> {
        let modules = &model.modules;
        let filled = [
            ("cpu", modules.cpu.is_some()),
            ("gpu", modules.gpu.is_some()),
            ("memory", modules.memory.is_some()),
            ("disk", modules.disk.is_some()),
            ("network", modules.network.is_some()),
            ("processes", modules.processes.is_some()),
            ("history", modules.history.is_some()),
            ("runs", modules.process_history.is_some()),
            ("system", modules.system.is_some()),
            ("settings", modules.settings.is_some()),
        ];
        let filled = filled.into_iter().filter(|(_, is_filled)| *is_filled);
        filled.map(|(name, _)| name).collect()
    }

    fn reader(adapter: AdapterId, state: ReaderState) -> ReaderStatus {
        ReaderStatus {
            state,
            ..ReaderStatus::starting(adapter)
        }
    }

    /// Nothing is worked out for a panel that is not on the screen.
    #[test]
    fn a_view_gets_what_it_shows_and_no_more() {
        let mut stage = Stage::new();
        let shown = |stage: &Stage| filled(&view_model(&stage.moment()));
        let panels = ["cpu", "gpu", "memory", "disk", "network", "processes"];
        assert_eq!(shown(&stage), panels);
        for hidden in [OverviewPanel::Gpu, OverviewPanel::Network] {
            stage.settings.change(&Setting::Panel(hidden, false));
        }
        assert_eq!(shown(&stage), ["cpu", "memory", "disk", "processes"]);
        for (view, expected) in [
            (ViewKind::GpuDetail, "gpu"),
            (ViewKind::History, "runs"),
            (ViewKind::System, "system"),
            (ViewKind::Settings, "settings"),
        ] {
            stage.session.view = view;
            assert_eq!(shown(&stage), [expected]);
        }
    }

    /// The header has the host's power on every view (D-106) and names the
    /// readers in trouble.
    #[test]
    fn the_header_tells_the_host_on_every_view() {
        let mut stage = Stage::new();
        let power = Metric::HostPowerTotal;
        put(
            &mut stage.snapshot,
            power,
            HOST,
            SCOPE_HOST,
            measured(152.5, 1),
        );
        stage.readers = vec![
            reader(AdapterId::Procfs, ReaderState::Healthy),
            reader(AdapterId::Hwmon, ReaderState::Failing),
            reader(AdapterId::Nvml, ReaderState::Stuck),
        ];
        for view in ViewKind::ALL {
            stage.session.view = view;
            let header = view_model(&stage.moment()).header;
            assert_eq!(header.total_power.value_f64(), Some(152.5), "{view:?}");
            assert_eq!(header.uptime_s, Some(90));
            let unwell = [
                (AdapterId::Hwmon, ReaderState::Failing),
                (AdapterId::Nvml, ReaderState::Stuck),
            ];
            assert_eq!(header.unwell, unwell);
        }
        stage.snapshot.host.is_replay = true;
        assert_eq!(view_model(&stage.moment()).header.uptime_s, None);
    }

    /// The worst comes first.
    #[test]
    fn the_banners_tell_what_is_wrong() {
        let mut stage = Stage::new();
        stage.disk_history = DiskHistory::Failed("disk full".to_owned());
        stage.readers = vec![
            reader(AdapterId::Hwmon, ReaderState::Restarting),
            reader(AdapterId::Nvml, ReaderState::Stuck),
        ];
        let told = |stage: &Stage| -> Vec<(BannerLevel, String)> {
            let banners = view_model(&stage.moment()).banners.into_iter();
            banners.map(|banner| (banner.level, banner.text)).collect()
        };
        let row = |level, text: &str| (level, text.to_owned());
        let history = row(
            BannerLevel::Error,
            "history is not saved: disk full; it is kept in memory only",
        );
        let nvml = row(BannerLevel::Error, "nvml: hangs in the kernel");
        let hwmon = row(BannerLevel::Warning, "hwmon: broke, starts again soon");
        assert_eq!(told(&stage), [history, nvml, hwmon]);
    }

    /// The GPUs may stand in the snapshot for a moment after they were
    /// turned off.
    #[test]
    fn gpus_that_are_turned_off_are_not_shown() {
        let mut stage = Stage::new();
        let gpu = Entity::new("gpu:GPU-a", EntityKind::Gpu, "RTX");
        add(&mut stage.snapshot, gpu.with(attributes::NVML_INDEX, "0"));
        let gpus = |stage: &Stage| view_model(&stage.moment()).modules.gpu.unwrap();
        assert_eq!(gpus(&stage).cards.len(), 1);
        stage.settings.change(&Setting::GpuEnabled(false));
        assert_eq!(gpus(&stage).cards, []);
        assert!(gpus(&stage).unavailable_reason.is_some());
    }
}
