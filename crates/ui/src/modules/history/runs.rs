//! The Process History tab (D-76, D-77): every GPU process run kept (the
//! latest 512), as the history orders them, the running ones first (D-115),
//! and one run's whole record. The run's page keeps its top fixed
//! ([`run_header`](super::run_header), D-116): what it ran and where, its
//! parent, program and control group, when it started and ended and why,
//! then the bar sizes `z`/`Z` step through. A divider joined to the panel's
//! borders parts it from the charts, laid out like the Overview History's:
//! panels of strips with their scale and legend, each column a bar of the
//! chosen size, on the local clock's axis. Charts that would squeeze their
//! strips past their legends go on pages (D-112), which the divider names at
//! its right with what the next page holds and the keys turning pages.
//! Marked runs carry a mark, in the warning color, for the deletion (D-108).

use dgxtop_core::bars::BarSize;
use dgxtop_core::entity::gpu_with_model;
use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_history::{GpuFigure, RUN_GPU_SLOTS, RunMetric};
use dgxtop_core::view::{
    HISTORY_GUTTER_COLUMNS, HistoryChartKind as Kind, ProcessHistoryView, RunChartView,
    RunDetailView, RunRowView,
};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::axis::{earlier_time, with_time_keys};
use super::layout::{AXIS_ROWS, paginate, plan};
use super::panels::{Panel, cut_to_fit, strips_of};
use super::run_header::header_lines;
use super::strip::{Paint, Strip};
use super::{draw_bands, draw_bar_row, size_choices, strip_counts};
use crate::format::{
    NOT_AVAILABLE, clean, counted, display_width, format_local_short, format_optional, format_span,
    format_span_seconds, format_value, gpu_number,
};
use crate::modules::Show;
use crate::modules::figures::NOT_READ;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::widgets::{
    ARROWS_TURN, Column, RowCursor, Table, TableCell, crowds_out_the_pages, draw_divider,
    draw_on_border, draw_panel, light_row, page_tails, say,
};

const MARK: &str = "✓";

/// The mark, then the run's chart color, then its record. Each column is as
/// wide as what it shows, or gives way whole.
const COLUMNS: [Column; 13] = [
    Column::left("", 0, 255),
    Column::left("", 0, 255),
    Column::left("STARTED", 0, 250),
    Column::right("PID", 0, 245),
    Column::left("NAME", 0, 240),
    Column::left("GPU", 0, 120),
    Column::right("RUNTIME", 0, 200),
    Column::right("PEAK GPU MEM", 0, 190),
    Column::right("PEAK RAM", 0, 150),
    Column::right("GPU%", 0, 110),
    Column::right("CPU%", 0, 100),
    Column::right("CHILD", 0, 90),
    Column::left("STATUS", 0, 230),
];

/// The keys of the list (D-72, D-75, D-108), the fullest that fits first.
const LIST_KEYS: &[&str] = &[
    "j/k/↑/↓ select · g/G top/end · Space mark · a all · d delete · / filter · Enter open",
    "g top · Space mark · a all · d delete · / filter · Enter open",
    "Space mark · d delete · / filter · Enter open",
    "Space mark · d delete · Enter open",
];
/// An opened run's: the keys turning its pages are on its divider (D-116).
const RUN_KEYS: &[&str] = &[
    "Shift+←/→ time · Enter back · e command · y copy · d delete",
    "H/L time · Enter back · e command · y copy · d delete",
    "H/L time · Enter back · y copy · d delete",
    "Enter back · d delete",
];

/// The list, its filter in the title (D-113), or the opened run.
pub(super) fn draw_runs(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let history = &show.ui.history;
    let filter = clean(history.filter.text().trim());
    let view = show.model.modules.process_history.as_deref();
    let opened = view.filter(|_| history.opened_from.is_some());
    let axis = opened.and_then(|view| Some(&view.opened.as_ref()?.axis));
    let (title, keys) = if history.opened_from.is_some() {
        let time = axis.map_or_default(earlier_time);
        (format!("Process History · run{time}"), RUN_KEYS)
    } else if filter.is_empty() {
        ("Process History".to_owned(), LIST_KEYS)
    } else {
        (format!("Process History · /{filter}"), LIST_KEYS)
    };
    let keys = with_time_keys(keys, axis);
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let inner = draw_panel(canvas, area, &title, &keys, theme);
    let Some(view) = view else {
        say(canvas, inner, NOT_READ, theme);
        return;
    };
    let nothing = if history.opened_from.is_some() {
        let opened = history.run.as_ref();
        if let Some(run) = view.runs.iter().find(|run| Some(&run.key) == opened) {
            draw_run(canvas, inner, (run, view), show);
            return;
        }
        "nothing is recorded of this run yet"
    } else if let Some(cursor) = history.row_in(&view.runs) {
        draw_list(canvas, inner, (view, cursor), show);
        return;
    } else if filter.is_empty() {
        "no GPU process was seen yet"
    } else {
        &format!("no run's name or PID holds \"{filter}\" · Esc clears the filter")
    };
    say(canvas, inner, nothing, theme);
}

fn draw_list(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (view, cursor): (&ProcessHistoryView, usize),
    show: &Show<'_>,
) {
    let theme = show.theme;
    let is_marked = |run: &RunRowView| show.ui.history.marked.contains(&run.key);
    let cells = view.runs.iter();
    let cells = cells.map(|run| list_cells(run, view, is_marked(run), theme));
    let cells: Vec<[TableCell; COLUMNS.len()]> = cells.collect();
    let columns: [Column; COLUMNS.len()] = std::array::from_fn(|index| {
        let rows = cells.iter().map(<[TableCell; COLUMNS.len()]>::as_slice);
        COLUMNS[index].widened(index, rows).whole()
    });
    let table = Table::new(&columns, area.width, theme);
    let mut rows = RowCursor::new(area);
    if let Some(header) = rows.next_row() {
        table.draw_header(canvas, header, &[]);
    }
    let first = (cursor + 1).saturating_sub(usize::from(rows.remaining()).max(1));
    for (index, (cells, run)) in cells.iter().zip(&view.runs).enumerate().skip(first) {
        let Some(row) = rows.next_row() else { break };
        // The row under the cursor is bright, a marked run's still a warning.
        let highlight = (index == cursor).then(|| match theme.chosen_style() {
            bright if is_marked(run) => bright.fg(theme.warning),
            bright => bright,
        });
        table.draw_row(canvas, row, cells, highlight);
        if index == cursor {
            light_row(canvas, row, "run", theme);
        }
        canvas.hit(row, Hit::Run(run.key.clone()));
    }
    if view.more_runs > 0
        && let Some(row) = rows.next_row()
    {
        let text = format!("+{} earlier runs", view.more_runs);
        canvas.write(row, &text, theme.muted_style());
    }
}

fn list_cells(
    run: &RunRowView,
    view: &ProcessHistoryView,
    marked: bool,
    theme: &ThemePalette,
) -> [TableCell; COLUMNS.len()] {
    let (text, label) = if marked {
        let warning = Style::new().fg(theme.warning);
        (warning, warning)
    } else if run.end.is_none() {
        (theme.text_style(), theme.label_style())
    } else {
        (theme.muted_style(), theme.muted_style())
    };
    let figure = |value, unit| TableCell::new(format_optional(value, unit), text);
    // A share of its whole in the gauge colors (D-77): of the GPUs it used,
    // of the host's CPUs.
    let share = |value: Option<f64>, whole: Option<f64>| {
        let level = value.zip(whole).map(|(value, whole)| value / whole);
        let color = level.map(|level| theme.level_color(level));
        let style = color.map_or(text, |color| Style::new().fg(color));
        TableCell::new(format_optional(value, Unit::Percent), style)
    };
    let gpu_scale = 100.0 * run.gpus.len().max(1).to_f64_lossy();
    // Each GPU in its color (D-123), but on a marked row.
    let gpus = theme.gpu_parts(&gpu_names(run, usize::MAX)).into_iter();
    let gpus = gpus.map(|(name, color)| (name, color.filter(|_| !marked)));
    let started = format_local_short(run.started_utc_ns, view.utc_offset_s);
    let status = status(run, theme);
    [
        TableCell::new(if marked { MARK } else { " " }, text),
        TableCell::swatch(run.slot, theme),
        TableCell::new(started, label),
        TableCell::new(run.key.pid.to_string(), label),
        TableCell::new(clean(&run.name), text),
        TableCell::of_parts(gpus, label),
        TableCell::new(runtime(run), text),
        figure(run.peak_gpu_memory, Unit::Bytes),
        figure(run.peak_memory, Unit::Bytes),
        share(run.mean_gpu_utilization, Some(gpu_scale)),
        share(run.mean_cpu, view.cpu_scale),
        figure(run.peak_children, Unit::Count),
        TableCell::new(status.content, status.style),
    ]
}

/// The run's page (module docs): its fixed top, the header and the bar
/// sizes, then the divider and the page of charts shown. On a short screen
/// only the line that names it stays on top: the rest of the header stands
/// on pages of its own after the charts, the divider's words on the border.
fn draw_run(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (run, view): (&RunRowView, &ProcessHistoryView),
    show: &Show<'_>,
) {
    let theme = show.theme;
    let history = &show.ui.history;
    let detail = view.opened.as_ref();
    let detail = detail.filter(|detail| detail.info.key == run.key);
    let place = (area.width, history.whole_command);
    let mut rows = RowCursor::new(area);
    let mut header = header_lines((run, detail), view.utc_offset_s, place, theme);
    let top = saturate_u16(header.len()) + 1;
    let is_short = crowds_out_the_pages(top, u16::MAX, area.height);
    let facts = header.split_off(if is_short { 1 } else { header.len() });
    rows.write(canvas, &header);
    let Some(detail) = detail else {
        rows.write(canvas, &facts);
        let body = rows.rest().unwrap_or_default();
        say(canvas, body, "reading this run's history…", theme);
        return;
    };
    let Some(bar_row) = rows.next_row() else {
        return;
    };
    let divider = if is_short { None } else { rows.next_row() };
    let body = rows.remaining();
    let band_rows = body.saturating_sub(AXIS_ROWS);
    let panels = cut_to_fit(run_panels(run, detail, theme), band_rows);
    let strips = strip_counts(&panels);
    let pages = paginate(area.width, band_rows, &strips);
    let facts: Vec<&[Line<'_>]> = facts.chunks(usize::from(body.max(1))).collect();
    let last = (pages.len() + facts.len()).saturating_sub(1);
    let page = show.ui.page().min(last);
    let panels_of = |page: usize| pages.get(page).cloned().unwrap_or_default();
    let shown = panels_of(page);
    let layout = plan(area.width, band_rows, &strips[shown.clone()], 0);

    let chosen = history.run_charts.bar;
    let sizes = size_choices(&BarSize::ALL, chosen);
    let notes = bar_notes(detail, chosen, layout.below.panels);
    draw_bar_row(canvas, bar_row, (sizes, Vec::new()), &notes, theme);
    let next = panels[panels_of(page + 1)].iter();
    let mut next: Vec<String> = next.map(|panel| panel.title.clone()).collect();
    if next.is_empty() {
        next.push("Details".to_owned());
    }
    let next = if page < last { next } else { Vec::new() };
    let tails = page_tails((page, last + 1), next, "panel", ARROWS_TURN);
    match divider {
        Some(divider) => draw_divider(canvas, divider, &tails, theme),
        None => draw_on_border(canvas, area, &tails, theme),
    }
    if let Some(facts) = page
        .checked_sub(pages.len())
        .and_then(|page| facts.get(page))
    {
        rows.write(canvas, facts);
    } else {
        let bands = (&layout, &panels[shown]);
        draw_bands(canvas, &mut rows, bands, &detail.axis, theme);
    }
    canvas.pages(page, last - page);
}

/// `auto: 10m a bar · 13h 20m shown`: what a bar is and how long the charts
/// span, with the panels of the page that did not fit.
fn bar_notes(detail: &RunDetailView, chosen: BarSize, below: usize) -> Vec<String> {
    let lead = if chosen == BarSize::Auto {
        "auto: "
    } else {
        ""
    };
    let span = detail.axis.span_s().unsigned_abs();
    let (bar, span) = (detail.axis.bar.token(), format_span(span));
    let bars = format!("{lead}{bar} a bar · {span} shown");
    if below == 0 {
        return vec![bars];
    }
    let waiting = format!("+{} on a taller terminal", counted(below, "panel"));
    vec![format!("{waiting} · {bars}"), bars, waiting]
}

/// The panels of a run, in order: CPU, memory, its GPUs' utilization and
/// memory, tasks, what these GPUs drew and how hot they got (D-175), disk
/// and the host's network. Eight, so two a band they pair up to the last
/// (D-117), the disk beside the network as in the Overview History. The open
/// files stay a strip of the tasks: they are read of one's own processes
/// only (D-77), and a panel of their own would stand empty for another
/// user's run. No strip stands empty for a run without children or swap.
fn run_panels<'a>(
    run: &'a RunRowView,
    detail: &'a RunDetailView,
    theme: &'a ThemePalette,
) -> Vec<Panel<'a>> {
    let charts = RunCharts { run, detail, theme };
    let cpus = charts.top_of(RunMetric::Cpu).map(|percent| {
        let cpus = format_value(percent / 100.0, Unit::Count);
        format!("{cpus} CPUs")
    });
    let ram = charts.top_of(RunMetric::Memory);
    let ram = ram.map(|bytes| format_value(bytes, Unit::Bytes));
    let panels = [
        charts
            .panel(
                "CPU",
                &[(RunMetric::Cpu, "self"), (RunMetric::ChildrenCpu, "child")],
            )
            .of(cpus),
        charts
            .panel(
                "Memory",
                &[
                    (RunMetric::Memory, "rss"),
                    (RunMetric::ChildrenMemory, "child"),
                    (RunMetric::Swap, "swap"),
                ],
            )
            .of(ram),
        charts.gpu_panel(),
        charts.panel(
            "Tasks",
            &[
                (RunMetric::Threads, "thread"),
                (RunMetric::Children, "child"),
                (RunMetric::OpenFiles, "files"),
            ],
        ),
        charts.whole_gpu_panel("Power", (Kind::GpuPower, "draw")),
        charts.whole_gpu_panel("Temperature", (Kind::GpuTemperature, "temp")),
        charts.panel(
            "Disk",
            &[
                (RunMetric::DiskRead, "read"),
                (RunMetric::DiskWrite, "write"),
            ],
        ),
        // The kernel counts no traffic per process.
        charts.panel(
            "Network · host",
            &[
                (RunMetric::HostNetworkReceive, "rx"),
                (RunMetric::HostNetworkTransmit, "tx"),
            ],
        ),
    ];
    let panels = panels.into_iter();
    panels.filter(|panel| !panel.strips.is_empty()).collect()
}

/// The opened run's charts as strips and panels; its row names its GPUs, in
/// the order of its figures of each.
struct RunCharts<'a> {
    run: &'a RunRowView,
    detail: &'a RunDetailView,
    theme: &'a ThemePalette,
}

impl<'a> RunCharts<'a> {
    fn chart(&self, metric: RunMetric) -> Option<&'a RunChartView> {
        let mut charts = self.detail.charts.iter();
        charts.find(|chart| chart.metric == metric)
    }

    fn top_of(&self, metric: RunMetric) -> Option<f64> {
        self.chart(metric)?.scale_max
    }

    fn is_sampled(&self, metric: RunMetric) -> bool {
        let chart = self.chart(metric);
        chart.is_some_and(|chart| !chart.means.is_empty())
    }

    /// Whether `metric` has anything to show: a run without children or
    /// swap has only zeros of them.
    fn is_told(&self, metric: RunMetric) -> bool {
        let is_companion = matches!(
            metric,
            RunMetric::ChildrenCpu
                | RunMetric::ChildrenMemory
                | RunMetric::Children
                | RunMetric::Swap
        );
        let peak = self.chart(metric).and_then(|chart| chart.peak);
        self.is_sampled(metric) && (!is_companion || peak.is_some_and(|peak| peak > 0.0))
    }

    /// A strip for each of `metrics` that has a sample; the first says that
    /// it has none where all of them do.
    fn panel(&self, title: &str, metrics: &[(RunMetric, impl AsRef<str>)]) -> Panel<'a> {
        let told = |(metric, _): &&(RunMetric, _)| self.is_told(*metric);
        let mut strips: Vec<Strip<'a>> = Vec::new();
        for (metric, label) in metrics.iter().filter(told) {
            strips.extend(self.strip(*metric, label.as_ref()));
        }
        if strips.is_empty()
            && let Some((metric, label)) = metrics.first()
        {
            strips.extend(self.strip(*metric, label.as_ref()));
        }
        Panel::new(title, strips)
    }

    fn strip(&self, metric: RunMetric, label: &str) -> Option<Strip<'a>> {
        let (chart, theme) = (self.chart(metric)?, self.theme);
        // A GPU's figures are in its color (D-123).
        let gpu = metric.gpu_slot().map(|(slot, _)| slot);
        let gpu = gpu.and_then(|slot| self.run.gpus.get(slot));
        let color = gpu.and_then(|gpu| theme.gpu_label_color(gpu));
        let (paint, scale) = match metric {
            RunMetric::DiskRead | RunMetric::HostNetworkReceive => {
                (Paint::One(theme.success), None)
            }
            RunMetric::DiskWrite => (Paint::One(theme.warning), None),
            RunMetric::HostNetworkTransmit => (Paint::One(theme.accent), None),
            _ => Paint::up_to(
                chart.scale_max,
                chart.peak,
                chart.unit,
                color.unwrap_or(theme.primary),
            ),
        };
        let title = theme.title_style();
        Some(Strip {
            label: Span::styled(
                label.to_owned(),
                color.map_or(title, |color| title.fg(color)),
            ),
            means: &chart.means,
            parts: &[],
            unit: chart.unit,
            paint,
            scale,
            mean: chart.mean,
            peak: chart.peak,
            energy: None,
        })
    }

    /// What was recorded of the GPUs themselves, which other processes may
    /// have used as well.
    fn whole_gpu_panel(&self, title: &str, chart: (Kind, &str)) -> Panel<'a> {
        let known = self.detail.gpu_charts.iter();
        let known: Vec<_> = known.filter(|chart| chart.held_s > 0.0).collect();
        let strips = strips_of(&known, &[chart], self.theme);
        Panel::new(title, strips).of(Some("whole GPU".to_owned()))
    }

    /// The GPU panel (D-117, D-120): for each GPU the run used, in the
    /// order it first used them, its utilization there, else the GPU's own
    /// (`dev`) where the driver sampled no process (GB10), then its memory
    /// there; the sums where it used more GPUs than are kept apart. A run
    /// recorded before the GPUs were kept apart shows the sums alone.
    fn gpu_panel(&self) -> Panel<'a> {
        let mut metrics = Vec::new();
        for (slot, gpu) in self.run.gpus.iter().enumerate() {
            let labelled = |figure, stem| {
                let metric = RunMetric::of_gpu(slot, figure)?;
                Some((metric, gpu_strip_label(stem, gpu, slot)))
            };
            let own = labelled(GpuFigure::Utilization, "util");
            let own = own.filter(|(metric, _)| self.is_sampled(*metric));
            metrics.extend(own.or_else(|| labelled(GpuFigure::Device, "dev")));
            metrics.extend(labelled(GpuFigure::Memory, "mem"));
        }
        if self.run.gpus.len() > RUN_GPU_SLOTS {
            metrics.push((RunMetric::GpuUtilization, "util Σ".to_owned()));
            metrics.push((RunMetric::GpuMemory, "mem Σ".to_owned()));
        }
        if metrics.iter().any(|(metric, _)| self.is_sampled(*metric)) {
            return self.panel(&gpu_names(self.run, RUN_GPU_SLOTS), &metrics);
        }
        let sums = [
            (RunMetric::GpuUtilization, "util"),
            (RunMetric::GpuMemory, "memory"),
        ];
        let memory = self.top_of(RunMetric::GpuMemory);
        let memory = memory.map(|bytes| format_value(bytes, Unit::Bytes));
        self.panel("GPU", &sums).of(memory)
    }
}

/// A strip's label of the run's GPU in `slot`, labelled `label`, in the
/// gutter's six columns: `util 3` of GPU 3, `util10` past GPU 9; a GPU
/// labelled without its number (no NVML index) by its letter in the run,
/// `util a`, never a number it does not have.
fn gpu_strip_label(stem: &str, label: &str, slot: usize) -> String {
    let number = gpu_number(label).filter(|number| *number < 100);
    let mark = number.map_or_else(
        || char::from(b'a'.saturating_add(u8::try_from(slot).unwrap_or(u8::MAX))).to_string(),
        |number| number.to_string(),
    );
    let spaced = format!("{stem} {mark}");
    if display_width(&spaced) < usize::from(HISTORY_GUTTER_COLUMNS) {
        spaced
    } else {
        format!("{stem}{mark}")
    }
}

/// `GPU 0 · RTX 5080, GPU 1 · RTX 3060, +1`: the GPUs the run used, `most`
/// of them by name, each with its model now, so a label tells which card it
/// is (D-122).
pub(super) fn gpu_names(run: &RunRowView, most: usize) -> String {
    if run.gpus.is_empty() {
        return NOT_AVAILABLE.to_owned();
    }
    let names = run.gpus.iter().zip(&run.gpu_names).take(most);
    let names = names.map(|(label, model)| gpu_with_model(&clean(label), &clean(model)));
    let more = run.gpus.len().saturating_sub(most);
    let more = (more > 0).then(|| format!("+{more}"));
    names.chain(more).collect::<Vec<String>>().join(", ")
}

/// `2h 15m`, `3d 4h`: how long it ran.
pub(super) fn runtime(run: &RunRowView) -> String {
    format_span_seconds(run.runtime_ns / 1_000_000_000)
}

/// How it ended, a kill as a warning, any other end muted, or that it runs.
pub(super) fn status(run: &RunRowView, theme: &ThemePalette) -> Span<'static> {
    match run.end.map(|end| end.cause) {
        None => Span::styled("running", theme.text_style()),
        Some(cause) if cause.was_killed() => Span::styled(cause.text(), theme.danger_style()),
        Some(cause) => Span::styled(cause.text(), theme.muted_style()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GPU's strips name it in the gutter's six columns (D-120): its
    /// number, without the space past GPU 9, else its letter in the run.
    #[test]
    fn gpu_strips_name_their_gpu_in_six_columns() {
        assert_eq!(gpu_strip_label("util", "GPU 3", 0), "util 3");
        assert_eq!(gpu_strip_label("util", "GPU 10", 1), "util10");
        assert_eq!(gpu_strip_label("mem", "GPU 10", 1), "mem 10");
        assert_eq!(gpu_strip_label("dev", "GPU cccc3333", 2), "dev c");
    }
}
