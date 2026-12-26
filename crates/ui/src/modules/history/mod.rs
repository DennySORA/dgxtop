//! History module (D-46, D-48, D-50, D-148): the overview's resources over
//! a longer span, laid out like a monitoring dashboard ([`layout`]), on
//! two pages of charts, each its own tab: the Overview History, the whole
//! machine, and the GPU History, one GPU or all of them compared. Whatever
//! is the same whichever GPU is looked at is on the first, so switching the
//! GPU changes every chart of the second.
//!
//! - the title, with the time shown while that is an earlier one: `[` and
//!   `]` go half of it back and on, `Esc` goes to the present;
//! - the bar row: the sizes of a bar `←`/`→` (and `w`/`W`) step through
//!   (D-78), on the GPU History of a host of several GPUs what its panels
//!   show, all GPUs side by side (D-173) or one of them, `↑`/`↓` (D-107),
//!   and how much of the charts' span is recorded (history starts with
//!   dgxtop);
//! - while the panels do not all fit, a divider joined to the panel's
//!   borders (D-116) that says at its right the panels above and below the
//!   ones shown and the keys scrolling to them;
//! - the panels ([`panels`]) in bands, two side by side on a wide terminal:
//!   on the Overview History the CPU and the memory, the machine's
//!   temperatures and its power, the disk and the network; on the GPU
//!   History the GPU's utilization and memory, its temperature and power.
//!   Each panel is a title over its strips ([`strip`]): a gutter with the
//!   scale, two bars in each column, a legend with the value now, the mean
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

use std::slice::from_ref;
use std::time::Duration;

use dgxtop_core::bars::BarSize;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{DiskHistory, HISTORY_GUTTER_COLUMNS, HistoryView, TimeAxis};
use ratatui::layout::Rect;

use self::axis::{clock_ticks, draw_axis, earlier_time, with_time_keys};
use self::layout::{AXIS_ROWS, HistoryLayout, plan};
use self::panels::{HistoryGpu, Panel, cut_to_fit, gpu_panels, machine_panels};
use self::runs::draw_runs;
use self::strip::{draw_strips, plot_width};
use super::Show;
use super::figures::NOT_READ;
use super::folds::{draw_folded, fold_keys};
use crate::color::Rgb;
use crate::format::{counted, display_width, format_span};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::views::Tab;
use crate::widgets::{
    Choice, RowCursor, Tail, choices_width, draw_choices, draw_divider, draw_panel, draw_rule, say,
};

/// The share of the time shown from which on it counts as all recorded.
const ALL_RECORDED: f64 = 0.99;
/// Between the bar sizes, the GPUs and the note.
const CHOICES_GAP: u16 = 4;
/// Stands before the GPUs to pick from, for all of them.
const EVERY_GPU: &str = "GPU Overview";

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
/// The keys scrolling the Overview History's panels (D-148), the fullest
/// first: with no GPU to pick its `↑`/`↓` scroll too, as PgUp/PgDn still do.
const ARROW_SCROLL_KEYS: [&str; 2] = ["j/k/↑/↓ scroll", "j/k scroll"];
/// The GPU History's (D-107), whose `↑`/`↓` pick the GPU; `^U`/`^D` stand in
/// for PgUp/PgDn (D-111).
const PAGE_SCROLL_KEYS: [&str; 2] = ["PgUp/PgDn/^U/^D scroll", "^U/^D scroll"];

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    match show.ui.shown.tab {
        Tab::ProcessHistory => draw_runs(canvas, area, show),
        tab => draw_charts(canvas, area, tab, show),
    }
}

/// A chart page: the bar row, a divider while the panels scroll, then the
/// panels from the band scrolled to and the axis (module docs).
fn draw_charts(canvas: &mut Canvas<'_>, area: Rect, tab: Tab, show: &Show<'_>) {
    let theme = show.theme;
    let settings = &show.ui.settings;
    let of_gpu = tab == Tab::GpuHistory;
    let history = show.model.modules.history.as_deref();
    let gpus = history.filter(|_| of_gpu).map_or_default(history_gpus);
    let picked = gpus
        .iter()
        .find(|gpu| Some(&gpu.entity_id) == show.ui.gpu.as_ref())
        .or_else(|| gpus.first())
        .filter(|_| gpus.len() == 1 || show.ui.history.one_gpu);
    let keys = if gpus.len() > 1 {
        BAR_SIZE_AND_GPU_KEYS
    } else {
        BAR_SIZE_KEYS
    };
    // Every size but `auto` (D-78).
    let sizes = size_choices(&BarSize::ALL[1..], show.ui.history.charts.bar);
    let picks = gpu_choices(&gpus, picked, theme);
    let axis = history.map(|history| &history.axis);
    let earlier = axis.map_or_default(earlier_time);
    let title = tab.title();
    let taken = choices_width(&sizes) + CHOICES_GAP + 2;
    let title = match picks.iter().find(|choice| choice.chosen) {
        // Where its choice has no room, the title says what the page shows.
        Some(chosen) if taken + choices_width(from_ref(chosen)) > area.width => {
            format!("{title} · {}{earlier}", chosen.text)
        }
        _ => format!("{title}{earlier}"),
    };
    let keys = with_time_keys(keys, axis);
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let inner = draw_panel(canvas, area, &title, &keys, theme);
    let Some(history) = history else {
        say(canvas, inner, NOT_READ, theme);
        return;
    };
    let mut rows = RowCursor::new(inner);
    if let Some(row) = rows.next_row() {
        draw_bar_row(canvas, row, (sizes, picks), &recorded_notes(history), theme);
    }
    let panels = if of_gpu {
        let gpu = picked.map(|gpu| &gpu.entity_id);
        gpu_panels(history, gpu, settings, theme)
    } else {
        machine_panels(history, settings, theme)
    };
    if panels.is_empty() {
        let nothing = if of_gpu {
            "no GPU to chart"
        } else {
            "no series to chart yet"
        };
        say(canvas, rows.rest().unwrap_or_default(), nothing, theme);
        return;
    }
    let band_rows = rows.remaining().saturating_sub(AXIS_ROWS);
    let panels = cut_to_fit(panels, band_rows.saturating_sub(1));
    let (strips, first) = (strip_counts(&panels), show.ui.page());
    let mut layout = plan(inner.width, band_rows, &strips, first);
    // Panels that do not all fit scroll under a divider (D-116), which
    // takes a row from them.
    if layout.above.bands + layout.below.bands > 0
        && let Some(row) = rows.next_row()
    {
        layout = plan(inner.width, band_rows.saturating_sub(1), &strips, first);
        let keys = if of_gpu {
            PAGE_SCROLL_KEYS
        } else {
            ARROW_SCROLL_KEYS
        };
        let tails = scroll_tails(layout.above.panels, layout.below.panels, keys);
        draw_divider(canvas, row, &tails, theme);
    }
    let bands = (&layout, panels.as_slice());
    draw_bands(canvas, &mut rows, bands, &history.axis, theme);
    canvas.pages(layout.above.bands, layout.below.bands);
}

/// The strips of each panel, as the layout counts them.
fn strip_counts(panels: &[Panel<'_>]) -> Vec<u16> {
    let counts = panels.iter().map(|panel| panel.strips.len());
    counts.map(saturate_u16).collect()
}

/// The bands of `layout`, each its panels side by side, then the time axis
/// under each column of them.
fn draw_bands(
    canvas: &mut Canvas<'_>,
    rows: &mut RowCursor,
    (layout, panels): (&HistoryLayout, &[Panel<'_>]),
    axis: &TimeAxis,
    theme: &ThemePalette,
) {
    let mut columns = 1;
    for band in &layout.bands {
        let Some(area) = rows.take(band.rows) else {
            break;
        };
        for (column, panel) in (0..).zip(&panels[band.panels.clone()]) {
            draw_history_panel(canvas, layout.column(area, column), panel, axis, theme);
            columns = columns.max(column + 1);
        }
    }
    let Some(row) = rows.next_row() else { return };
    let width = plot_width(layout.panel_width);
    let ticks = clock_ticks(axis, width);
    for column in 0..columns {
        let under = layout.column(row, column);
        let plot = Rect {
            x: under.x + HISTORY_GUTTER_COLUMNS,
            width,
            ..under
        };
        draw_axis(canvas, plot, &ticks, theme);
    }
}

/// `Memory used ────── m fold · s pressure`: the title, each GPU it lists in
/// its color (D-123), a rule to the panel's edge and the keys that fold the
/// panel (D-114) or some of its strips away (D-144); under it the strips.
fn draw_history_panel(
    canvas: &mut Canvas<'_>,
    area: Rect,
    panel: &Panel<'_>,
    axis: &TimeAxis,
    theme: &ThemePalette,
) {
    if let Some(fold) = panel.fold.filter(|_| panel.strips.is_empty()) {
        draw_folded(canvas, area, &panel.title, fold, theme);
        return;
    }
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        let style = theme.section_title_style(&panel.title);
        let title = theme.gpu_spans(&panel.title, style);
        let hue = style.fg.map_or_else(Rgb::default, Rgb::from);
        let folds = [panel.fold, panel.strips_fold].into_iter().flatten();
        let keys: Vec<String> = folds.map(fold_keys).collect();
        draw_rule(
            canvas,
            row,
            (&title, hue),
            &[("", &keys.join(" · "))],
            theme,
        );
    }
    if let Some(area) = rows.rest() {
        draw_strips(canvas, area, &panel.strips, axis, theme);
    }
}

/// What a chart page's divider says while its panels scroll (D-116): the
/// panels above and below the ones shown, both ways told even in the short
/// form, with the keys scrolling to them.
fn scroll_tails(above: usize, below: usize, [full, short]: [&'static str; 2]) -> Vec<Tail> {
    let told = |name: fn(usize) -> String| {
        let sides = [(above, "above"), (below, "below")].into_iter();
        let sides = sides.filter(|(count, _)| *count > 0);
        let sides: Vec<String> = sides
            .map(|(count, side)| format!("{} {side}", name(count)))
            .collect();
        sides.join(" · ")
    };
    let long = told(|count| counted(count, "panel"));
    let brief = told(|count| count.to_string());
    vec![
        (long.clone(), full),
        (long, short),
        (brief.clone(), short),
        (brief, ""),
    ]
}

/// The `sizes` a bar can have, which is `chosen`.
fn size_choices(sizes: &[BarSize], chosen: BarSize) -> Vec<Choice> {
    let sizes = sizes.iter().map(|size| Choice {
        text: size.token().to_owned(),
        chosen: *size == chosen,
        color: None,
        hit: Hit::Bar(*size),
    });
    sizes.collect()
}

/// All `gpus` together, which show while none is `picked`, then each of them;
/// nothing where there is no choice.
fn gpu_choices(
    gpus: &[HistoryGpu],
    picked: Option<&HistoryGpu>,
    theme: &ThemePalette,
) -> Vec<Choice> {
    if gpus.len() < 2 {
        return Vec::new();
    }
    let every = Choice {
        text: EVERY_GPU.to_owned(),
        chosen: picked.is_none(),
        color: None,
        hit: Hit::EveryGpu,
    };
    let each = gpus.iter().map(|gpu| Choice {
        text: gpu.name.clone(),
        chosen: Some(gpu) == picked,
        color: theme.gpu_label_color(&gpu.name),
        hit: Hit::Gpu(gpu.entity_id.clone()),
    });
    std::iter::once(every).chain(each).collect()
}

/// ` 1s  5s  15s … 24h `, the size a bar has lit, then the GPUs to pick
/// from, and at the right end the first of `notes` that fits.
fn draw_bar_row(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (sizes, gpus): (Vec<Choice>, Vec<Choice>),
    notes: &[String],
    theme: &ThemePalette,
) {
    let beside = |rest: Rect| Rect {
        x: rest.right().min(rest.x + CHOICES_GAP),
        width: rest.width.saturating_sub(CHOICES_GAP),
        ..rest
    };
    let mut rest = beside(draw_choices(canvas, row, "bar", sizes, theme));
    if !gpus.is_empty() {
        rest = beside(draw_choices(canvas, rest, "gpu", gpus, theme));
    }
    let width = |note: &str| saturate_u16(display_width(note));
    if let Some(note) = notes.iter().find(|note| width(note) < rest.width) {
        let x = rest.right() - width(note) - 1;
        let cells = canvas.buffer_mut();
        cells.set_string(x, rest.y, note, theme.muted_style());
    }
}

/// `recorded 1h 12m of 6h · history starts with dgxtop`, then without the
/// why, while the time shown is only partly recorded (D-51): kept in memory
/// only, the history starts with dgxtop; kept on disk, it lacks the times
/// dgxtop did not run.
fn recorded_notes(history: &HistoryView) -> Vec<String> {
    let axis = &history.axis;
    let recorded = history.charts.iter().map(|chart| chart.held_s);
    let Some(recorded) = recorded.reduce(f64::max) else {
        return Vec::new();
    };
    // The last bar is only filling yet.
    let passed = axis.end_s().min(axis.recorded.1 + 1) - axis.start_s();
    if recorded >= passed.to_f64_lossy() * ALL_RECORDED {
        return Vec::new();
    }
    let why = match history.disk {
        DiskHistory::Off => "history starts with dgxtop",
        DiskHistory::On => "only while dgxtop runs",
        DiskHistory::Failed(_) => "disk history unavailable",
    };
    let recorded = Duration::try_from_secs_f64(recorded).unwrap_or_default();
    let recorded = format_span(recorded.as_secs());
    let span = format_span(axis.span_s().unsigned_abs());
    let note = format!("recorded {recorded} of {span}");
    vec![format!("{note} · {why}"), note]
}

#[cfg(test)]
mod tests;
