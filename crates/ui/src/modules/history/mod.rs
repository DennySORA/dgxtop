//! History module (D-46, D-48, D-50, D-148): the overview's resources over
//! a longer span, laid out like a monitoring dashboard ([`layout`]), on
//! two pages of charts, each its own tab: the Overview History, the whole
//! machine, and the GPU History, one GPU. Whatever is the same whichever
//! GPU is looked at is on the first, so switching the GPU changes every
//! chart of the second.
//!
//! - the bar-size row: the bar sizes `←`/`→` (and `w`/`W`) step through
//!   (D-78), on the GPU History of a host of several GPUs the GPU its
//!   panels show, `↑`/`↓` (D-107), and how much of the charts' span is
//!   recorded (history starts with dgxtop);
//! - while the panels do not all fit, a divider joined to the panel's
//!   borders (D-116) that says at its right the panels above and below the
//!   ones shown and the keys scrolling to them;
//! - the panels ([`panels`]) in bands, two side by side on a wide terminal:
//!   on the Overview History the CPU and the memory, the machine's
//!   temperatures and its power, the disk and the network; on the GPU
//!   History the GPU's utilization and memory, its temperature and power.
//!   Each panel is a title over its strips ([`strip`]): a gutter with the
//!   scale, one block column a bar, a legend with the value now, the mean
//!   and the peak;
//! - the time axis under each column of panels ([`axis`]).
//!
//! The GPUs' 1 h to 24 h table of D-48 is gone (D-107): the charts and
//! their bar sizes show the same.
//!
//! Its other pages are the Process History tab ([`runs`], D-75, D-76).

mod axis;
mod layout;
mod panels;
mod run_header;
mod runs;
mod strip;

pub(crate) use self::panels::history_gpus;

use dgxtop_core::identity::EntityId;
use dgxtop_core::tiers::BarSize;
use dgxtop_core::view::{DiskHistory, HISTORY_GUTTER_COLUMNS, HistoryView};
use ratatui::layout::Rect;
use ratatui::text::Span;

use self::axis::{Tick, clock_ticks, render_axis};
use self::layout::{AXIS_ROWS, BAR_ROWS, HistoryLayout, plan_folded};
use self::panels::{HistoryGpu, Page, Panel, Strip, panels, shown_gpu};
use self::runs::render_runs;
use self::strip::{Window, plot_width, render_strip, tallest_column};
use super::Show;
use super::common::{RowCursor, fitting_keys, message, no_data, panel_with_keys};
use super::folds::{draw_folded, fold_keys};
use crate::color::Rgb;
use crate::format::{clean, counted, display_width, format_span_ns};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::Folds;
use crate::theme::ThemePalette;
use crate::views::HistoryPage;
use crate::widgets::{Choice, Tail, draw_choices, draw_divider, draw_rule};
use dgxtop_core::num::ToF64Lossy;

/// Share of the window below which the bar says how much is recorded.
const FULL_COVERAGE: f64 = 0.99;

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let modules = &show.model.modules;
    let page = show.ui.history.page;
    let history = modules.history.as_deref();
    let several_gpus = history.is_some_and(|history| history_gpus(history).len() > 1);
    // The runs' filter shows in the list's title (D-113).
    let filter = clean(show.ui.history.filter.text().trim());
    let list_title = if filter.is_empty() {
        "Process History".to_owned()
    } else {
        format!("Process History · /{filter}")
    };
    let (title, keys): (&str, &[&str]) = match page {
        HistoryPage::Machine => ("Overview History", BAR_SIZE_KEYS),
        HistoryPage::Gpu if several_gpus => ("GPU History", BAR_SIZE_AND_GPU_KEYS),
        HistoryPage::Gpu => ("GPU History", BAR_SIZE_KEYS),
        HistoryPage::Runs => (&list_title, PROCESS_LIST_KEYS),
        // The keys turning a run's pages are on its divider (D-116).
        HistoryPage::Run => ("Process History · run", PROCESS_DETAIL_KEYS),
    };
    let keys = fitting_keys(area.width, title, keys);
    let inner = panel_with_keys(canvas, area, title, keys, theme);
    if !page.is_charts() {
        if let Some(runs) = modules.process_history.as_deref() {
            render_runs(canvas, inner, runs, show);
        } else {
            message(
                canvas,
                inner,
                &no_data("process history"),
                theme.muted_style(),
            );
        }
        return;
    }
    let Some(history) = history else {
        message(canvas, inner, &no_data("history"), theme.muted_style());
        return;
    };
    let gpu = shown_gpu(history, show.ui.history.gpu.as_ref());
    let page = if page == HistoryPage::Gpu {
        Page::Gpu(gpu.as_ref())
    } else {
        Page::Overview
    };
    render_history(canvas, inner, (history, page), show);
}

/// The bar-size row, a divider while the panels scroll, the panels of
/// `page` from the band scrolled to, and the axis (module docs).
fn render_history(
    canvas: &mut Canvas<'_>,
    inner: Rect,
    (history, page): (&HistoryView, Page<'_>),
    show: &Show<'_>,
) {
    let folds = &show.ui.folds;
    // Folded panels keep their title row, first, and give the others
    // their rows; the others pair up as if they were not there (D-114).
    let (folded, open): (Vec<Panel<'_>>, Vec<Panel<'_>>) = panels(history, page)
        .into_iter()
        .map(|panel| panel.with_strips_folded(folds))
        .partition(|panel| is_folded(panel, folds));
    let folded_count = folded.len();
    let panels: Vec<Panel<'_>> = folded.into_iter().chain(open).collect();
    let strips: Vec<u16> = panels
        .iter()
        .map(|panel| saturate_u16(panel.strips.len()))
        .collect();
    let band_rows = inner.height.saturating_sub(BAR_ROWS + AXIS_ROWS);
    let first = usize::from(show.ui.history.first);
    let mut layout = plan_folded(inner.width, band_rows, (&strips, folded_count), first);
    // Panels that do not all fit scroll under a divider (D-116), which
    // takes a row from them.
    let scrolls = layout.bands_above + layout.bands_below > 0;
    if scrolls {
        let band_rows = band_rows.saturating_sub(1);
        layout = plan_folded(inner.width, band_rows, (&strips, folded_count), first);
    }
    let mut rows = RowCursor::new(inner);
    if let Some(row) = rows.next_row() {
        // Only the GPU History has a GPU to pick (D-148).
        let picker = match page {
            Page::Gpu(shown) => GpuPicker {
                gpus: history_gpus(history),
                shown,
            },
            Page::Overview => GpuPicker {
                gpus: Vec::new(),
                shown: None,
            },
        };
        render_bar_size_row(canvas, row, (history, &picker), show);
    }
    if panels.is_empty() {
        if let Some(body) = rows.rest() {
            let nothing = match page {
                Page::Overview => "no series to chart yet",
                Page::Gpu(_) => "no GPU to chart",
            };
            message(canvas, body, nothing, show.theme.muted_style());
        }
        return;
    }
    if scrolls && let Some(row) = rows.next_row() {
        let forms = scroll_forms(layout.panels_above, layout.panels_below, scroll_keys(page));
        draw_divider(canvas, row, &forms, show.theme);
    }
    let window = Window {
        start_ns: history.start_utc_ns,
        end_ns: history.end_utc_ns,
    };
    render_bands(canvas, &mut rows, (&layout, &panels), window, show);
    if let Some(axis) = rows.next_row() {
        // The bars follow the local clock (D-82), so the axis reads it.
        let span = (utc_i64(window.start_ns), utc_i64(window.end_ns));
        render_axes(
            canvas,
            axis,
            &layout,
            |width| clock_ticks(span, history.utc_offset_s, width),
            show.theme,
        );
    }
    canvas.pages(layout.bands_above, layout.bands_below);
}

/// The GPUs of the bar-size row's picker and the one shown (D-107).
struct GpuPicker<'a> {
    gpus: Vec<HistoryGpu>,
    shown: Option<&'a EntityId>,
}

impl GpuPicker<'_> {
    /// `GPU 0 · RTX 5080`: each GPU in its color (D-123), in the order of
    /// `gpus`, the shown one marked; none on a host of one GPU.
    fn choices(&self, theme: &ThemePalette) -> Vec<Choice> {
        if self.gpus.len() < 2 {
            return Vec::new();
        }
        self.gpus
            .iter()
            .map(|gpu| Choice {
                text: gpu.chip.clone(),
                chosen: self.shown == Some(&gpu.entity_id),
                color: theme.gpu_label_color(&gpu.label),
            })
            .collect()
    }
}

/// The bands of `layout`, each its panels side by side, from the rows'
/// next row on.
fn render_bands(
    canvas: &mut Canvas<'_>,
    rows: &mut RowCursor,
    (layout, panels): (&HistoryLayout, &[Panel<'_>]),
    window: Window,
    show: &Show<'_>,
) {
    for (band, members) in layout.bands.iter().enumerate() {
        let Some(area) = rows.take(layout.band_height(band)) else {
            break;
        };
        for (column, &position) in members.iter().enumerate() {
            let x = area.x + layout.panel_offset(saturate_u16(column));
            let panel_area = Rect::new(x, area.y, layout.panel_width, area.height);
            let panel = &panels[position];
            match panel.fold {
                Some(fold) if show.ui.folds.contains(fold) => {
                    draw_folded(canvas, panel_area, &panel.title, fold, show.theme);
                }
                _ => render_panel(canvas, panel_area, panel, window, show.theme),
            }
        }
    }
}

/// A panel's title rule, then its strips sharing the rows under it: the
/// band's strip height each, and more for a panel of fewer strips than the
/// other panel of its band (the power panel leads with the host's power,
/// D-106), so no rows stay blank under it.
fn render_panel(
    canvas: &mut Canvas<'_>,
    area: Rect,
    panel: &Panel<'_>,
    window: Window,
    theme: &ThemePalette,
) {
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        draw_title(canvas, row, panel, theme);
    }
    let alone = panel.strips.len() == 1;
    let rate_scale = panel
        .is_rate()
        .then(|| tallest_column(&panel.strips, window, plot_width(area.width)))
        .flatten();
    let shares = strip_shares(rows.remaining(), panel.strips.len());
    for (strip, strip_rows) in panel.strips.iter().zip(shares) {
        let Some(strip_area) = rows.take(strip_rows) else {
            break;
        };
        let strip = Strip {
            scale: rate_scale.or(strip.scale),
            ..strip.clone()
        };
        render_strip(canvas, strip_area, (&strip, alone), window, theme);
    }
}

/// `rows` shared by `strips` strips, the first ones a row taller while
/// some are left over.
fn strip_shares(rows: u16, strips: usize) -> Vec<u16> {
    let count = saturate_u16(strips).max(1);
    let (each, extra) = (rows / count, rows % count);
    (0..count)
        .map(|index| each + u16::from(index < extra))
        .collect()
}

/// `GPU power ────── p fold`: the title, a rule to the panel's edge and the
/// key folding the panel away (D-114), with the key that folds some of its
/// strips away (D-144, `m fold · s pressure`).
fn draw_title(canvas: &mut Canvas<'_>, row: Rect, panel: &Panel<'_>, theme: &ThemePalette) {
    let lead = title_spans(panel, theme);
    let title = theme.section_title_style(&panel.title);
    let hue = title.fg.map_or_else(Rgb::default, Rgb::from);
    draw_rule(
        canvas,
        row,
        (&lead, hue),
        &[("", &panel_keys(panel))],
        theme,
    );
}

/// The panel's title in its resource's color (D-74), each GPU it names in
/// that GPU's (D-123).
fn title_spans(panel: &Panel<'_>, theme: &ThemePalette) -> Vec<Span<'static>> {
    let style = theme.section_title_style(&panel.title);
    if panel.title_parts.is_empty() {
        return vec![Span::styled(clean(&panel.title), style)];
    }
    panel
        .title_parts
        .iter()
        .map(|(text, gpu)| {
            let style = gpu
                .as_deref()
                .map_or(style, |gpu| theme.gpu_style(gpu, style));
            Span::styled(clean(text), style)
        })
        .collect()
}

/// `m fold · s pressure`: the keys a panel names on its title, the one
/// that folds it away (D-114) and the one that folds some of its strips
/// away (D-144).
fn panel_keys(panel: &Panel<'_>) -> String {
    let strips = panel.strips_fold.as_ref().map(|fold| fold.id);
    let keys: Vec<String> = [panel.fold, strips]
        .into_iter()
        .flatten()
        .map(fold_keys)
        .filter(|keys| !keys.is_empty())
        .collect();
    keys.join(" · ")
}

/// Whether the user folded `panel` (D-114).
fn is_folded(panel: &Panel<'_>, folds: &Folds) -> bool {
    panel.fold.is_some_and(|fold| folds.contains(fold))
}

/// The time axis under each column of panels, `ticks` of a plot's width.
fn render_axes(
    canvas: &mut Canvas<'_>,
    row: Rect,
    layout: &HistoryLayout,
    ticks: impl Fn(u16) -> Vec<Tick>,
    theme: &ThemePalette,
) {
    let columns = layout.bands.iter().map(Vec::len).max().unwrap_or(1);
    for column in 0..saturate_u16(columns) {
        let x = row.x + layout.panel_offset(column) + HISTORY_GUTTER_COLUMNS;
        let width = plot_width(layout.panel_width);
        render_axis(canvas, row, (x, width), ticks(width), theme);
    }
}

/// The keys scrolling the GPU History's panels (D-107; `^U`/`^D` stand in
/// for PgUp/PgDn, D-111), the fullest first: its `↑`/`↓` pick the GPU.
const PAGE_SCROLL_KEYS: [&str; 2] = ["PgUp/PgDn/^U/^D scroll", "^U/^D scroll"];
/// The keys scrolling the Overview History's panels (D-148): with no GPU
/// to pick its `↑`/`↓` scroll too, as PgUp/PgDn still do.
const ARROW_SCROLL_KEYS: [&str; 2] = ["j/k/↑/↓ scroll", "j/k scroll"];

/// The keys the divider of `page` names for scrolling its panels.
const fn scroll_keys(page: Page<'_>) -> [&'static str; 2] {
    match page {
        Page::Overview => ARROW_SCROLL_KEYS,
        Page::Gpu(_) => PAGE_SCROLL_KEYS,
    }
}

/// What a chart page's divider says while its panels scroll (D-116): the
/// panels above and below the ones shown, both ways told even in the short
/// form, with the `keys` scrolling to them; nothing while every panel
/// shows.
fn scroll_forms(above: usize, below: usize, keys: [&'static str; 2]) -> Vec<Tail> {
    let panels = |count: usize| counted(count, "panel");
    let (long, short) = match (above, below) {
        (0, 0) => return Vec::new(),
        (above, 0) => (format!("{} above", panels(above)), format!("{above} above")),
        (0, below) => (format!("{} below", panels(below)), format!("{below} below")),
        (above, below) => (
            format!("{} above · {} below", panels(above), panels(below)),
            format!("{above} above · {below} below"),
        ),
    };
    vec![
        (long.clone(), keys[0]),
        (long, keys[1]),
        (short.clone(), keys[1]),
        (short, ""),
    ]
}

/// The keys acting on a chart page, at the right of its title (D-70), the
/// fullest that fits first: the letters stand in for the arrows on a
/// keyboard without them (D-111).
const BAR_SIZE_KEYS: &[&str] = &["h/l/←/→ bar size", "h/l bar size"];
/// The GPU History's on a host of several GPUs (D-107). Each panel names
/// its own fold key (D-114).
const BAR_SIZE_AND_GPU_KEYS: &[&str] = &[
    "h/l/←/→ bar size · j/k/↑/↓ GPU",
    "h/l bar size · j/k GPU",
    "h/l bar size",
];
/// The keys of the process history's pages (D-72, D-75, D-108), the
/// fullest that fits first.
const PROCESS_LIST_KEYS: &[&str] = &[
    "j/k/↑/↓ select · g/G top/end · Space mark · a all · d delete · / filter · Enter open",
    "g top · Space mark · a all · d delete · / filter · Enter open",
    "Space mark · d delete · / filter · Enter open",
    "Space mark · d delete · Enter open",
];
/// An opened run's: the keys turning its pages are on its divider (D-116).
const PROCESS_DETAIL_KEYS: &[&str] = &[
    "h/l/←/→ bar · Enter back · e command · y copy · d delete",
    "h/l bar · Enter back · e command · y copy · d delete",
    "h/l bar · Enter back · y copy · d delete",
    "Enter back · d delete",
];

/// ` 1m  5m  10m … 24h ` with the current size marked, the GPU picker on
/// a host of several, then at the right how much of the charts' span is
/// recorded, as much as fits.
fn render_bar_size_row(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (history, picker): (&HistoryView, &GpuPicker<'_>),
    show: &Show<'_>,
) {
    let theme = show.theme;
    // The chart pages' bar sizes (D-78): every size but `auto`.
    let rest = draw_bar_sizes(
        canvas,
        row,
        &BarSize::fixed().collect::<Vec<_>>(),
        show.ui.history.charts_bar,
        theme,
    );
    let places = draw_choices(canvas, rest, "gpu", &picker.choices(theme), theme);
    for (place, gpu) in places.iter().zip(&picker.gpus) {
        canvas.hit(*place, Hit::HistoryGpu(gpu.entity_id.clone()));
    }
    let notes = bar_notes(recorded_note(history), why_partly(&history.disk));
    draw_note(canvas, right_of(&places, rest), &notes, theme);
}

/// What is left of `row` beside the choices at `places`.
fn right_of(places: &[Rect], row: Rect) -> Rect {
    let start = places
        .last()
        .map_or(row.x, |place| place.right() + PICKER_GAP);
    Rect::new(start, row.y, row.right().saturating_sub(start), 1)
}

/// Between the bar sizes, the GPUs and the note.
const PICKER_GAP: u16 = 4;

/// The sizes a bar may have, `current` lit; what is left of the row.
fn draw_bar_sizes(
    canvas: &mut Canvas<'_>,
    row: Rect,
    sizes: &[BarSize],
    current: BarSize,
    theme: &ThemePalette,
) -> Rect {
    let choices: Vec<Choice> = sizes
        .iter()
        .map(|size| Choice {
            text: size.token().to_owned(),
            chosen: *size == current,
            color: None,
        })
        .collect();
    let places = draw_choices(canvas, row, "bar", &choices, theme);
    for (place, size) in places.iter().zip(sizes) {
        canvas.hit(*place, Hit::Bar(*size));
    }
    right_of(&places, row)
}

/// The first of `notes` that fits, at the right end of `area`.
fn draw_note(canvas: &mut Canvas<'_>, area: Rect, notes: &[String], theme: &ThemePalette) {
    let width = |note: &String| saturate_u16(display_width(note));
    let Some(note) = notes.iter().find(|note| width(note) < area.width) else {
        return;
    };
    let x = area.right() - width(note) - 1;
    canvas
        .buffer_mut()
        .set_string(x, area.y, note, theme.muted_style());
}

/// Why a window is only partly recorded (D-51): without the archive the
/// history starts with dgxtop; with it, it is recorded while dgxtop runs;
/// an archive that cannot be read is said so.
const fn why_partly(disk: &DiskHistory) -> &'static str {
    match disk {
        DiskHistory::Off => "history starts with dgxtop",
        DiskHistory::On => "only while dgxtop runs",
        DiskHistory::Failed(_) => "disk history unavailable",
    }
}

/// The bar-size row's notes in the order tried: how much of the window is
/// recorded and why, then the record alone; none while all of it is.
fn bar_notes(recorded: Option<String>, why: &str) -> Vec<String> {
    recorded.map_or_else(Vec::new, |recorded| {
        vec![format!("{recorded} · {why}"), recorded]
    })
}

/// `recorded 1h 12m of 6h` while the window is only partly recorded.
fn recorded_note(history: &HistoryView) -> Option<String> {
    let recorded = history
        .charts
        .iter()
        .filter_map(|chart| chart.covered_ns)
        .max()?;
    if nanos_to_seconds(recorded) >= nanos_to_seconds(history.requested_span_ns) * FULL_COVERAGE {
        return None;
    }
    Some(format!(
        "recorded {} of {}",
        recorded_text(recorded / 1_000_000_000),
        format_span_ns(history.requested_span_ns)
    ))
}

/// A wall-clock time of the view as the axis takes it.
fn utc_i64(utc_ns: u64) -> i64 {
    i64::try_from(utc_ns).unwrap_or(i64::MAX)
}

/// Seconds of `nanos`.
pub(super) fn nanos_to_seconds(nanos: u64) -> f64 {
    let nanos = nanos.to_f64_lossy();
    nanos / 1e9
}

/// `1h 12m`, `45m`, `2h`, `30s`: recorded time, in whole minutes past the
/// first.
fn recorded_text(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

#[cfg(test)]
mod tests;
