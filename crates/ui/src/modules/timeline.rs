//! One wall-clock axis for a moving day and the archive of any incident.
//! Readings stay in their place on that axis, including across long outages.

use dgxtop_core::event::figures::{Column, Kept, Record};
use dgxtop_core::event::timeline::{DAY_MS, GAP_MS, Playback, Window};
use dgxtop_core::metric::{Metric, Unit};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::Show;
use super::events::{FIGURES, utc_ns};
use super::power::voltage_plot;
use crate::color::Rgb;
use crate::format::{
    NOT_AVAILABLE, clean, counted, format_bytes, format_local_datetime, format_local_second,
    format_local_short, format_span, format_value, truncate_to_width, wrap_words,
};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::Replay;
use crate::theme::{LevelScale, ThemePalette};
use crate::widgets::{
    ARROWS_TURN, Chart, RowCursor, draw_on_border, page_tails, say, split_columns,
};

const PRESSURE: [(Metric, &str); 5] = [
    (Metric::IoPressureSomeAvg10, "I/O PSI some 10s"),
    (Metric::IoPressureFullAvg10, "I/O PSI full 10s"),
    (Metric::CpuPressureSomeAvg10, "CPU PSI some 10s"),
    (Metric::MemoryPressureSomeAvg10, "RAM PSI some 10s"),
    (Metric::MemoryPressureFullAvg10, "RAM PSI full 10s"),
];
const ACTIVITY: [(Metric, &str); 8] = [
    (Metric::CpuUtilizationIowait, "iowait"),
    (Metric::DiskReadBps, "read"),
    (Metric::DiskWriteBps, "write"),
    (Metric::DiskReadIops, "read IOPS"),
    (Metric::DiskWriteIops, "write IOPS"),
    (Metric::DiskAwait, "await"),
    (Metric::DiskQueue, "queue"),
    (Metric::DiskBusy, "busy"),
];

pub(super) const fn keys(replay: &Replay) -> &'static [&'static str] {
    if replay.inspecting() {
        &["↑/↓ page · Enter back", "Enter back"]
    } else {
        &[
            "h/l page · [/] pan · z/Z zoom · a fit · ,/. cursor · Enter inspect · r reset · Esc back",
            "[/] pan · z/Z zoom · a fit · ,/. cursor · Enter inspect · r reset · Esc back",
            "[/] pan · z/Z zoom · a fit · ,/. cursor · Enter inspect",
            "[/] pan · z/Z zoom · a fit · Esc back",
            "z/Z zoom · a fit · Esc back",
            "z/Z zoom · a fit",
        ]
    }
}

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let replay = &show.ui.replay;
    let theme = show.theme;
    if replay.unavailable {
        say(
            canvas,
            area,
            "The timeline needs an active recorder on disk.",
            theme,
        );
        return;
    }
    let Some(playback) = replay.loaded.as_deref() else {
        say(canvas, area, "Reading the timeline…", theme);
        return;
    };
    let mut rows = RowCursor::new(area);
    let Some(row) = rows.next_row() else { return };
    summary(canvas, row, replay, playback, show);
    if rows.remaining() >= 7
        && let Some(usage) = playback.usage
        && let Some(row) = rows.next_row()
    {
        let file = format_bytes(usage.file_bytes);
        let mut spans = vec![Span::styled(
            format!(" Events file  {file}"),
            theme.label_style(),
        )];
        if let Some(size) = usage.day_bytes {
            let rate = format!("Recent samples ≈ {}/day", format_bytes(size));
            spans.extend([Span::raw("   "), Span::styled(rate, theme.label_style())]);
        }
        spans.push(Span::raw("   "));
        spans.push(Span::styled(
            "Overlapping incidents share samples",
            theme.muted_style(),
        ));
        canvas.line(row, &Line::from(spans));
    }
    let Some(rest) = rows.rest() else { return };
    if let Some(why) = &playback.trouble {
        say(canvas, rest, &clean(why), theme);
    } else if let Some(record) = &playback.record {
        if replay.inspecting() {
            snapshot(canvas, rest, record, playback.full_ms, show);
        } else {
            charts(canvas, rest, playback, record, show);
        }
    } else {
        say(
            canvas,
            rest,
            "No readings captured in this interval. Gaps stay empty while the machine or recorder is off.",
            theme,
        );
    }
}

fn summary(
    canvas: &mut Canvas<'_>,
    row: Rect,
    replay: &Replay,
    playback: &Playback,
    show: &Show<'_>,
) {
    let window = playback.window;
    let theme = show.theme;
    let offset = show.model.utc_offset_s;
    let span = window.to_ms.saturating_sub(window.from_ms);
    let day = span == DAY_MS;
    let source = replay.incident.map_or_else(
        || if day { "Last 24h" } else { "Replay" }.to_owned(),
        |it| format!("#{} {} · ±6h", it.number, it.kind),
    );
    let time = |ms| {
        if span <= 600_000 {
            format_local_second(utc_ns(ms), offset)
        } else {
            format_local_short(utc_ns(ms), offset)
        }
    };
    let range = format!("{} – {}", time(window.from_ms), time(window.to_ms));
    let mut summary = vec![
        Span::styled(format!(" {source}"), Style::new().fg(theme.primary)),
        Span::raw("  "),
        Span::styled(range, theme.text_style()),
    ];
    if replay
        .incident
        .is_some_and(|it| it.window.to_ms > replay.now_ms)
    {
        summary.extend([
            Span::raw("  "),
            Span::styled("collecting", Style::new().fg(theme.success)),
        ]);
    }
    if !day {
        let duration = format_span(span.unsigned_abs() / 1000);
        summary.extend([Span::raw("  "), Span::styled(duration, theme.label_style())]);
    }
    for note in [
        counted(playback.count, "sample"),
        counted(playback.gaps, "gap"),
    ] {
        summary.extend([Span::raw("  ·  "), Span::styled(note, theme.label_style())]);
    }
    canvas.line(row, &Line::from(summary));
}

/// The full readings are much wider than a chart. Page them in the same
/// order as they appear in the event detail.
fn snapshot(
    canvas: &mut Canvas<'_>,
    area: Rect,
    record: &Record,
    full_ms: Option<i64>,
    show: &Show<'_>,
) {
    let mut rows = RowCursor::new(area);
    let Some(top) = rows.next_row() else { return };
    let theme = show.theme;
    let Some(full_ms) = full_ms else {
        say(canvas, area, "No full snapshot in this interval.", theme);
        return;
    };
    let time = format_local_datetime(utc_ns(full_ms), show.model.utc_offset_s);
    let title = format!(" Full snapshot  {time}");
    canvas.write(top, &title, theme.label_style());
    let Some(rest) = rows.rest() else { return };
    let programs = record.programs.iter().map(|it| clean(it));
    let values = record
        .everything
        .iter()
        .map(|(name, value)| format!("{}  {value}", clean(name)));
    let width = usize::from(rest.width);
    let all = programs
        .chain(values)
        .flat_map(|line| wrap_words(&line, width))
        .collect::<Vec<_>>();
    let start = page_start(canvas, rest, all.len(), show);
    let mut rows = RowCursor::new(rest);
    for line in all.iter().skip(start) {
        let Some(row) = rows.next_row() else { return };
        canvas.write(row, line, theme.text_style());
    }
}

pub(super) fn page_start(
    canvas: &mut Canvas<'_>,
    area: Rect,
    count: usize,
    show: &Show<'_>,
) -> usize {
    let height = usize::from(area.height).max(1);
    let pages = count.div_ceil(height).max(1);
    let page = show.ui.page().min(pages - 1);
    canvas.pages(page, pages - page - 1);
    draw_on_border(
        canvas,
        area,
        &page_tails((page, pages), Vec::new(), "part", ARROWS_TURN),
        show.theme,
    );
    page * height
}

fn charts(
    canvas: &mut Canvas<'_>,
    area: Rect,
    playback: &Playback,
    record: &Record,
    show: &Show<'_>,
) {
    let replay = &show.ui.replay;
    let theme = show.theme;
    let offset = show.model.utc_offset_s;
    let selected = replay.selected();
    let window = playback.window;
    let at = selected.map_or_else(|| replay.cursor(), |i| record.rows[i].0);
    let mut rows = RowCursor::new(area);
    if area.height >= 5
        && let Some(top) = rows.next_row()
    {
        let at_time = format_local_datetime(utc_ns(at), offset);
        let message = if selected.is_none() {
            "no reading"
        } else if window.bucket_ms() > 1 {
            "interval ending"
        } else {
            "reading"
        };
        let mut line = vec![Span::styled(
            format!(" ▼ {message}  {at_time}"),
            Style::new().fg(theme.accent),
        )];
        if let (Some(first), Some(last)) = (playback.first_ms, playback.last_ms) {
            let short = |ms| format_local_short(utc_ns(ms), offset);
            line.push(Span::raw("   "));
            line.push(Span::styled(
                format!("recorded {} – {}", short(first), short(last)),
                theme.label_style(),
            ));
        }
        line.push(Span::raw("   "));
        line.push(Span::styled(
            "· marks missing data   click to zoom",
            theme.muted_style(),
        ));
        canvas.line(top, &Line::from(line));
    }
    let Some(axis) = rows.next_row() else { return };
    let track = Track::new(axis, window);
    track.axis(canvas, at, offset, theme);
    let Some(rest) = rows.rest() else { return };
    let mut columns: Vec<_> = record.columns.iter().enumerate().collect();
    columns.sort_by_key(|(_, column)| priority(column));
    let start = page_start(canvas, rest, columns.len(), show);
    let mut rows = RowCursor::new(rest);
    for (index, column) in columns.into_iter().skip(start) {
        let Some(row) = rows.next_row() else { break };
        let value = selected.and_then(|i| record.rows[i].1.get(index).copied().flatten());
        let series = Series {
            index,
            column,
            record,
            value: value.map(f64::from),
        };
        track.draw(canvas, row, &series, theme);
    }
}

fn featured(column: &Column) -> usize {
    FIGURES
        .iter()
        .position(|(metric, kept, _)| (column.metric, column.kept) == (*metric, *kept))
        .unwrap_or(FIGURES.len())
}

fn priority(column: &Column) -> (u8, usize) {
    let metric = column.metric;
    let rank = featured(column);
    if matches!(metric, Metric::BoardVoltage | Metric::BoardTemperature) {
        (4, rank)
    } else if matches!(
        metric,
        Metric::HostPowerTotal
            | Metric::CpuPowerPackage
            | Metric::GpuPowerPeak
            | Metric::GpuPowerJump
            | Metric::GpuPowerDraw
            | Metric::CpuUtilizationTotal
            | Metric::GpuUtilizationCompute
            | Metric::CpuTemperaturePackage
            | Metric::GpuTemperature
            | Metric::SocTemperature
    ) {
        (0, rank)
    } else if let Some(at) = PRESSURE.iter().position(|item| item.0 == metric) {
        (1, at)
    } else if let Some(at) = ACTIVITY.iter().position(|item| item.0 == metric) {
        (2, at)
    } else {
        (3, rank)
    }
}

struct Series<'a> {
    index: usize,
    column: &'a Column,
    record: &'a Record,
    value: Option<f64>,
}

impl Series<'_> {
    fn formatted(&self, value: f64) -> String {
        match self.column.metric {
            Metric::DiskAwait => format!("{value:.2} ms"),
            Metric::BoardVoltage => format!("{value:.3} V"),
            Metric::CpuUtilizationIowait => format!("{value:.2}%"),
            metric if PRESSURE.iter().any(|item| item.0 == metric) => format!("{value:.2}%"),
            metric => format_value(value, metric.unit()),
        }
    }

    fn label(&self) -> String {
        let col = self.column;
        if let Some((_, label)) = PRESSURE.iter().find(|item| item.0 == col.metric) {
            return (*label).to_owned();
        }
        let label = ACTIVITY
            .iter()
            .find(|item| item.0 == col.metric)
            .map(|item| item.1)
            .or_else(|| FIGURES.get(featured(col)).map(|item| item.2))
            .unwrap_or_else(|| col.metric.label());
        format!("{} {label}", clean(&col.part))
    }

    /// Each reading describes the interval from the previous one. Over a
    /// missing interval only mark the reading itself. Empty cells remain
    /// empty, including on either side of the captured samples.
    fn bars(&self, window: Window, count: usize) -> Vec<Option<f64>> {
        let mut bars = vec![None; count];
        let max_step = window.bucket_ms().saturating_add(GAP_MS);
        let mut previous = None;
        for (time, values) in &self.record.rows {
            let at = position(window, *time, count);
            let last = previous.replace(*time);
            let Some(value) = values.get(self.index).copied().flatten() else {
                continue;
            };
            let from = last
                .filter(|before| time.saturating_sub(*before) <= max_step)
                .map_or(at, |before| {
                    position(window, before, count).saturating_add(1).min(at)
                });
            for bar in &mut bars[from..=at] {
                let value = f64::from(value);
                *bar = Some(bar.map_or(value, |prior| combine(prior, value, self.column.kept)));
            }
        }
        bars
    }
}

const fn combine(earlier: f64, later: f64, kept: Kept) -> f64 {
    match kept {
        Kept::Highest => earlier.max(later),
        Kept::Lowest => earlier.min(later),
        Kept::Last => later,
    }
}

pub(super) fn position(window: Window, at: i64, count: usize) -> usize {
    let span = window.to_ms.saturating_sub(window.from_ms).max(1);
    let n = i64::try_from(count).unwrap_or(i64::MAX);
    let elapsed = at.saturating_sub(window.from_ms).clamp(0, span);
    usize::try_from(elapsed.saturating_mul(n) / span)
        .unwrap_or(0)
        .min(count.saturating_sub(1))
}

struct Track {
    left: Rect,
    value: Rect,
    plot: Rect,
    summary: Rect,
    window: Window,
}

impl Track {
    fn new(row: Rect, window: Window) -> Self {
        let (left, rest) = split_columns(row, (row.width / 3).clamp(12, 26));
        let (value, rest) = split_columns(rest, 12);
        let width = if rest.width < 36 {
            rest.width
        } else {
            rest.width - 17
        };
        let (plot, summary) = split_columns(rest, width);
        Self {
            left,
            value,
            plot,
            summary,
            window,
        }
    }

    fn axis(&self, canvas: &mut Canvas<'_>, at: i64, offset: i32, theme: &ThemePalette) {
        let dim = theme.label_style();
        canvas.write(self.left, " METRIC", dim);
        canvas.write(
            self.value,
            &format_local_second(utc_ns(at), offset),
            Style::new().fg(theme.accent),
        );
        canvas.write(self.summary, "OVER INTERVAL", dim);
        let plot = self.plot;
        if plot.width == 0 {
            return;
        }
        let pointer = plot.x + saturate_u16(position(self.window, at, usize::from(plot.width)));
        if plot.width >= 20 {
            let span = self.window.to_ms - self.window.from_ms;
            let steps = plot.width / 20;
            for step in 0..=steps {
                let time = self.window.from_ms + span * i64::from(step) / i64::from(steps);
                let time = format_local_second(utc_ns(time), offset);
                let x = plot.x
                    + saturate_u16(
                        usize::from(plot.width - 8) * usize::from(step) / usize::from(steps),
                    );
                if (x..x + 8).contains(&pointer) {
                    continue;
                }
                canvas.write(
                    Rect {
                        x,
                        width: 8,
                        ..plot
                    },
                    &time,
                    dim,
                );
            }
        }
        canvas.write(
            Rect {
                x: pointer,
                width: 1,
                ..plot
            },
            "▼",
            Style::new().fg(theme.accent),
        );
        canvas.hit(plot, Hit::Timeline(plot));
    }

    fn draw(&self, canvas: &mut Canvas<'_>, row: Rect, series: &Series<'_>, theme: &ThemePalette) {
        let here = |area: Rect| Rect { y: row.y, ..area };
        let name = truncate_to_width(
            &series.label(),
            usize::from(self.left.width.saturating_sub(1)),
        );
        let style = theme.gpu_style(&name, theme.label_style());
        canvas.write(here(self.left), &format!(" {name}"), style);
        let unit = series.column.metric.unit();
        canvas.write(
            here(self.value),
            &series
                .value
                .map_or_else(|| NOT_AVAILABLE.to_owned(), |value| series.formatted(value)),
            theme.text_style(),
        );
        let plot = here(self.plot);
        if plot.width == 0 {
            return;
        }
        let mut bars = series.bars(self.window, usize::from(plot.width) * 2);
        let kept = series.column.kept;
        let summary = bars
            .iter()
            .copied()
            .flatten()
            .reduce(|a, b| combine(a, b, kept));
        if let Some(value) = summary {
            let label = match kept {
                Kept::Lowest => "min",
                Kept::Highest => "max",
                Kept::Last => "end",
            };
            canvas.write(
                here(self.summary),
                &format!("{label} {}", series.formatted(value)),
                theme.text_style(),
            );
        }
        canvas.hit(plot, Hit::Timeline(plot));
        let chart = match unit {
            Unit::Volts => return voltage_plot(canvas, plot, &mut bars, theme, false),
            Unit::Percent if PRESSURE.iter().any(|item| item.0 == series.column.metric) => {
                Chart::of_bars(&bars, None, theme.ramp(LevelScale::PRESSURE))
            }
            Unit::Percent => {
                Chart::of_bars(&bars, None, theme.ramp(LevelScale::PERCENT)).max(Some(100.0))
            }
            Unit::DegC => {
                Chart::of_bars(&bars, None, theme.ramp(LevelScale::TEMPERATURE)).max(Some(100.0))
            }
            _ => {
                let color = theme.gpu_label_color(&name).unwrap_or(theme.primary);
                Chart::of_bars(&bars, None, Rgb::from(color))
            }
        };
        chart.mark_gaps("·", theme.border).draw(canvas, plot);
    }
}
