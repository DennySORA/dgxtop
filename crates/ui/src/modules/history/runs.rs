//! The Process History tab (D-76, D-77): every GPU process run kept (the
//! latest 512), as the history orders them, the running ones first (D-115),
//! and one run's whole record. The run's page keeps its top fixed
//! ([`run_header`](super::run_header), D-116): what it ran and where, its
//! parent, program and control group, when it started and ended and why,
//! then the bar sizes `w` steps through. A divider joined to the panel's
//! borders parts it from the charts, laid out like the Overview History's:
//! panels of strips with their scale and legend, each column a bar of the
//! chosen size, on the local clock's axis. Charts that would squeeze their
//! strips past their legends go on pages (D-112), which the divider names at
//! its right with what the next page holds and the keys turning pages.
//! Marked runs carry a mark, in the warning color, for the deletion (D-108).

use std::ops::Range;

use dgxtop_core::metric::CanonicalUnit;
use dgxtop_core::process_history::{GpuFigure, RUN_GPU_SLOTS, RunMetric};
use dgxtop_core::tiers::BarSize;
use dgxtop_core::view::{
    HISTORY_GUTTER_COLUMNS, ProcessHistoryView, RunChartView, RunDetailView, RunRowView,
};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use super::axis::clock_ticks;
use super::layout::{AXIS_ROWS, HistoryLayout, paginate, plan};
use super::panels::{Paint, Panel, Series, Strip};
use super::run_header::header_lines;
use super::strip::Window;
use super::{draw_bar_sizes, draw_note, render_axes, render_bands};
use crate::format::{
    NOT_AVAILABLE, clean, counted, display_width, format_local_short, format_span_seconds,
    format_value, gpu_number, gpu_with_model,
};
use crate::modules::Show;
use crate::modules::common::{
    ColumnSpec, RowCursor, TableCell, draw_line, draw_table_header, draw_table_row, fit_columns,
    message, page_divider_forms,
};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::views::HistoryPage;
use crate::widgets::{Tail, draw_divider, light_row};
use dgxtop_core::num::ToF64Lossy;

const SWATCH: &str = "■";
const MARK: &str = "✓";
const RUNNING: &str = "running";

/// A list column: title, right-aligned, priority (lower gives way first).
struct Column {
    title: &'static str,
    right: bool,
    priority: u8,
}

/// The mark, then the run's chart color, then its record.
const COLUMNS: [Column; 13] = [
    Column {
        title: "",
        right: false,
        priority: 255,
    },
    Column {
        title: "",
        right: false,
        priority: 255,
    },
    Column {
        title: "STARTED",
        right: false,
        priority: 250,
    },
    Column {
        title: "PID",
        right: true,
        priority: 245,
    },
    Column {
        title: "NAME",
        right: false,
        priority: 240,
    },
    Column {
        title: "GPU",
        right: false,
        priority: 120,
    },
    Column {
        title: "RUNTIME",
        right: true,
        priority: 200,
    },
    Column {
        title: "PEAK GPU MEM",
        right: true,
        priority: 190,
    },
    Column {
        title: "PEAK RAM",
        right: true,
        priority: 150,
    },
    Column {
        title: "GPU%",
        right: true,
        priority: 110,
    },
    Column {
        title: "CPU%",
        right: true,
        priority: 100,
    },
    Column {
        title: "CHILD",
        right: true,
        priority: 90,
    },
    Column {
        title: "STATUS",
        right: false,
        priority: 230,
    },
];

/// The list or the opened run, under the tab's title row the caller drew.
pub(super) fn render_runs(
    canvas: &mut Canvas<'_>,
    area: Rect,
    view: &ProcessHistoryView,
    show: &Show<'_>,
) {
    let history = &show.ui.history;
    if history.page == HistoryPage::Run {
        let opened = history.run.as_ref();
        if let Some(run) = view.runs.iter().find(|run| Some(&run.key) == opened) {
            let detail = view.opened.as_ref();
            let detail = detail.filter(|detail| detail.info.key == run.key);
            render_detail(canvas, area, (run, detail), view, show);
        } else {
            let text = "nothing is recorded of this run yet";
            message(canvas, area, text, show.theme.muted_style());
        }
    } else if let Some(cursor) = history.row_in(&view.runs) {
        render_list(canvas, area, (view, cursor), show);
    } else {
        let filter = clean(history.filter.text().trim());
        let text = if filter.is_empty() {
            "no GPU process was seen yet".to_owned()
        } else {
            format!("no run's name or PID holds \"{filter}\" · Esc clears the filter")
        };
        message(canvas, area, &text, show.theme.muted_style());
    }
}

/// The panels of an opened run and the page of them shown (D-112).
struct RunLayout<'a> {
    panels: Vec<Panel<'a>>,
    /// Each page's panels, as positions.
    pages: Vec<Range<usize>>,
    page: usize,
}

impl<'a> RunLayout<'a> {
    /// Pages `detail`'s panels for the charts' rows `body`, under the
    /// divider: its bands, then the time axis.
    fn new((run, detail): (&'a RunRowView, &'a RunDetailView), body: Rect, page: u16) -> Self {
        let panels = run_panels(run, detail);
        let strips: Vec<u16> = panels
            .iter()
            .map(|panel| saturate_u16(panel.strips.len()))
            .collect();
        let pages = paginate(body.width, body.height.saturating_sub(AXIS_ROWS), &strips);
        let page = usize::from(page).min(pages.len() - 1);
        Self {
            panels,
            pages,
            page,
        }
    }

    /// The panels of the page shown.
    fn shown(&self) -> &[Panel<'a>] {
        &self.panels[self.pages[self.page].clone()]
    }

    /// What the divider says (D-116): `page 1 of 2 · next: GPU · 120 GiB,
    /// Tasks, Disk, Network · host` with the keys turning pages, in shorter
    /// forms; nothing on one page.
    fn divider_forms(&self) -> Vec<Tail> {
        let next: Vec<String> = self.pages.get(self.page + 1).map_or_default(|next| {
            self.panels[next.clone()]
                .iter()
                .map(|panel| clean(&panel.title))
                .collect()
        });
        page_divider_forms((self.page, self.pages.len()), &next, "panel")
    }
}

fn render_list(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (view, cursor): (&ProcessHistoryView, usize),
    show: &Show<'_>,
) {
    let rows: Vec<Vec<TableCell>> = view
        .runs
        .iter()
        .map(|run| list_cells(run, view, show))
        .collect();
    let specs: Vec<ColumnSpec> = COLUMNS
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let widest = saturate_u16(
                rows.iter()
                    .filter_map(|cells| cells.get(index))
                    .map(|cell| display_width(&cell.text))
                    .max()
                    .unwrap_or(0)
                    .max(display_width(column.title)),
            );
            let spec = if column.right {
                ColumnSpec::right(column.title, widest, column.priority)
            } else {
                ColumnSpec::left(column.title, widest, column.priority)
            };
            spec.prefer(widest.saturating_add(1))
        })
        .collect();
    let fitted = fit_columns(&specs, area.width);
    let mut cursor_rows = RowCursor::new(area);
    if let Some(header) = cursor_rows.next_row() {
        draw_table_header(
            canvas.buffer_mut(),
            header,
            &specs,
            &fitted,
            show.theme.header_style(),
        );
    }
    let visible = usize::from(cursor_rows.remaining()).max(1);
    let first = (cursor + 1).saturating_sub(visible);
    for (index, (cells, run)) in rows.iter().zip(&view.runs).enumerate().skip(first) {
        let Some(row) = cursor_rows.next_row() else {
            break;
        };
        let style = (index == cursor).then(|| cursor_style(run, show));
        draw_table_row(canvas.buffer_mut(), row, &fitted, cells, style);
        if index == cursor {
            light_row(canvas, row, "run", show.theme);
        }
        canvas.hit(row, Hit::Run(run.key.clone()));
    }
    if view.more_runs > 0
        && let Some(row) = cursor_rows.next_row()
    {
        draw_line(
            canvas.buffer_mut(),
            row,
            &Line::styled(
                format!("+{} earlier runs", view.more_runs),
                show.theme.muted_style(),
            ),
        );
    }
}

/// The cursor's row in bright letters, a marked run still in the warning
/// color.
fn cursor_style(run: &RunRowView, show: &Show<'_>) -> Style {
    let bright = show.theme.chosen_style();
    if show.ui.history.marked.contains(&run.key) {
        bright.fg(show.theme.warning)
    } else {
        bright
    }
}

fn list_cells(run: &RunRowView, view: &ProcessHistoryView, show: &Show<'_>) -> Vec<TableCell> {
    let theme = show.theme;
    let marked = show.ui.history.marked.contains(&run.key);
    let (text, label) = if marked {
        let warning = Style::new().fg(theme.warning);
        (warning, warning)
    } else if run.live {
        (theme.text_style(), theme.label_style())
    } else {
        (theme.muted_style(), theme.muted_style())
    };
    // A share of its whole in the gauge colors (D-77): the GPUs it used,
    // the host's CPUs.
    let gpu_scale = 100.0 * run.gpus.len().max(1).to_f64_lossy();
    let level = |value: Option<f64>, scale: Option<f64>| match (value, scale) {
        (Some(value), Some(scale)) if scale > 0.0 && value.is_finite() => {
            Style::new().fg(theme.level_color(value / scale))
        }
        _ => text,
    };
    // Kept on the cursor's row, as in the process table (D-64).
    let swatch = run.slot.map_or_else(
        || TableCell::new(" ", text),
        |slot| TableCell::colored(SWATCH, theme.process_color(slot)),
    );
    vec![
        TableCell::new(if marked { MARK } else { " " }, text),
        swatch,
        TableCell::new(
            format_local_short(run.started_utc_ns, view.utc_offset_s),
            label,
        ),
        TableCell::new(run.key.pid.to_string(), label),
        TableCell::new(clean(&run.name), text),
        gpu_cell(run, marked, label, show.theme),
        TableCell::new(runtime_text(run.runtime_ns), text),
        TableCell::new(bytes_text(run.peak_gpu_memory), text),
        TableCell::new(bytes_text(run.peak_memory), text),
        TableCell::new(
            percent_text(run.mean_gpu_utilization),
            level(run.mean_gpu_utilization, Some(gpu_scale)),
        ),
        TableCell::new(
            percent_text(run.mean_cpu),
            level(run.mean_cpu, view.cpu_scale),
        ),
        TableCell::new(count_text(run.peak_children), text),
        TableCell::new(status_text(run), status_style(run, show.theme)),
    ]
}

/// The GPUs a run used, each in its color (D-123); a marked run keeps the
/// warning color all along its row.
fn gpu_cell(run: &RunRowView, marked: bool, style: Style, theme: &ThemePalette) -> TableCell {
    let parts = gpu_parts(&run.gpus, &run.gpu_names)
        .into_iter()
        .map(|(text, gpu)| {
            let color = gpu
                .filter(|_| !marked)
                .and_then(|gpu| theme.gpu_label_color(gpu));
            (text, color)
        });
    TableCell::of_parts(parts, style)
}

/// The run's page (module docs): its fixed top, the header and the bar
/// sizes, then the divider and the page of charts shown.
fn render_detail(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (run, detail): (&RunRowView, Option<&RunDetailView>),
    view: &ProcessHistoryView,
    show: &Show<'_>,
) {
    let whole = show.ui.history.whole_command;
    let header = header_lines(
        (run, detail),
        view.utc_offset_s,
        (area.width, whole),
        show.theme,
    );
    let mut rows = RowCursor::new(area);
    for line in &header {
        if let Some(row) = rows.next_row() {
            draw_line(canvas.buffer_mut(), row, line);
        }
    }
    let Some(detail) = detail.filter(|detail| !detail.loading) else {
        if let Some(body) = rows.rest() {
            message(
                canvas,
                body,
                "reading this run's history…",
                show.theme.muted_style(),
            );
        }
        return;
    };
    let (Some(bar_row), Some(divider)) = (rows.next_row(), rows.next_row()) else {
        return;
    };
    let body = rows
        .rest()
        .unwrap_or_else(|| Rect::new(area.x, area.bottom(), area.width, 0));
    let pages = RunLayout::new((run, detail), body, show.ui.history.first);
    let shown = pages.shown();
    let strips: Vec<u16> = shown
        .iter()
        .map(|panel| saturate_u16(panel.strips.len()))
        .collect();
    let layout = plan(
        body.width,
        body.height.saturating_sub(AXIS_ROWS),
        &strips,
        0,
    );
    render_bar_row(
        canvas,
        bar_row,
        (detail, show.ui.history.run_bar),
        layout.panels_below,
        show.theme,
    );
    draw_divider(canvas, divider, &pages.divider_forms(), show.theme);
    render_charts(
        canvas,
        body,
        (detail, view.utc_offset_s),
        (&layout, shown),
        show,
    );
    let last = pages.pages.len() - 1;
    canvas.pages(pages.page, last - pages.page);
}

/// A page of the run's panels in `layout`, then the time axis, laid out
/// like the Overview History's (module docs).
fn render_charts(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (detail, offset_s): (&RunDetailView, i32),
    (layout, panels): (&HistoryLayout, &[Panel<'_>]),
    show: &Show<'_>,
) {
    let mut rows = RowCursor::new(area);
    let window = Window {
        start_ns: detail.window_start_utc_ns,
        end_ns: detail.window_end_utc_ns,
    };
    render_bands(canvas, &mut rows, (layout, panels), window, show);
    if let Some(axis) = rows.next_row() {
        let utc = |ns: u64| i64::try_from(ns).unwrap_or(i64::MAX);
        let span = (utc(window.start_ns), utc(window.end_ns));
        render_axes(
            canvas,
            axis,
            layout,
            |width| clock_ticks(span, offset_s, width),
            show.theme,
        );
    }
}

/// ` auto  1m  5m … 24h `, the session's size marked, then at the right
/// what a bar is and how long the charts span, and the panels of the page
/// that did not fit.
fn render_bar_row(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (detail, chosen): (&RunDetailView, BarSize),
    below: usize,
    theme: &ThemePalette,
) {
    let rest = draw_bar_sizes(canvas, row, &BarSize::ALL, chosen, theme);
    let bars = bar_note(detail, chosen);
    let notes = match below {
        0 => vec![bars],
        below => {
            let waiting = format!("+{} on a taller terminal", counted(below, "panel"));
            vec![format!("{waiting} · {bars}"), bars, waiting]
        }
    };
    draw_note(canvas, rest, &notes, theme);
}

/// `auto: 10m a bar · 13h 20m shown`, `24h a bar · 80d shown`.
fn bar_note(detail: &RunDetailView, chosen: BarSize) -> String {
    let seconds = detail
        .window_end_utc_ns
        .saturating_sub(detail.window_start_utc_ns)
        / 1_000_000_000;
    let shown = if seconds >= 86_400 && seconds.is_multiple_of(86_400) {
        format!("{}d", seconds / 86_400)
    } else {
        format_span_seconds(seconds)
    };
    let lead = if chosen == BarSize::Auto {
        "auto: "
    } else {
        ""
    };
    format!("{lead}{} a bar · {shown} shown", detail.bar.token())
}

/// A strip of a run panel: its metric, label and paint.
type Member = (RunMetric, &'static str, Paint);

/// The panels of a run, in order: CPU, memory, its GPUs' utilization and
/// memory ([`RunCharts::gpu_panel`]), tasks, disk and the host's network. Six, so two a band they
/// pair up to the last (D-117), the disk beside the network as in the
/// Overview History. The open files stay a strip of the tasks: they are
/// read of one's own processes only (D-77), and a panel of their own would
/// stand empty for another user's run. A strip without a sample gives way
/// to the others of its panel; a panel keeps its first strip so it says it
/// has none.
fn run_panels<'a>(run: &'a RunRowView, detail: &'a RunDetailView) -> Vec<Panel<'a>> {
    let charts = RunCharts { run, detail };
    [
        charts.panel(
            charts.titled("CPU", RunMetric::Cpu),
            &[
                (RunMetric::Cpu, "self", Paint::Levels),
                (RunMetric::ChildrenCpu, "child", Paint::Levels),
            ],
        ),
        charts.panel(
            charts.titled("Memory", RunMetric::Memory),
            &[
                (RunMetric::Memory, "rss", Paint::Levels),
                (RunMetric::ChildrenMemory, "child", Paint::Levels),
                (RunMetric::Swap, "swap", Paint::Levels),
            ],
        ),
        charts.gpu_panel(),
        charts.panel(
            "Tasks".to_owned(),
            &[
                (RunMetric::Threads, "thread", Paint::Plain),
                (RunMetric::Children, "child", Paint::Plain),
                (RunMetric::OpenFiles, "files", Paint::Plain),
            ],
        ),
        charts.panel(
            "Disk".to_owned(),
            &[
                (RunMetric::DiskRead, "read", Paint::Read),
                (RunMetric::DiskWrite, "write", Paint::Write),
            ],
        ),
        // The kernel counts no traffic per process.
        charts.panel(
            "Network · host".to_owned(),
            &[
                (RunMetric::HostNetworkReceive, "rx", Paint::Receive),
                (RunMetric::HostNetworkTransmit, "tx", Paint::Transmit),
            ],
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The opened run's charts as strips and panels; its row names its GPUs'
/// models.
struct RunCharts<'a> {
    run: &'a RunRowView,
    detail: &'a RunDetailView,
}

impl<'a> RunCharts<'a> {
    fn chart(&self, metric: RunMetric) -> Option<&'a RunChartView> {
        self.detail
            .charts
            .iter()
            .find(|chart| chart.metric == metric)
    }

    fn series(&self, chart: &'a RunChartView) -> Series<'a> {
        let latest = if self.detail.live { "now" } else { "last" };
        Series {
            points: &chart.points,
            parts: &[],
            unit: chart.unit,
            latest: (latest, chart.latest),
            mean: chart.mean,
            peak: chart.peak,
            energy: None,
        }
    }

    /// `CPU · 20 CPUs`, `Memory · 128.0 GiB`: the title with its scale.
    fn titled(&self, title: &str, metric: RunMetric) -> String {
        let Some((scale, unit)) = self
            .chart(metric)
            .and_then(|chart| Some((chart.scale_max?, chart.unit)))
        else {
            return title.to_owned();
        };
        match unit {
            CanonicalUnit::Percent => format!(
                "{title} · {} CPUs",
                format_value(scale / 100.0, CanonicalUnit::Count)
            ),
            unit => format!("{title} · {}", format_value(scale, unit)),
        }
    }

    fn strip(&self, (metric, label, paint): (RunMetric, String, Paint)) -> Option<Strip<'a>> {
        let chart = self.chart(metric)?;
        let paint = match paint {
            Paint::Levels => Paint::of_scale(chart.scale_max),
            paint => paint,
        };
        let scale = match paint {
            Paint::Levels => chart.scale_max,
            // A run has no stall pressure of its own; one would scale like
            // a count, to its peak.
            Paint::Plain | Paint::Pressure => positive(chart.peak),
            Paint::Read | Paint::Write | Paint::Receive | Paint::Transmit => None,
        };
        // A GPU's figures are in its color (D-123).
        let gpu = metric
            .gpu_slot()
            .and_then(|(slot, _)| self.detail.info.gpus.get(slot).cloned());
        Some(Strip {
            label,
            series: self.series(chart),
            scale,
            paint,
            gpu,
        })
    }

    fn panel(&self, title: String, members: &[Member]) -> Option<Panel<'a>> {
        let labelled = members
            .iter()
            .map(|(metric, label, paint)| (*metric, (*label).to_owned(), *paint))
            .collect();
        self.labelled_panel(title, labelled)
    }

    /// The GPU panel (D-117, D-120): for each GPU the run used, in the
    /// order it first used them, its utilization there, else the GPU's own
    /// (`dev`) where the driver sampled no process (GB10), then its memory
    /// there. A run recorded before the GPUs were kept apart shows the
    /// sums over its GPUs.
    fn gpu_panel(&self) -> Option<Panel<'a>> {
        let has_points = |metric| {
            self.chart(metric)
                .is_some_and(|chart| !chart.points.is_empty())
        };
        let mut members = Vec::new();
        for (slot, label) in self.detail.info.gpus.iter().enumerate().take(RUN_GPU_SLOTS) {
            let (Some(utilization), Some(device), Some(memory)) = (
                RunMetric::of_gpu(slot, GpuFigure::Utilization),
                RunMetric::of_gpu(slot, GpuFigure::Device),
                RunMetric::of_gpu(slot, GpuFigure::Memory),
            ) else {
                continue;
            };
            members.push(if has_points(utilization) {
                (
                    utilization,
                    gpu_strip_label("util", label, slot),
                    Paint::Levels,
                )
            } else {
                (device, gpu_strip_label("dev", label, slot), Paint::Levels)
            });
            members.push((memory, gpu_strip_label("mem", label, slot), Paint::Levels));
        }
        // The GPUs past those kept apart are in the sums only.
        if self.detail.info.gpus.len() > RUN_GPU_SLOTS {
            members.push((
                RunMetric::GpuUtilization,
                "util Σ".to_owned(),
                Paint::Levels,
            ));
            members.push((RunMetric::GpuMemory, "mem Σ".to_owned(), Paint::Levels));
        }
        if !members.iter().any(|(metric, ..)| has_points(*metric)) {
            return self.panel(
                self.titled("GPU", RunMetric::GpuMemory),
                &[
                    (RunMetric::GpuUtilization, "util", Paint::Levels),
                    (RunMetric::GpuMemory, "memory", Paint::Levels),
                ],
            );
        }
        self.labelled_panel(String::new(), members)
            .map(|panel| panel.titled_by(self.gpu_title()))
    }

    /// `GPU 0 · RTX 5080, GPU 1 · RTX 3060` in parts: the GPUs the panel
    /// keeps apart with their models, so `util 0` tells which card it is
    /// (D-122), each with its label, whose color it takes (D-123), and how
    /// many more the sums hold.
    fn gpu_title(&self) -> Vec<(String, Option<String>)> {
        let shown = &self.detail.info.gpus[..self.detail.info.gpus.len().min(RUN_GPU_SLOTS)];
        let run = self.run;
        let names: Vec<String> = shown
            .iter()
            .map(|label| {
                run.gpus
                    .iter()
                    .position(|gpu| gpu == label)
                    .and_then(|at| run.gpu_names.get(at))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        let mut parts: Vec<(String, Option<String>)> = gpu_parts(shown, &names)
            .into_iter()
            .map(|(text, gpu)| (text, gpu.map(str::to_owned)))
            .collect();
        let more = self.detail.info.gpus.len() - shown.len();
        if more > 0 {
            parts.push((format!(" +{more}"), None));
        }
        parts
    }

    fn labelled_panel(
        &self,
        title: String,
        members: Vec<(RunMetric, String, Paint)>,
    ) -> Option<Panel<'a>> {
        let strips: Vec<Strip<'a>> = members
            .into_iter()
            .filter_map(|member| self.strip(member))
            .collect();
        let first = strips.first().cloned();
        let mut shown: Vec<Strip<'a>> = strips
            .into_iter()
            .filter(|strip| !strip.series.points.is_empty())
            .collect();
        if shown.is_empty() {
            shown.extend(first);
        }
        (!shown.is_empty()).then_some(Panel {
            title,
            title_parts: Vec::new(),
            strips: shown,
            fold: None,
            strips_fold: None,
        })
    }
}

/// A strip's label of the run's GPU in `slot`, labelled `label`, in the
/// gutter's six columns: `util 3` of GPU 3, `util10` past GPU 9; a GPU
/// labelled without its number (no NVML index) by its letter in the run,
/// `util a`, never a number it does not have.
fn gpu_strip_label(stem: &str, label: &str, slot: usize) -> String {
    let mark = gpu_number(label)
        .filter(|number| *number < 100)
        .map_or_else(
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

fn positive(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value > 0.0)
}

/// `2h 15m`, `3d 4h`: how long a run ran.
pub(super) fn runtime_text(runtime_ns: u64) -> String {
    format_span_seconds(runtime_ns / 1_000_000_000)
}

fn bytes_text(value: Option<f64>) -> String {
    value.map_or_else(
        || NOT_AVAILABLE.to_owned(),
        |value| format_value(value, CanonicalUnit::Bytes),
    )
}

fn count_text(value: Option<f64>) -> String {
    value.map_or_else(
        || NOT_AVAILABLE.to_owned(),
        |value| format_value(value, CanonicalUnit::Count),
    )
}

fn percent_text(value: Option<f64>) -> String {
    value.map_or_else(
        || NOT_AVAILABLE.to_owned(),
        |value| format_value(value, CanonicalUnit::Percent),
    )
}

/// `GPU 0 · RTX 5080, GPU 1 · RTX 3060`: each GPU with its model now, so a
/// label tells which card it is (D-122), in parts, each GPU's with the label
/// whose color it takes (D-123).
pub(super) fn gpu_parts<'a>(
    gpus: &'a [String],
    names: &[String],
) -> Vec<(String, Option<&'a str>)> {
    if gpus.is_empty() {
        return vec![(NOT_AVAILABLE.to_owned(), None)];
    }
    let mut parts = Vec::new();
    for (index, gpu) in gpus.iter().enumerate() {
        if index > 0 {
            parts.push((", ".to_owned(), None));
        }
        let name = names.get(index).map_or("", String::as_str);
        parts.push((
            gpu_with_model(&clean(gpu), &clean(name)),
            Some(gpu.as_str()),
        ));
    }
    parts
}

pub(super) fn status_text(run: &RunRowView) -> String {
    match run.end {
        Some(end) => end.cause.text(),
        None if run.live => RUNNING.to_owned(),
        None => NOT_AVAILABLE.to_owned(),
    }
}

/// Running in the text color, a kill as a warning, any other end muted.
pub(super) const fn status_style(run: &RunRowView, theme: &ThemePalette) -> Style {
    match run.end {
        Some(end) if end.cause.was_killed() => theme.tone_style(crate::format::CellTone::Conflict),
        Some(_) => theme.muted_style(),
        None => theme.text_style(),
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

    #[test]
    fn runtimes_read_in_hours_and_minutes() {
        assert_eq!(runtime_text(135 * 60 * 1_000_000_000), "2h 15m");
        assert_eq!(runtime_text(42 * 1_000_000_000), "42s");
    }
}
