//! Memory module in the reference layout (D-38), one subject a row, each
//! row led by its label in a column of its own and in a color of its own
//! (D-143):
//!
//! - `RAM`: the RAM in use and, where a GPU shares it, what the system
//!   itself holds of it (D-36, D-69);
//! - `GPU`: what each tracked GPU process holds of it, in its color (D-64),
//!   and the others in gray, on three lines at most, which scroll (D-70);
//! - `used`: the bar, divided the same way, the used percentage and under
//!   them the used chart (D-43), a column of which that would be lower than
//!   a row is drawn a row high so both colors show (D-134);
//! - `avail`: what is left to use and its share of the RAM, in the level
//!   color of how little that is, then cache and buffers;
//! - `swap`: the swap in use, its share, and what moves in and out of it
//!   (D-135);
//! - last, only while they have something to say, the memory's stall
//!   pressure and the OOM kills.

use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{MemoryView, MetricCell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::figures::{NOT_READ, flow, gap, glance, named, separator, swatch};
use super::{Show, pressure};
use crate::color::Rgb;
use crate::format::{clean, format_percent, format_value, value_text};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Curve, Hit};
use crate::theme::{LevelScale, MemoryRow, ThemePalette};
use crate::widgets::{
    Chart, EMPTY_PANEL_ROWS, Meter, RowCursor, Segment, draw_empty_panel, draw_panel,
};

/// Rows of the used bar with its chart (D-43), and those with the border and
/// the RAM's.
const USED_ROWS: u16 = 4;
const FIXED_ROWS: u16 = 3 + USED_ROWS;
/// Most rows of the GPU processes (D-69).
const MAX_GPU_ROWS: usize = 3;
/// Columns they leave free to tell what is hidden: `  ▲9 ▼9`.
const HIDDEN_WIDTH: u16 = 8;
/// The keys acting on the panel while they scroll (D-70).
const SCROLL_KEYS: &[&str] = &["h/l/←/→ scroll GPU", "←/→ scroll GPU", "←/→ GPU"];
/// The label column (D-143): its widest label, `avail`, and a space.
const LABEL_WIDTH: u16 = 6;
/// Columns of a share (`45.3%`, `100%`).
const PERCENT_WIDTH: u16 = 5;
const MIB: f64 = 1024.0 * 1024.0;

/// The rows it takes in a panel `width` wide.
pub(crate) fn rows(show: &Show<'_>, width: u16) -> u16 {
    let Some(memory) = show.model.modules.memory.as_deref() else {
        return EMPTY_PANEL_ROWS;
    };
    let width = width.saturating_sub(2);
    let gpu = gpu_lines(memory, width, show.theme).len();
    let below = lines_below(memory, width, usize::MAX, show.theme).len();
    FIXED_ROWS + saturate_u16(gpu.min(MAX_GPU_ROWS) + below)
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(memory) = show.model.modules.memory.as_deref() else {
        draw_empty_panel(canvas, area, "Memory", NOT_READ, theme);
        return;
    };
    // What is below the chart wraps where that leaves the GPU processes a
    // row; they take what is left, up to their most.
    let width = area.width.saturating_sub(2);
    let room = usize::from(area.height.saturating_sub(FIXED_ROWS));
    let shared = memory.gpu_resident.is_some();
    let below = lines_below(memory, width, room.saturating_sub(shared.into()), theme);
    let room = room.saturating_sub(below.len()).clamp(1, MAX_GPU_ROWS);
    let gpu = GpuLines::of(memory, width, (room, show.ui.memory_scroll), theme);

    let title = if shared {
        "Memory · shared with GPU"
    } else {
        "Memory"
    };
    let keys = gpu.hidden.map_or_default(|_| SCROLL_KEYS);
    let inner = draw_panel(canvas, area, title, keys, theme);
    if inner.height == 1 {
        // The only row says all of it on the bar.
        let value = [&memory.used, &memory.total].map(value_text).join(" / ");
        draw_used(canvas, inner, memory, ("RAM", &value), theme);
        return;
    }
    let mut rows = RowCursor::new(inner);
    rows.write(canvas, &[ram_line(memory, theme)]);
    if let Some(area) = rows.take(saturate_u16(gpu.lines.len())) {
        RowCursor::new(area).write(canvas, &gpu.lines);
        if let Some((above, below)) = gpu.hidden {
            canvas.hit(area, Hit::MemoryProcesses);
            canvas.pages(above, below);
        }
    }
    // The chart takes the rows the others leave, so none stays blank where
    // the CPU panel beside it is taller (D-70).
    let used = rows.remaining().saturating_sub(saturate_u16(below.len()));
    if let Some(area) = rows.take(used.max(USED_ROWS)) {
        let share = share_of(&memory.used, &memory.total);
        let share = share.map(|share| format_percent(share * 100.0));
        let value = share.unwrap_or_else(|| value_text(&memory.used));
        draw_used(canvas, area, memory, ("used", &value), theme);
    }
    rows.write(canvas, &below);
}

/// A row's label in the label column, in the row's color (D-143).
fn row_label(label: &str, row: MemoryRow, theme: &ThemePalette) -> Span<'static> {
    let width = usize::from(LABEL_WIDTH);
    Span::styled(format!("{label:<width$}"), theme.memory_row_style(row))
}

/// `RAM   90.0 GiB / 122 GiB │ ■ OS 20.2 GiB`: what the system holds is the
/// used RAM less what the GPUs do. The percentage is on the used row.
fn ram_line(memory: &MemoryView, theme: &ThemePalette) -> Line<'static> {
    let mut line = Line::from(row_label("RAM", MemoryRow::Ram, theme));
    line.extend(of_whole(&memory.used, &memory.total, theme));
    if let Some((used, gpu)) = memory.used.value_f64().zip(gpu_share(memory)) {
        let system = (used - gpu).max(0.0);
        line.push_span(separator(theme));
        line.extend(holding("OS", system, theme.os_memory_color(), theme));
    }
    line
}

/// `85.1 GiB / 122 GiB`: a part, then the whole it is of, set back.
fn of_whole(part: &MetricCell, whole: &MetricCell, theme: &ThemePalette) -> Vec<Span<'static>> {
    vec![
        Span::styled(value_text(part), theme.text_style()),
        Span::styled(format!(" / {}", value_text(whole)), theme.label_style()),
    ]
}

/// `■ train 6.0 GiB`, the marker in the color of its part of the bar.
fn holding(name: &str, bytes: f64, color: Color, theme: &ThemePalette) -> [Span<'static>; 3] {
    let bytes = format_value(bytes, Unit::Bytes);
    let bytes = Span::styled(bytes, theme.text_style());
    [swatch(color), named(name, theme), bytes]
}

/// What the GPUs hold of the RAM, once it is read.
fn gpu_share(memory: &MemoryView) -> Option<f64> {
    memory.gpu_resident.as_ref()?.value_f64()
}

/// What the GPU processes without a color hold: as their process lists
/// count it (D-142), which does not move while a tracked process's memory
/// does; until those lists are known, the GPU share less the tracked
/// processes, read at another moment than they.
fn other_bytes(memory: &MemoryView) -> f64 {
    let counted = memory.gpu_other_bytes.map(ToF64Lossy::to_f64_lossy);
    counted.unwrap_or_else(|| {
        let shares = memory.gpu_processes.iter();
        let tracked: u64 = shares.map(|share| share.bytes).sum();
        let others = gpu_share(memory).unwrap_or_default() - tracked.to_f64_lossy();
        others.max(0.0).round()
    })
}

/// `GPU   ■ train 6.0 GiB  ■ serve 2.0 GiB  ■ other 1.0 GiB` (D-69), as
/// many on a line as fit; none while no GPU process holds any of the RAM.
fn gpu_lines(memory: &MemoryView, width: u16, theme: &ThemePalette) -> Vec<Line<'static>> {
    let shares = memory.gpu_processes.iter().map(|share| {
        let color = theme.process_color(share.slot);
        holding(
            &clean(&share.name),
            share.bytes.to_f64_lossy(),
            color,
            theme,
        )
    });
    let others = Some(other_bytes(memory)).filter(|bytes| *bytes > 0.0);
    let others = others.map(|bytes| {
        let color = theme.other_processes_color();
        holding("other", bytes, color, theme)
    });
    let mut held = shares.chain(others).peekable();
    if held.peek().is_none() {
        return Vec::new();
    }
    let label = row_label("GPU", MemoryRow::Gpu, theme);
    flow(label, held, &gap(theme), width)
}

/// The lines of the GPU processes in sight and, where they scroll, how many
/// are hidden above and below them.
struct GpuLines {
    lines: Vec<Line<'static>>,
    hidden: Option<(usize, usize)>,
}

impl GpuLines {
    /// As many as there is `room` for (D-70), from `scroll` on; the last one
    /// ends in what is hidden, `▲1 ▼2`.
    fn of(
        memory: &MemoryView,
        width: u16,
        (room, scroll): (usize, usize),
        theme: &ThemePalette,
    ) -> Self {
        let mut lines = gpu_lines(memory, width, theme);
        if lines.len() <= room {
            return Self {
                lines,
                hidden: None,
            };
        }
        lines = gpu_lines(memory, width - HIDDEN_WIDTH.min(width / 3), theme);
        let above = scroll.min(lines.len() - room);
        let below = lines.len() - room - above;
        lines = lines.split_off(above);
        lines.truncate(room);
        let hidden = [("▲", above), ("▼", below)].into_iter();
        let hidden = hidden.filter(|(_, count)| *count > 0);
        let hidden: Vec<String> = hidden
            .map(|(side, count)| format!("{side}{count}"))
            .collect();
        if let Some(last) = lines.last_mut() {
            let hidden = format!("  {}", hidden.join(" "));
            last.push_span(Span::styled(hidden, theme.muted_style()));
        }
        Self {
            lines,
            hidden: Some((above, below)),
        }
    }
}

/// `used ▆▆▆▆▆▆▆▆▆ 19.2%` (D-43) over the used chart, both divided among
/// the GPU processes and the system.
fn draw_used(
    canvas: &mut Canvas<'_>,
    area: Rect,
    memory: &MemoryView,
    (name, value): (&str, &str),
    theme: &ThemePalette,
) {
    let ratio = share_of(&memory.used, &memory.total);
    let tracked = memory.gpu_process_trends.iter().map(|process| {
        let color = theme.process_color(process.slot);
        (Curve::from(&process.trend), color.into())
    });
    let mut parts: Vec<_> = tracked.collect();
    let total = memory.total.value_f64();
    let colors = if memory.gpu_resident.is_some() {
        parts.push((others_held(memory), theme.other_processes_color().into()));
        Rgb::from(theme.os_memory_color()).into()
    } else {
        theme.ramp(LevelScale::share_of(total.unwrap_or(f64::INFINITY)))
    };
    let history = Chart::new(&memory.used_trend, colors)
        .max(total)
        .parts(parts)
        .raise_low_columns()
        .fading(theme.surface);
    let name = Span::styled(name, theme.memory_row_style(MemoryRow::Ram));
    Meter::new(name, value, ratio)
        .indent(LABEL_WIDTH)
        .value_end(PERCENT_WIDTH)
        .shares(used_segments(memory, theme))
        .history(Some(history))
        .draw(canvas, area, theme);
}

/// The bar's parts: each tracked GPU process, the others, then the rest of
/// the used RAM in the system's color, or in its level color where no GPU
/// shares it. The processes stay within what the GPUs hold, which is read at
/// another moment, and that within the used RAM. In bytes, so a part the GPU
/// row leaves out is exactly none and takes no cell (D-133).
fn used_segments(memory: &MemoryView, theme: &ThemePalette) -> Option<Vec<Segment>> {
    let total = memory.total.value_f64().filter(|total| *total > 0.0)?;
    let used = memory.used.value_f64()?.clamp(0.0, total);
    let gpu = gpu_share(memory);
    let mut left = gpu.map_or(used, |gpu| gpu.clamp(0.0, used));
    let mut rest = used;
    let shares = memory.gpu_processes.iter();
    let tracked = shares.map(|share| {
        let color = theme.process_color(share.slot);
        (share.bytes.to_f64_lossy(), color)
    });
    let others = (other_bytes(memory), theme.other_processes_color());
    let held = tracked.chain([others]).map(|(bytes, color)| {
        let bytes = bytes.min(left);
        left -= bytes;
        rest -= bytes;
        Segment {
            fraction: bytes / total,
            color,
        }
    });
    let mut segments: Vec<Segment> = held.collect();
    let color = if gpu.is_some() {
        theme.os_memory_color()
    } else {
        theme.level_color(used / total)
    };
    segments.push(Segment {
        fraction: rest / total,
        color,
    });
    Some(segments)
}

/// What the GPU processes without a color held at each step of the chart:
/// what all of them did less the tracked ones. In whole MiB, so what
/// rounding leaves never takes an eighth of its own (D-133).
fn others_held(memory: &MemoryView) -> Curve {
    let mut others = memory.gpu_resident_trend.steps.clone();
    for process in &memory.gpu_process_trends {
        // Every trend ends at the same beat.
        let held = process.trend.steps.iter().rev();
        for (others, held) in others.iter_mut().rev().zip(held) {
            if let (Some(others), Some(held)) = (others, held) {
                *others -= held;
            }
        }
    }
    Curve::of(others.into_iter().map(|others| {
        let mib = f64::from(others?) / MIB;
        Some(mib.max(0.0).round() * MIB)
    }))
}

/// `part` of `whole`, 0 to 1, once both are read and the whole is more than
/// nothing.
fn share_of(part: &MetricCell, whole: &MetricCell) -> Option<f64> {
    let whole = whole.value_f64().filter(|whole| *whole > 0.0)?;
    Some((part.value_f64()? / whole).clamp(0.0, 1.0))
}

/// ` 30.0%` after the figure that is this `share` of its whole, in the color
/// of `level`: 0 nothing to note, 1 the worst.
fn share_span(share: f64, level: f64, theme: &ThemePalette) -> Span<'static> {
    let share = format!(" {}", format_percent(share * 100.0));
    Span::styled(share, Style::new().fg(theme.level_color(level)))
}

/// The lines under the used chart (D-143): what is left to use, then swap,
/// each wrapped under its first figure; last what went wrong. Where they
/// would be more than `most`, the first two take a line each, cut at its
/// edge, so what comes after them still shows.
fn lines_below(
    memory: &MemoryView,
    width: u16,
    most: usize,
    theme: &ThemePalette,
) -> Vec<Line<'static>> {
    let wrapped = |width| {
        let available = available_lines(memory, width, theme);
        [available, swap_lines(memory, width, theme)].concat()
    };
    let trouble = trouble_lines(memory, width, theme);
    let mut lines = wrapped(width);
    if lines.len() + trouble.len() > most {
        lines = wrapped(u16::MAX);
    }
    lines.extend(trouble);
    lines
}

/// `avail 36.6 GiB 30.0% │ cache 35.3 GiB │ buf 115 MiB`: the RAM a process
/// can still take, its share in the color the used bar has at that moment,
/// then what the kernel keeps of files and gives back when asked.
fn available_lines(memory: &MemoryView, width: u16, theme: &ThemePalette) -> Vec<Line<'static>> {
    let value = |cell| Span::styled(value_text(cell), theme.text_style());
    let mut available = vec![value(&memory.available)];
    let left = share_of(&memory.available, &memory.total);
    available.extend(left.map(|left| share_span(left, 1.0 - left, theme)));
    let items = [
        available,
        vec![named("cache", theme), value(&memory.cached)],
        vec![named("buf", theme), value(&memory.buffers)],
    ];
    let label = row_label("avail", MemoryRow::Available, theme);
    flow(label, items, &separator(theme), width)
}

/// `swap  2.0 GiB / 100.0 GiB 2.0% │ in 0 B/s │ out 1.2 MiB/s`: the swap in
/// use says what was moved out once, the rates, where the kernel counts
/// them (D-135), whether pages move now.
fn swap_lines(memory: &MemoryView, width: u16, theme: &ThemePalette) -> Vec<Line<'static>> {
    let mut used = of_whole(&memory.swap_used, &memory.swap_total, theme);
    let full = share_of(&memory.swap_used, &memory.swap_total);
    used.extend(full.map(|full| share_span(full, full, theme)));
    let rates = [("in", &memory.swap_in), ("out", &memory.swap_out)].into_iter();
    let rates = rates.filter(|(_, cell)| cell.is_reported());
    let rates = rates.map(|(name, cell)| {
        let mut rate = vec![named(name, theme)];
        rate.extend(glance(cell, theme.cell_style(cell), theme));
        rate
    });
    let label = row_label("swap", MemoryRow::Swap, theme);
    let items = std::iter::once(used).chain(rates);
    flow(label, items, &separator(theme), width)
}

/// The memory's stall pressure, while it has something to say (D-143), and
/// the OOM kills, once there are any, in the first of these forms that fits
/// `width`: on one line, the pressure then without what its averages span
/// (`(10s 1m 5m)`, which the CPU's line beside it says), then the kills
/// without `since boot`; a line each, the pressure without its span. The
/// kills keep their words before the pressure does: `OOM kills 4` against
/// the panel's edge read as a line cut short.
fn trouble_lines(memory: &MemoryView, width: u16, theme: &ThemePalette) -> Vec<Line<'static>> {
    let stalls = pressure::telling(memory.pressure.as_ref());
    let full = stalls.map(|stalls| pressure::line(stalls, theme));
    let short = stalls.map(|stalls| pressure::short_line(stalls, theme));
    let kills = oom_line(memory, " since boot", theme);
    let joined = |pressure: &Option<Line<'static>>, kills: Option<Line<'static>>| {
        let mut line = pressure.clone()?;
        line.push_span(separator(theme));
        line.extend(kills?);
        Some(vec![line])
    };
    let apart = |pressure: &Option<Line<'static>>| {
        let lines = pressure.iter().chain(&kills);
        lines.cloned().collect::<Vec<_>>()
    };
    let fits = |line: &Line<'_>| line.width() <= usize::from(width);
    let forms = [
        joined(&full, kills.clone()),
        joined(&short, kills.clone()),
        joined(&short, oom_line(memory, "", theme)),
        Some(apart(&full)),
    ];
    let mut forms = forms.into_iter().flatten();
    forms
        .find(|lines| lines.iter().all(fits))
        .unwrap_or_else(|| apart(&short))
}

/// `OOM kills 4 since boot`, the count in the warning color: the processes
/// the kernel's OOM killer killed (D-135). None while it killed none, or
/// where the kernel does not count them.
fn oom_line(
    memory: &MemoryView,
    since: &'static str,
    theme: &ThemePalette,
) -> Option<Line<'static>> {
    let kills = &memory.oom_kills;
    kills.value_f64().filter(|kills| *kills >= 1.0)?;
    Some(Line::from(vec![
        named("OOM kills", theme),
        Span::styled(value_text(kills), Style::new().fg(theme.warning)),
        Span::styled(since, theme.label_style()),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Screen, at_rest};
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, text_of, texts_of, trend, view_model};
    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::view::{CellState, ProcessShare, ProcessTrend, Trend};
    use std::sync::Arc;

    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    fn bytes(value: f64) -> MetricCell {
        crate::test_fixtures::ok(value, Unit::Bytes)
    }

    fn memory(used: MetricCell, gpu: Option<MetricCell>) -> MemoryView {
        let mut view = crate::test_fixtures::memory_view();
        view.total = bytes(64.0 * GIB);
        view.used = used;
        view.gpu_resident = gpu;
        view
    }

    /// The bar's parts as shares of the RAM: the tracked processes, the
    /// others, the rest.
    fn parts(view: &MemoryView) -> Option<Vec<f64>> {
        let segments = used_segments(view, ThemePalette::dark())?;
        Some(segments.iter().map(|segment| segment.fraction).collect())
    }

    /// The processes stay within what the GPUs hold, which is read at
    /// another moment, and that within the used RAM, so the bar never ends
    /// past the percentage beside it.
    #[test]
    fn the_bars_parts_end_with_the_used_ram() {
        let mut view = memory(bytes(16.0 * GIB), Some(bytes(8.0 * GIB)));
        assert_eq!(parts(&view), Some(vec![0.125, 0.125]));
        view.gpu_processes = vec![share(0, 6.0), share(2, 4.0)];
        assert_eq!(parts(&view), Some(vec![0.09375, 0.03125, 0.0, 0.125]));
        view.gpu_resident = Some(bytes(40.0 * GIB));
        assert_eq!(parts(&view), Some(vec![0.09375, 0.0625, 0.09375, 0.0]));
        // Until the GPUs' share is read, nothing is known of the others.
        view.gpu_resident = Some(MetricCell::missing(Unit::Bytes, CellState::Unavailable));
        assert_eq!(parts(&view), Some(vec![0.09375, 0.0625, 0.0, 0.09375]));
    }

    #[test]
    fn the_bar_waits_for_total_and_used() {
        let missing = MetricCell::missing(Unit::Bytes, CellState::Warmup);
        assert_eq!(parts(&memory(missing, None)), None);
        let mut no_total = memory(bytes(GIB), None);
        no_total.total = bytes(0.0);
        assert_eq!(parts(&no_total), None);
    }

    fn shown_used(view: &MemoryView, size: (u16, u16)) -> Screen {
        let theme = ThemePalette::dark();
        at_rest(Rect::new(0, 0, size.0, size.1), |canvas| {
            draw_used(canvas, canvas.area(), view, ("used", "12.5%"), theme);
        })
    }

    fn share(slot: u8, gib: f64) -> ProcessShare {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a test's gibibytes: small and never negative"
        )]
        let bytes = (gib * GIB) as u64;
        ProcessShare {
            slot,
            name: format!("job{slot}"),
            bytes,
        }
    }

    /// The used chart under the bar draws the GPU's share at the bottom of
    /// each column: gray while no process is tracked, like the bar above it.
    #[test]
    fn the_used_chart_shows_the_gpu_share_of_untracked_processes_in_gray() {
        let theme = ThemePalette::dark();
        let mut view = memory(bytes(48.0 * GIB), Some(bytes(32.0 * GIB)));
        view.used_trend = trend([Some(48.0 * GIB); 4]);
        view.gpu_resident_trend = trend([Some(32.0 * GIB); 4]);
        let buffer = shown_used(&view, (30, 4));
        let (right, bottom) = (
            buffer.cells.area.right() - 1,
            buffer.cells.area.bottom() - 1,
        );
        assert_eq!(buffer[(right, bottom)].fg, theme.other_processes_color());
        // Without a share the column is what the system holds, in its fixed
        // color (D-69).
        view.gpu_resident_trend = Trend::default();
        let buffer = shown_used(&view, (30, 4));
        assert_eq!(buffer[(right, bottom)].fg, theme.os_memory_color());
    }

    /// Each tracked process has its part of the bar and of every column in
    /// its color, from the foot: the first process, the second above it,
    /// the other GPU processes in gray, the rest of the used RAM in its
    /// level color, then the track.
    #[test]
    fn the_bar_and_the_chart_show_each_tracked_process_in_its_color() {
        let theme = ThemePalette::dark();
        let mut view = memory(bytes(48.0 * GIB), Some(bytes(32.0 * GIB)));
        view.gpu_processes = vec![share(0, 16.0), share(1, 8.0)];
        view.used_trend = trend([Some(48.0 * GIB); 2]);
        view.gpu_resident_trend = trend([Some(32.0 * GIB); 2]);
        view.gpu_process_trends = vec![
            ProcessTrend {
                slot: 0,
                trend: trend([Some(16.0 * GIB); 2]),
            },
            ProcessTrend {
                slot: 1,
                trend: trend([Some(8.0 * GIB)]),
            },
        ];
        // 64 columns of bar: 16 job0, 8 job1, 8 others, 16 used, 16 track.
        let buffer = shown_used(&view, (LABEL_WIDTH + 64 + 1 + PERCENT_WIDTH, 5));
        let bar: Vec<_> = (LABEL_WIDTH..LABEL_WIDTH + 64)
            .map(|x| buffer[(x, 0)].fg)
            .collect();
        let mut expected = vec![theme.process_color(0); 16];
        expected.extend([theme.process_color(1); 8]);
        expected.extend([theme.other_processes_color(); 8]);
        expected.extend([theme.os_memory_color(); 16]);
        expected.extend([Color::from(theme.track); 16]);
        assert_eq!(bar, expected);
        // The newest column of the chart (four rows, 30 eighths): job0 to
        // 7.5 → 8 eighths, job1 to 11.25 → 11, the others to 15, the rest
        // to 22.5 → 23, three rows high.
        let x = buffer.cells.area.right() - 1;
        let column: Vec<_> = (2..5).rev().map(|y| buffer[(x, y)].fg).collect();
        assert_eq!(
            column,
            vec![
                theme.process_color(0),
                theme.process_color(1),
                theme.os_memory_color(),
            ]
        );
        // job1 ends in the second row, the others fill most of the rest.
        assert_eq!(buffer[(x, 3)].bg, theme.other_processes_color());
        assert_eq!(buffer[(x, 1)].symbol(), " ");
        // The column before it has job1's point missing: job0, then gray.
        assert_eq!(buffer[(x - 1, 3)].fg, theme.other_processes_color());
    }

    /// A job holding 12.2 GiB of the 19.5 GiB in use of 122 GiB, beside one
    /// far under a cell: the bar gives the job its share and the small one a
    /// cell of its own, and no gray shows while the two hold all the GPU's
    /// memory; the chart under it, whose column is lower than a row, draws
    /// that row split between the jobs, in the larger one's color, and the
    /// system (D-134).
    #[test]
    fn a_small_job_keeps_its_color_on_the_bar_and_the_chart() {
        let theme = ThemePalette::dark();
        let (job, small) = (share(3, 12.2), share(5, 0.1));
        let held = (job.bytes + small.bytes).to_f64_lossy();
        let mut view = memory(bytes(19.5 * GIB), Some(bytes(held)));
        view.total = bytes(122.0 * GIB);
        view.used_trend = trend([Some(19.5 * GIB); 2]);
        view.gpu_resident_trend = trend([Some(held); 2]);
        view.gpu_process_trends = [&job, &small]
            .iter()
            .map(|process| ProcessTrend {
                slot: process.slot,
                trend: trend([Some(process.bytes.to_f64_lossy()); 2]),
            })
            .collect();
        view.gpu_processes = vec![job, small];
        // 64 columns of bar: the job to 6.4 → 6, less the cell the small
        // job keeps, the system to 10.2 → 10, then the track.
        let buffer = shown_used(&view, (LABEL_WIDTH + 64 + 1 + PERCENT_WIDTH, 4));
        let bar: Vec<_> = (LABEL_WIDTH..LABEL_WIDTH + 64)
            .map(|x| buffer[(x, 0)].fg)
            .collect();
        let mut expected = vec![theme.process_color(3); 5];
        expected.push(theme.process_color(5));
        expected.extend([theme.os_memory_color(); 4]);
        expected.extend([Color::from(theme.track); 54]);
        assert_eq!(bar, expected);
        // Three chart rows (22 eighths) against the total: the column to
        // 3.5 → 4, so one row high; the jobs hold 12.3 of the 19.5 GiB in
        // use → 5 of its 8 eighths.
        let x = buffer.cells.area.right() - 1;
        let cell = |y: u16| {
            let cell = &buffer[(x, y)];
            (cell.symbol().to_owned(), cell.fg, cell.bg)
        };
        assert_eq!(
            cell(3),
            (
                "▅".to_owned(),
                theme.process_color(3),
                theme.os_memory_color()
            )
        );
        assert_eq!(cell(2).0, " ");
    }

    /// RAM no GPU shares keeps the total as the chart's scale: its columns
    /// take the level colors of their share of it.
    #[test]
    fn a_chart_of_ram_no_gpu_shares_is_scaled_to_the_total() {
        let theme = ThemePalette::dark();
        let mut view = memory(bytes(16.0 * GIB), None);
        view.used_trend = trend([Some(16.0 * GIB); 2]);
        // A quarter of 22 eighths: 5.5 → 6, in the bottom row only.
        let buffer = shown_used(&view, (30, 4));
        let x = buffer.cells.area.right() - 1;
        assert_eq!(buffer[(x, 3)].symbol(), "▆");
        assert_eq!(buffer[(x, 3)].fg, theme.level_color(0.25));
        assert_eq!(buffer[(x, 2)].symbol(), " ");
    }

    /// The RAM line names what the system holds in its fixed color; the GPU
    /// processes follow on lines of their own, wrapped (D-69).
    #[test]
    fn the_ram_line_names_the_system_and_the_gpu_legend_wraps_below() {
        let theme = ThemePalette::dark();
        let mut view = memory(bytes(48.0 * GIB), Some(bytes(32.0 * GIB)));
        let legend = |view: &MemoryView, width| texts_of(&gpu_lines(view, width, theme));
        view.total = bytes(64.0 * GIB);
        let ram = ram_line(&view, theme);
        assert_eq!(text_of(&ram), "RAM   48.0 GiB / 64.0 GiB │ ■ OS 16.0 GiB");
        assert!(ram.spans.contains(&swatch(theme.os_memory_color())));
        assert_eq!(legend(&view, 120), vec!["GPU   ■ other 32.0 GiB"]);
        view.gpu_processes = vec![share(0, 16.0), share(1, 8.0)];
        assert_eq!(
            legend(&view, 120),
            vec!["GPU   ■ job0 16.0 GiB  ■ job1 8.0 GiB  ■ other 8.0 GiB"]
        );
        assert_eq!(
            legend(&view, 40),
            vec![
                "GPU   ■ job0 16.0 GiB  ■ job1 8.0 GiB",
                "      ■ other 8.0 GiB"
            ]
        );
        // A discrete GPU's memory is not in the RAM: no OS part, no legend.
        view.gpu_resident = None;
        view.gpu_processes.clear();
        assert_eq!(
            text_of(&ram_line(&view, theme)),
            "RAM   48.0 GiB / 64.0 GiB"
        );
        assert_eq!(legend(&view, 120).len(), 0);
    }

    /// The GPU share is read at another moment than its processes: while a
    /// job's memory grows, the share is ahead of what the legend lists for
    /// the jobs (D-142). The legend and the bar take the other processes
    /// from the processes' own lists, so no `other` comes and goes with
    /// that difference and the legend keeps its lines; what the share is
    /// ahead by is drawn with the system until the next list.
    #[test]
    fn a_share_read_ahead_of_its_processes_is_no_other_process() {
        let theme = ThemePalette::dark();
        let legend = |view: &MemoryView| texts_of(&gpu_lines(view, 40, theme));
        let bar = |view: &MemoryView| -> Vec<Color> {
            let buffer = shown_used(view, (LABEL_WIDTH + 64 + 1 + PERCENT_WIDTH, 5));
            (LABEL_WIDTH..LABEL_WIDTH + 64)
                .map(|x| buffer[(x, 0)].fg)
                .collect()
        };
        let colors = |parts: &[(Color, usize)]| -> Vec<Color> {
            parts
                .iter()
                .flat_map(|(color, columns)| std::iter::repeat_n(*color, *columns))
                .collect()
        };
        // The jobs hold 24 GiB by their lists; the share read 32 GiB.
        let mut view = memory(bytes(48.0 * GIB), Some(bytes(32.0 * GIB)));
        view.gpu_processes = vec![share(0, 16.0), share(1, 8.0)];
        view.gpu_other_bytes = Some(0);
        assert_eq!(legend(&view), vec!["GPU   ■ job0 16.0 GiB  ■ job1 8.0 GiB"]);
        assert_eq!(
            bar(&view),
            colors(&[
                (theme.process_color(0), 16),
                (theme.process_color(1), 8),
                (theme.os_memory_color(), 24),
                (theme.track.into(), 16),
            ])
        );
        // What the lists count for processes without a color is shown.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "four gibibytes fit a u64 exactly"
        )]
        let four_gib = (4.0 * GIB) as u64;
        view.gpu_other_bytes = Some(four_gib);
        assert_eq!(
            legend(&view),
            vec![
                "GPU   ■ job0 16.0 GiB  ■ job1 8.0 GiB",
                "      ■ other 4.0 GiB"
            ]
        );
        assert_eq!(
            bar(&view),
            colors(&[
                (theme.process_color(0), 16),
                (theme.process_color(1), 8),
                (theme.other_processes_color(), 4),
                (theme.os_memory_color(), 20),
                (theme.track.into(), 16),
            ])
        );
        // A share behind its processes leaves the others no room.
        view.gpu_resident = Some(bytes(24.0 * GIB));
        assert_eq!(
            bar(&view),
            colors(&[
                (theme.process_color(0), 16),
                (theme.process_color(1), 8),
                (theme.os_memory_color(), 24),
                (theme.track.into(), 16),
            ])
        );
        // Until the lists are known the rest of the share stands for them.
        view.gpu_resident = Some(bytes(32.0 * GIB));
        view.gpu_other_bytes = None;
        assert_eq!(legend(&view)[1], "      ■ other 8.0 GiB");
    }

    /// Beyond its most lines the GPU legend scrolls: the lines from the
    /// offset on, with what is hidden above and below and the keys (D-70).
    #[test]
    fn the_gpu_legend_scrolls_past_its_most_lines() {
        let theme = ThemePalette::dark();
        let mut view = memory(bytes(60.0 * GIB), Some(bytes(56.0 * GIB)));
        view.total = bytes(64.0 * GIB);
        view.gpu_processes = (0..8).map(|slot| share(slot, 7.0)).collect();
        let shown = |rows: usize, scroll: usize| {
            let gpu = GpuLines::of(&view, 52, (rows, scroll), theme);
            (texts_of(&gpu.lines), gpu.hidden)
        };
        let (top, hidden) = shown(2, 0);
        assert_eq!(hidden, Some((0, 2)));
        assert_eq!(top.len(), 2);
        assert!(top[0].starts_with("GPU   ■ job0 7.0 GiB"), "{top:?}");
        assert!(top[1].ends_with("▼2"), "{top:?}");
        let (middle, hidden) = shown(2, 1);
        assert_eq!(hidden, Some((1, 1)));
        assert!(middle[1].ends_with("▲1 ▼1"), "{middle:?}");
        // An offset past the end shows the last lines.
        let (bottom, hidden) = shown(2, 40);
        assert_eq!(hidden, Some((2, 0)));
        assert!(bottom[1].ends_with("▲2"), "{bottom:?}");
        assert!(bottom[1].contains("job7"), "{bottom:?}");
        // Everything fits: nothing scrolls.
        let (all, hidden) = shown(10, 0);
        assert_eq!((all.len(), hidden), (3, None));
        // On the screen the panel names the keys, also where it is too short
        // for lines that are no more than their most.
        let mut model = view_model(ViewKind::Overview, 1);
        model.modules.memory = Some(Arc::new(view));
        for (height, scrolls) in [(10, true), (12, false)] {
            let screen = drawn(&model, &UiState::default(), (54, height), draw);
            let hit = screen.area_of(&Hit::MemoryProcesses);
            assert_eq!(hit.is_some(), scrolls, "{}", screen.text());
            assert_eq!(screen.row(0).contains("←/→ scroll GPU"), scrolls);
        }
    }

    /// What the chart draws in gray is what is left of all the GPU processes
    /// held at that moment; the oldest may be before a process's first.
    #[test]
    fn the_other_processes_held_the_rest_at_each_step() {
        let gib = |held: &[Option<f64>]| trend(held.iter().map(|held| held.map(|gib| gib * GIB)));
        let process = |slot, held: &[Option<f64>]| ProcessTrend {
            slot,
            trend: gib(held),
        };
        let mut view = memory(bytes(GIB), Some(bytes(GIB)));
        view.gpu_process_trends = vec![
            process(0, &[Some(4.0), Some(5.0)]),
            process(1, &[None, Some(9.0)]),
        ];
        let mut others = |all: &[Option<f64>]| {
            view.gpu_resident_trend = gib(all);
            others_held(&view)
        };
        let held = |held: &[Option<f64>]| Curve::from(&gib(held));
        assert_eq!(
            others(&[Some(3.0), Some(6.0), Some(12.0)]),
            held(&[Some(3.0), Some(2.0), Some(0.0)])
        );
        assert_eq!(others(&[Some(6.0), None]), held(&[Some(2.0), None]));
        // Less than half a MiB is none, not a sliver of gray.
        let nothing = held(&[Some(0.0); 2]);
        assert_eq!(others(&[Some(4.000_4), Some(14.000_4)]), nothing);
    }

    fn footer(view: &MemoryView, width: u16) -> Vec<String> {
        texts_of(&lines_below(view, width, usize::MAX, ThemePalette::dark()))
    }

    /// Under the chart (D-143): what is left to use with its share of the
    /// RAM, cache and buffers; then swap with its share and what is read
    /// back from it and written out to it each second; last the memory's
    /// stall pressure, each kind's 10 s, 60 s and 300 s averages, which
    /// never stands for what is available.
    #[test]
    fn the_footer_lists_what_is_left_then_swap_then_the_pressure() {
        let theme = ThemePalette::dark();
        let rate = |value: f64| crate::test_fixtures::ok(value, Unit::BytesPerSecond);
        let mut view = memory(bytes(48.0 * GIB), None);
        view.pressure = Some(crate::test_fixtures::pressure_view(
            [2.4, 0.9, 0.2],
            Some([0.8, 0.3, 0.1]),
        ));
        view.swap_in = rate(0.0);
        view.swap_out = rate(1.2 * 1024.0 * 1024.0);
        assert_eq!(
            footer(&view, 120),
            vec![
                "avail 51.7 GiB 80.8% │ cache 20.1 GiB │ buf 1.2 GiB",
                "swap  0 B / 8.0 GiB 0.0% │ in 0 B/s │ out 1.2 MiB/s",
                "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1%  (10s 1m 5m)",
            ]
        );
        // A narrow panel wraps a row's items under its first; none is cut.
        assert_eq!(
            footer(&view, 40),
            vec![
                "avail 51.7 GiB 80.8% │ cache 20.1 GiB",
                "      buf 1.2 GiB",
                "swap  0 B / 8.0 GiB 0.0% │ in 0 B/s",
                "      out 1.2 MiB/s",
                "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1%",
            ]
        );
        // Each row's label has its color; a share takes its level color:
        // what is left by how little it is, the swap by how full it is.
        let lines = lines_below(&view, 120, usize::MAX, theme);
        let styled = |line: usize, text: &str| {
            lines[line]
                .spans
                .iter()
                .find(|span| span.content == text)
                .map_or_else(|| panic!("{text} missing"), |span| span.style)
        };
        assert_eq!(
            styled(0, "avail "),
            theme.memory_row_style(MemoryRow::Available)
        );
        assert_eq!(styled(1, "swap  "), theme.memory_row_style(MemoryRow::Swap));
        assert_ne!(
            theme.memory_row_style(MemoryRow::Available),
            theme.memory_row_style(MemoryRow::Swap)
        );
        let left = 51.7 / 64.0;
        assert_eq!(styled(0, " 80.8%").fg, Some(theme.level_color(1.0 - left)));
        assert_eq!(styled(1, " 0.0%").fg, Some(theme.success));
        view.available = bytes(1.6 * GIB);
        let tight = lines_below(&view, 120, usize::MAX, theme);
        assert_eq!(tight[0].spans[2].content, " 2.5%");
        assert_eq!(
            tight[0].spans[2].style.fg,
            Some(theme.level_color(0.975)),
            "little left is red"
        );
        // Each average takes its level color: green up to 1 %.
        let line = pressure::line(view.pressure.as_ref().unwrap(), theme);
        let color = |text: &str| {
            line.spans
                .iter()
                .find(|span| span.content == text)
                .and_then(|span| span.style.fg)
        };
        assert_eq!(color("0.9%"), Some(theme.success));
        assert_ne!(color("2.4%"), Some(theme.success));
        // The panel asks for a row more than without the pressure.
        let own_rows = |view: &MemoryView| {
            let mut model = view_model(ViewKind::Overview, 1);
            model.modules.memory = Some(Arc::new(view.clone()));
            let ui = UiState::default();
            let show = Show {
                model: &model,
                ui: &ui,
                theme,
            };
            rows(&show, 122)
        };
        let with_pressure = own_rows(&view);
        view.pressure = None;
        assert_eq!(own_rows(&view) + 1, with_pressure);
    }

    /// A panel with the rows for them wraps its rows' items; one too short
    /// keeps each row on one line, cut at its edge, so the pressure and the
    /// OOM kills under them still show. A pressure wider than the panel
    /// leaves out what its averages span, never an average.
    #[test]
    fn a_short_panel_keeps_a_line_for_each_row() {
        let theme = ThemePalette::dark();
        let rate = |value: f64| crate::test_fixtures::ok(value, Unit::BytesPerSecond);
        let mut view = memory(bytes(48.0 * GIB), None);
        view.swap_in = rate(0.0);
        view.swap_out = rate(0.0);
        view.oom_kills = crate::test_fixtures::ok(4.0, Unit::Count);
        view.pressure = Some(crate::test_fixtures::pressure_view(
            [2.4, 0.9, 0.2],
            Some([0.8, 0.3, 0.1]),
        ));
        let within = |width, rows| texts_of(&lines_below(&view, width, rows, theme));
        let trouble = [
            "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1%",
            "OOM kills 4 since boot",
        ];
        // 40 columns: both rows wrap, six lines in all.
        assert_eq!(footer(&view, 40).len(), 6);
        assert_eq!(footer(&view, 56).len(), 4);
        assert_eq!(within(56, 4)[2..], trouble);
        assert_eq!(within(40, 6), footer(&view, 40));
        assert_eq!(
            within(40, 5),
            vec![
                "avail 51.7 GiB 80.8% │ cache 20.1 GiB │ buf 1.2 GiB",
                "swap  0 B / 8.0 GiB 0.0% │ in 0 B/s │ out 0 B/s",
                trouble[0],
                trouble[1],
            ]
        );
    }

    /// While no task lost time waiting for memory, every average reads
    /// `0.0%` and the pressure has no line (D-143); the first average above
    /// that brings the line back, and the panel asks for its row.
    #[test]
    fn a_pressure_of_nothing_has_no_line() {
        let mut view = memory(bytes(48.0 * GIB), None);
        let without = footer(&view, 120);
        view.pressure = Some(crate::test_fixtures::pressure_view(
            [0.0, 0.0, 0.04],
            Some([0.0, 0.0, 0.0]),
        ));
        assert_eq!(footer(&view, 120), without);
        view.pressure = Some(crate::test_fixtures::pressure_view(
            [0.0, 0.0, 0.06],
            Some([0.0, 0.0, 0.0]),
        ));
        assert_eq!(
            footer(&view, 120).last().unwrap(),
            "pressure some 0.0% 0.0% 0.1% │ full 0.0% 0.0% 0.0%  (10s 1m 5m)"
        );
    }

    /// A kernel without PSI and the swap counters shows the swap in use
    /// alone; a counter still warming up says so instead of a rate, and a
    /// host without swap has no share of it.
    #[test]
    fn a_kernel_without_pressure_or_swap_counters_keeps_the_swap_row() {
        let mut view = memory(bytes(48.0 * GIB), None);
        assert_eq!(
            footer(&view, 120),
            vec![
                "avail 51.7 GiB 80.8% │ cache 20.1 GiB │ buf 1.2 GiB",
                "swap  0 B / 8.0 GiB 0.0%",
            ]
        );
        view.swap_in = MetricCell::missing(Unit::BytesPerSecond, CellState::Warmup);
        assert_eq!(
            footer(&view, 120)[1],
            "swap  0 B / 8.0 GiB 0.0% │ in warming up"
        );
        view.swap_total = bytes(0.0);
        assert_eq!(footer(&view, 120)[1], "swap  0 B / 0 B │ in warming up");
    }

    /// Once the OOM killer killed a process, the count since boot ends the
    /// panel in the warning color (D-135), after the pressure when both fit
    /// a line, without `since boot` when only that fits; none killed, or a
    /// kernel that does not count them, adds nothing.
    #[test]
    fn oom_kills_end_the_panel_once_there_are_any() {
        let theme = ThemePalette::dark();
        let count = |kills: f64| crate::test_fixtures::ok(kills, Unit::Count);
        let mut view = memory(bytes(48.0 * GIB), None);
        view.oom_kills = count(0.0);
        assert_eq!(footer(&view, 120).len(), 2);
        view.oom_kills = count(4.0);
        assert_eq!(footer(&view, 120)[2], "OOM kills 4 since boot");
        let kills = oom_line(&view, "", theme).unwrap();
        assert_eq!(kills.spans[1].style.fg, Some(theme.warning));
        view.pressure = Some(crate::test_fixtures::pressure_view(
            [2.4, 0.9, 0.2],
            Some([0.8, 0.3, 0.1]),
        ));
        assert_eq!(
            footer(&view, 120)[2],
            "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1%  (10s 1m 5m) \
             │ OOM kills 4 since boot"
        );
        // Too narrow for both in full, the pressure gives up what its
        // averages span and the kills keep their words: the line never
        // ends in a bare count against the panel's edge.
        assert_eq!(
            footer(&view, 77)[2],
            "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1% │ OOM kills 4 since boot"
        );
        // Then the kills give up `since boot`.
        assert_eq!(
            footer(&view, 70)[2],
            "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1% │ OOM kills 4"
        );
        // Room for neither on one line: a line each, the kills in full.
        assert_eq!(
            footer(&view, 63)[2..],
            [
                "pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1%  (10s 1m 5m)",
                "OOM kills 4 since boot",
            ]
        );
    }
}
