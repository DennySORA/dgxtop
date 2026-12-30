//! What the history's chart pages draw (D-50, D-148): panels, each a title
//! over one strip per series, all on the window's time axis.
//!
//! The Overview History tells when the whole machine was busy
//! ([`machine_panels`]): the CPU and the memory (against 100 % and the RAM
//! total), what all of it drew ([`machines_power`]), the disk's read and
//! write and the interface's receive and transmit rates (two strips on one
//! scale). Which part it was and why, its heat, its power and who waited for
//! memory, the System view tells of the same time (D-191).
//!
//! The GPU History is one GPU ([`gpu_panels`]), the one picked on a host of
//! several (D-107): its utilization, with the share of time its memory was
//! read or written under it, its memory in use, its temperature, with its
//! fan's speed under it, and its power, each against its own scale. A
//! companion strip that stayed at zero over the whole window (a fan that
//! never turned, GB10's memory activity) is left out: no chart stands
//! empty. All GPUs together are compared (D-173): the same four panels, each
//! with a strip for every GPU and without companions.

use dgxtop_core::config::Settings;
use dgxtop_core::entity::gpu_with_model;
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::Unit;
use dgxtop_core::view::{HistoryChartKind as Kind, HistoryChartView, HistoryView};
use ratatui::text::Span;

use super::strip::{Paint, Strip};
use crate::format::{clean, format_value};
use crate::theme::ThemePalette;

/// A titled group of strips.
#[derive(Debug, Clone)]
pub(super) struct Panel<'a> {
    pub(super) title: String,
    /// One a series; none while the panel is folded away (D-114).
    pub(super) strips: Vec<Strip<'a>>,
    /// What its key folds (`config::FOLDABLE_PANELS`). The panels of a run
    /// stay.
    pub(super) fold: Option<&'static str>,
}

impl<'a> Panel<'a> {
    pub(super) fn new(title: &str, strips: Vec<Strip<'a>>) -> Self {
        Self {
            title: title.to_owned(),
            strips,
            fold: None,
        }
    }

    /// `Disk · nvme0n1`: with what it is of, or its scale, in its title.
    pub(super) fn of(mut self, detail: Option<String>) -> Self {
        if let Some(detail) = detail {
            self.title = format!("{} · {detail}", self.title);
        }
        self
    }

    /// `GPU temperature and fan`: with `strips` under its own.
    fn and(mut self, name: &str, strips: Vec<Strip<'a>>) -> Self {
        if !strips.is_empty() {
            self.title = format!("{} and {name}", self.title);
            self.strips.extend(strips);
        }
        self
    }
}

/// `panels` in `rows` rows of bands: one with more strips than those hold
/// goes on in another of its title, which names a strip that is alone there.
pub(super) fn cut_to_fit(panels: Vec<Panel<'_>>, rows: u16) -> Vec<Panel<'_>> {
    let most = usize::from(rows).saturating_sub(1).max(1);
    let mut cut = Vec::with_capacity(panels.len());
    for mut panel in panels {
        if panel.strips.len() <= most {
            cut.push(panel);
            continue;
        }
        while !panel.strips.is_empty() {
            let rest = panel.strips.split_off(most.min(panel.strips.len()));
            let strips = std::mem::replace(&mut panel.strips, rest);
            let title = match strips.as_slice() {
                [alone] => format!("{} · {}", panel.title, alone.label.content.trim()),
                _ => panel.title.clone(),
            };
            cut.push(Panel {
                title,
                strips,
                ..panel
            });
        }
    }
    cut
}

/// The Overview History's panels: what is the same whichever GPU is looked
/// at (D-148), of the whole machine.
pub(super) fn machine_panels<'a>(
    history: &'a HistoryView,
    settings: &Settings,
    theme: &ThemePalette,
) -> Vec<Panel<'a>> {
    let charts: Vec<&HistoryChartView> = history.charts.iter().collect();
    let strips = |kinds: &[(Kind, &str)]| strips_of(&charts, kinds, theme);
    let first = |kind| charts.iter().find(|chart| chart.kind == kind);
    let device = |kind| first(kind).map(|chart| clean(&chart.subject));

    let ram = first(Kind::MemoryUsed).and_then(|chart| chart.scale_max);
    let memory = Panel::new("Memory used", strips(&[(Kind::MemoryUsed, "")]));
    let disk = [(Kind::DiskRead, "read"), (Kind::DiskWrite, "write")];
    let network = [(Kind::NetworkReceive, "rx"), (Kind::NetworkTransmit, "tx")];
    let cpu = strips(&[(Kind::CpuUtilization, "")]);
    shown(
        [
            ("history.cpu", Panel::new("CPU utilization", cpu)),
            (
                "history.memory",
                memory.of(ram.map(|bytes| format_value(bytes, Unit::Bytes))),
            ),
            ("history.host_power", machines_power(&charts, theme)),
            (
                "history.disk",
                Panel::new("Disk", strips(&disk)).of(device(Kind::DiskRead)),
            ),
            (
                "history.network",
                Panel::new("Network", strips(&network)).of(device(Kind::NetworkReceive)),
            ),
        ],
        settings,
    )
}

/// What the CPU and the GPUs draw together. Where nothing was told of that
/// in the time shown the CPU's stands for it, else each GPU's: a part is not
/// the whole, and the title says whose it is (D-106).
fn machines_power<'a>(charts: &[&'a HistoryChartView], theme: &ThemePalette) -> Panel<'a> {
    let of = |kind| strips_of(charts, &[(kind, "")], theme);
    let each_gpu = of(Kind::GpuPower);
    let gpus = if each_gpu.len() == 1 { "GPU" } else { "GPUs" };
    let known = [
        (format!("CPU + {gpus}"), of(Kind::TotalPower)),
        ("CPU".to_owned(), of(Kind::CpuPower)),
        (gpus.to_owned(), each_gpu),
    ];
    let known = known.into_iter().filter(|(_, strips)| !strips.is_empty());
    let is_untold = |strips: &[Strip<'_>]| strips.iter().all(|strip| strip.peak.is_none());
    let first = known.min_by_key(|(_, strips)| is_untold(strips));
    let (whose, strips) = first.unwrap_or_default();
    Panel::new("Power", strips).of(Some(whose))
}

/// The GPU History's panels: everything on the page is `gpu`'s (D-148), or
/// of every GPU (D-173).
pub(super) fn gpu_panels<'a>(
    history: &'a HistoryView,
    gpu: Option<&EntityId>,
    settings: &Settings,
    theme: &ThemePalette,
) -> Vec<Panel<'a>> {
    let is_shown = |chart: &&HistoryChartView| gpu.is_none_or(|gpu| chart.series.entity == *gpu);
    let charts: Vec<_> = history.charts.iter().filter(is_shown).collect();
    let panel = |title, kind, label| Panel::new(title, strips_of(&charts, &[(kind, label)], theme));
    // What never left zero is left out (module docs).
    let companion = |kind, label| {
        let mut strips = strips_of(&charts, &[(kind, label)], theme);
        strips.retain(|strip| gpu.is_some() && strip.peak.is_some_and(|peak| peak > 0.0));
        strips
    };
    shown(
        [
            (
                "history.gpu_utilization",
                panel("GPU utilization", Kind::GpuUtilization, "util")
                    .and("memory busy", companion(Kind::GpuMemoryActivity, "busy")),
            ),
            (
                "history.gpu_memory",
                panel("GPU memory", Kind::GpuMemory, "used"),
            ),
            (
                "history.gpu_thermal",
                panel("GPU temperature", Kind::GpuTemperature, "temp")
                    .and("fan", companion(Kind::GpuFanSpeed, "fan")),
            ),
            (
                "history.gpu_power",
                panel("GPU power", Kind::GpuPower, "draw"),
            ),
        ],
        settings,
    )
}

/// The panels that have a series, each with what folds it; the folded ones
/// first and without their strips (D-114).
fn shown<'a, const PANELS: usize>(
    panels: [(&'static str, Panel<'a>); PANELS],
    settings: &Settings,
) -> Vec<Panel<'a>> {
    let mut shown = Vec::with_capacity(PANELS);
    for (fold, mut panel) in panels {
        if panel.strips.is_empty() {
            continue;
        }
        if settings.folds(fold) {
            panel.strips.clear();
        }
        panel.fold = Some(fold);
        shown.push(panel);
    }
    shown.sort_by_key(|panel| !panel.strips.is_empty());
    shown
}

/// A strip for each of `charts` of the `kinds`, in their order: under the
/// label given, or its device's (`GPU 0`, `CPU 1`) where that is empty or
/// several are of the kind.
pub(super) fn strips_of<'a>(
    charts: &[&'a HistoryChartView],
    kinds: &[(Kind, &str)],
    theme: &ThemePalette,
) -> Vec<Strip<'a>> {
    let mut strips = Vec::new();
    for (kind, label) in kinds {
        let of_kind = charts.iter().filter(|chart| chart.kind == *kind);
        let several = of_kind.clone().count() > 1;
        strips.extend(of_kind.map(|chart| {
            let device = clean(&chart.subject);
            let device = device.split(" · ").next().unwrap_or_default();
            let of_device = several || label.is_empty();
            strip_of(chart, if of_device { device } else { label }, theme)
        }));
    }
    strips
}

fn strip_of<'a>(chart: &'a HistoryChartView, label: &str, theme: &ThemePalette) -> Strip<'a> {
    let color = theme.gpu_label_color(&chart.subject);
    let (paint, scale) = match chart.kind {
        Kind::DiskRead | Kind::NetworkReceive => (Paint::One(theme.success), None),
        Kind::DiskWrite => (Paint::One(theme.warning), None),
        Kind::NetworkTransmit => (Paint::One(theme.accent), None),
        _ => Paint::up_to(
            chart.scale_max,
            chart.peak,
            chart.unit,
            color.unwrap_or(theme.primary),
        ),
    };
    let joules = chart.mean.map(|watts| watts * chart.held_s);
    Strip {
        label: Span::styled(
            label.to_owned(),
            theme.gpu_style(&chart.subject, theme.title_style()),
        ),
        means: &chart.means,
        parts: &chart.parts,
        unit: chart.unit,
        paint,
        scale,
        mean: chart.mean,
        peak: chart.peak,
        // The mean power times the time it holds (D-99).
        energy: joules.filter(|_| chart.kind.is_power()),
    }
}

/// A GPU the history charts (D-107).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryGpu {
    pub(crate) entity_id: EntityId,
    /// `GPU 0 · RTX 5080`: its label and short model (D-122).
    pub(crate) name: String,
}

/// The GPUs the history charts, in the order of their charts.
pub(crate) fn history_gpus(history: &HistoryView) -> Vec<HistoryGpu> {
    let mut gpus: Vec<HistoryGpu> = Vec::new();
    for chart in history.charts.iter().filter(|chart| is_gpu(chart.kind)) {
        let entity_id = &chart.series.entity;
        if gpus.iter().any(|known| known.entity_id == *entity_id) {
            continue;
        }
        let subject = clean(&chart.subject);
        let (label, model) = subject.split_once(" · ").unwrap_or((&subject, ""));
        gpus.push(HistoryGpu {
            entity_id: entity_id.clone(),
            name: gpu_with_model(label, model),
        });
    }
    gpus
}

const fn is_gpu(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::GpuUtilization
            | Kind::GpuMemoryActivity
            | Kind::GpuMemory
            | Kind::GpuTemperature
            | Kind::GpuFanSpeed
            | Kind::GpuPower
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{GIB, history_view};

    fn folded(ids: &[&'static str]) -> Settings {
        Settings {
            folded: ids.to_vec(),
            ..Settings::default()
        }
    }

    /// The Overview History's panels, all open.
    fn machine(history: &HistoryView) -> Vec<Panel<'_>> {
        machine_panels(history, &folded(&[]), ThemePalette::dark())
    }

    /// The GPU History's of the GPU `index`, all open.
    fn of_gpu(history: &HistoryView, index: usize) -> Vec<Panel<'_>> {
        let gpu = &history_gpus(history)[index].entity_id;
        gpu_panels(history, Some(gpu), &folded(&[]), ThemePalette::dark())
    }

    fn titles<'a>(panels: &'a [Panel<'_>]) -> Vec<&'a str> {
        panels.iter().map(|panel| panel.title.as_str()).collect()
    }

    fn labels<'a>(panel: &'a Panel<'_>) -> Vec<&'a str> {
        let strips = panel.strips.iter();
        strips.map(|strip| &*strip.label.content).collect()
    }

    fn folds(panels: &[Panel<'_>]) -> Vec<&'static str> {
        panels.iter().filter_map(|panel| panel.fold).collect()
    }

    /// The panel `fold` folds.
    fn panel_of<'a, 'b>(panels: &'a [Panel<'b>], fold: &str) -> &'a Panel<'b> {
        let mut panels = panels.iter();
        panels.find(|panel| panel.fold == Some(fold)).unwrap()
    }

    /// A chart like `template` of another series.
    fn chart_of(
        template: &HistoryChartView,
        kind: Kind,
        subject: &str,
        unit: Unit,
        (scale_max, peak): (Option<f64>, f64),
    ) -> HistoryChartView {
        HistoryChartView {
            kind,
            subject: subject.to_owned(),
            unit,
            scale_max,
            peak: Some(peak),
            mean: Some(peak / 4.0),
            ..template.clone()
        }
    }

    /// The charts of `kind`.
    fn charts_of(history: &mut HistoryView, kind: Kind) -> Vec<&mut HistoryChartView> {
        let charts = history.charts.iter_mut();
        charts.filter(|chart| chart.kind == kind).collect()
    }

    /// The Overview History tells when the whole machine was busy, with a
    /// chart for each kind of work and no panel of one GPU (D-148, D-191).
    #[test]
    fn the_overview_history_is_the_whole_machine() {
        let theme = ThemePalette::dark();
        let history = history_view();
        let panels = machine(&history);
        assert_eq!(
            titles(&panels),
            [
                "CPU utilization",
                "Memory used · 64.0 GiB",
                "Power · GPUs",
                "Disk · nvme0n1",
                "Network · enp1s0"
            ]
        );
        assert_eq!(
            folds(&panels),
            [
                "history.cpu",
                "history.memory",
                "history.host_power",
                "history.disk",
                "history.network"
            ]
        );
        assert_eq!(labels(&panels[2]), ["GPU 0", "GPU 1"]);
        // A device's two rates have the overview's colors and no scale of
        // their own.
        let rates = |panel: &Panel<'_>| -> Vec<_> {
            let strips = panel.strips.iter();
            strips.map(|strip| (strip.paint, strip.scale)).collect()
        };
        assert_eq!(labels(&panels[3]), ["read", "write"]);
        let [read, write, sent] = [theme.success, theme.warning, theme.accent].map(Paint::One);
        assert_eq!(rates(&panels[3]), [(read, None), (write, None)]);
        assert_eq!(labels(&panels[4]), ["rx", "tx"]);
        assert_eq!(rates(&panels[4]), [(read, None), (sent, None)]);
    }

    /// The GPU History is one GPU (D-107, D-148): every strip on the page is
    /// that GPU's, against its own scale (its framebuffer, its limit), so
    /// switching the GPU changes all of them.
    #[test]
    fn the_gpu_history_is_one_gpu() {
        let history = history_view();
        let gpus = history_gpus(&history);
        let names: Vec<&str> = gpus.iter().map(|gpu| gpu.name.as_str()).collect();
        assert_eq!(names, ["GPU 0 · GB10", "GPU 1 · GB10"]);
        for (index, gpu) in gpus.iter().enumerate() {
            let panels = of_gpu(&history, index);
            assert_eq!(
                titles(&panels),
                [
                    "GPU utilization",
                    "GPU memory",
                    "GPU temperature",
                    "GPU power"
                ]
            );
            assert_eq!(
                folds(&panels),
                [
                    "history.gpu_utilization",
                    "history.gpu_memory",
                    "history.gpu_thermal",
                    "history.gpu_power"
                ]
            );
            let charts = history.charts.iter();
            let its: Vec<_> = charts
                .filter(|chart| chart.series.entity == gpu.entity_id)
                .map(|chart| chart.means.as_ptr())
                .collect();
            for panel in &panels {
                assert_eq!(panel.strips.len(), 1, "{}", panel.title);
                assert!(its.contains(&panel.strips[0].means.as_ptr()));
            }
        }
        let memory = |index| of_gpu(&history, index)[1].strips[0].scale;
        assert_eq!(memory(0), Some(80.0 * GIB));
        assert_eq!(memory(1), Some(64.0 * GIB));
    }

    /// All GPUs side by side (D-173): the panels one GPU has, each with a
    /// strip for every GPU in its name and color and against its own scale.
    #[test]
    fn the_gpu_overview_compares_the_gpus() {
        let theme = ThemePalette::dark();
        let mut history = history_view();
        let busy = charts_of(&mut history, Kind::GpuUtilization)[0].clone();
        let subject = busy.subject.clone();
        let companion = (Some(100.0), 40.0);
        let companion = chart_of(
            &busy,
            Kind::GpuMemoryActivity,
            &subject,
            Unit::Percent,
            companion,
        );
        history.charts.push(companion);
        let panels = gpu_panels(&history, None, &folded(&[]), theme);
        assert_eq!(folds(&panels), folds(&of_gpu(&history, 0)));
        assert_eq!(titles(&panels)[0], "GPU utilization", "no companions");
        for panel in &panels {
            assert_eq!(labels(panel), ["GPU 0", "GPU 1"], "{}", panel.title);
            let colors = panel.strips.iter().map(|strip| strip.label.style.fg);
            let own = [0, 1].map(|gpu| Some(theme.gpu_color(gpu)));
            assert_eq!(colors.collect::<Vec<_>>(), own);
        }
        let memory = panels[1].strips.iter().map(|strip| strip.scale);
        let totals = [Some(80.0 * GIB), Some(64.0 * GIB)];
        assert_eq!(memory.collect::<Vec<_>>(), totals);
    }

    /// A GPU's memory activity goes under its utilization and its fan under
    /// its temperature (D-148), each named in the title and against 100 %;
    /// one that stayed at zero over the window is left out, as is one the
    /// GPU does not report, so no strip stands empty.
    #[test]
    fn a_gpus_companion_strips_show_once_they_move() {
        let theme = ThemePalette::dark();
        let mut history = history_view();
        for (like, kind, peak) in [
            (Kind::GpuUtilization, Kind::GpuMemoryActivity, 40.0),
            (Kind::GpuTemperature, Kind::GpuFanSpeed, 0.0),
        ] {
            let template = charts_of(&mut history, like).remove(0).clone();
            let subject = template.subject.clone();
            let scale = (Some(100.0), peak);
            let companion = chart_of(&template, kind, &subject, Unit::Percent, scale);
            history.charts.push(companion);
        }
        let panels = of_gpu(&history, 0);
        assert_eq!(panels[0].title, "GPU utilization and memory busy");
        assert_eq!(labels(&panels[0]), ["util", "busy"]);
        assert_eq!(panels[2].title, "GPU temperature", "its fan never turned");
        assert_eq!(panels[2].strips.len(), 1);
        charts_of(&mut history, Kind::GpuFanSpeed)[0].peak = Some(55.0);
        let panels = of_gpu(&history, 0);
        assert_eq!(panels.len(), 4, "the companions add no panel");
        let thermal = &panels[2];
        assert_eq!(thermal.title, "GPU temperature and fan");
        assert_eq!(labels(thermal), ["temp", "fan"]);
        assert_eq!(thermal.fold, Some("history.gpu_thermal"));
        for strip in &thermal.strips {
            assert_eq!(strip.scale, Some(100.0));
            // Its label takes the GPU's color (D-123).
            assert_eq!(strip.label.style.fg, Some(theme.gpu_color(0)));
        }
        // The other GPU reports neither: its panels are the plain ones.
        assert_eq!(of_gpu(&history, 1)[0].title, "GPU utilization");
        // Both count as that GPU's series.
        assert_eq!(history_gpus(&history).len(), 2);
    }

    /// The machine's power is one strip of what the CPU and the GPUs draw
    /// together, scaled to its peak and with its energy (D-106, D-191); its
    /// parts are on the System view and the GPU History. Where nobody tells
    /// that sum a part stands for it, and the title says which.
    #[test]
    fn the_machines_power_is_its_total_once_read() {
        let theme = ThemePalette::dark();
        let mut history = history_view();
        let panels = machine(&history);
        let gpus = panel_of(&panels, "history.host_power");
        assert_eq!(gpus.title, "Power · GPUs");
        // Only a GPU's strip takes a GPU's color (D-123).
        let colors = gpus.strips.iter().map(|strip| strip.label.style.fg);
        let colors: Vec<_> = colors.collect();
        assert_eq!(colors, [0, 1].map(|gpu| Some(theme.gpu_color(gpu))));
        // GB10: one GPU, whose draw is the only power read.
        let mut one_gpu = history.clone();
        let second = history_gpus(&history)[1].entity_id.clone();
        one_gpu.charts.retain(|chart| chart.series.entity != second);
        let panels = machine(&one_gpu);
        assert_eq!(panel_of(&panels, "history.host_power").title, "Power · GPU");

        let template = history.charts[0].clone();
        let power = |kind, subject: &str, peak: f64| HistoryChartView {
            mean: Some(peak / 2.0),
            held_s: 3_600.0,
            ..chart_of(&template, kind, subject, Unit::Watts, (None, peak))
        };
        history.charts.extend([
            power(Kind::TotalPower, "", 180.0),
            power(Kind::CpuPower, "CPU 0", 45.0),
        ]);
        let panels = machine(&history);
        let host = panel_of(&panels, "history.host_power");
        assert_eq!(host.title, "Power · CPU + GPUs");
        assert_eq!(labels(host), [""], "it is alone");
        assert_eq!(host.strips[0].scale, Some(180.0), "scaled to its peak");
        // 90 W for an hour.
        let energy = host.strips[0].energy.unwrap();
        assert!((energy - 324_000.0).abs() < 1e-6, "{energy}");
        // A GPU that never told its watts: there is no sum in all that time.
        charts_of(&mut history, Kind::TotalPower)[0].peak = None;
        history.charts.push(power(Kind::CpuPower, "CPU 1", 40.0));
        let panels = machine(&history);
        let host = panel_of(&panels, "history.host_power");
        assert_eq!(host.title, "Power · CPU");
        assert_eq!(labels(host), ["CPU 0", "CPU 1"]);
        // Each GPU's own draw is on its page either way.
        let page = of_gpu(&history, 0);
        assert_eq!(page[3].title, "GPU power");
        assert!(page[3].strips[0].energy.is_some());
    }

    /// A power chart's energy is its mean over the time it holds (D-99):
    /// half an hour recorded at 200 W is 360 kJ whatever the window spans;
    /// nothing recorded, or another series, has none.
    #[test]
    fn a_power_strip_draws_its_mean_over_the_time_it_holds() {
        let mut history = history_view();
        let power = charts_of(&mut history, Kind::GpuPower).remove(0);
        power.mean = Some(200.0);
        power.held_s = 1_800.0;
        let energy = |history: &HistoryView| of_gpu(history, 0)[3].strips[0].energy;
        let held = energy(&history).unwrap();
        assert!((held - 360_000.0).abs() < 1e-6, "{held}");
        charts_of(&mut history, Kind::GpuPower)[0].mean = None;
        assert_eq!(energy(&history), None);
        assert_eq!(machine(&history)[0].strips[0].energy, None, "the CPU's");
    }

    /// GB10 reports no power limit: its power strip is scaled to its peak,
    /// which the gutter prints, instead of a scale left blank, and in the
    /// GPU's color: a steady 8 W is at its peak and far from red.
    #[test]
    fn a_gpu_strip_without_a_scale_takes_its_peak() {
        let theme = ThemePalette::dark();
        let mut history = history_view();
        let power = charts_of(&mut history, Kind::GpuPower).remove(0);
        (power.scale_max, power.peak) = (None, Some(68.2));
        for (panels, fold) in [
            (of_gpu(&history, 0), "history.gpu_power"),
            (machine(&history), "history.host_power"),
        ] {
            let strip = &panel_of(&panels, fold).strips[0];
            assert_eq!(strip.scale, Some(68.2), "{fold}");
            let color = Paint::One(theme.gpu_color(0));
            assert_eq!(strip.paint, color, "its peak is no limit");
        }
    }

    /// A folded panel comes first, without its strips and under the title
    /// it has open (D-114); one without a series is no panel at all.
    #[test]
    fn the_folded_panels_come_first() {
        let history = history_view();
        let settings = folded(&["history.disk", "history.host_power"]);
        let panels = machine_panels(&history, &settings, ThemePalette::dark());
        let shown = panels.iter();
        let shown: Vec<_> = shown
            .map(|panel| (panel.title.as_str(), panel.strips.len()))
            .collect();
        assert_eq!(
            shown[..4],
            [
                ("Power · GPUs", 0),
                ("Disk · nvme0n1", 0),
                ("CPU utilization", 1),
                ("Memory used · 64.0 GiB", 1)
            ]
        );
        assert_eq!(panels.len(), 5);
        let none = HistoryView {
            charts: Vec::new(),
            ..history
        };
        assert_eq!(machine(&none).len(), 0);
    }
}
