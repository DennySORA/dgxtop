//! The last seconds of each sensor on its own clock. A click selects the
//! poll holding the peak or voltage excursion, even if the driver returned
//! many samples at once.

use std::collections::BTreeMap;

use crossterm::event::KeyCode;
use dgxtop_core::event::power::{Frame, Trace};
use dgxtop_core::event::timeline::Window;
use dgxtop_core::event::{EventKind, Logged};
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::Show;
use super::events::{timestamp, utc_ns};
use super::timeline::{page_start, position};
use crate::color::Rgb;
use crate::format::{clean, format_local_second, truncate_to_width, wrap_words};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::PowerInspection;
use crate::theme::ThemePalette;
use crate::widgets::{Chart, RowCursor, split_columns};

pub(super) const INSPECT_KEYS: &[&str] = &[
    ",/. poll · [/] 1 s · Home/End first/last · y copy · Enter/Esc back",
    ",/. poll · [/] 1 s · y copy · Enter back",
    ",/. poll · Enter back",
    "Enter back",
];

pub(super) fn keys(show: &Show<'_>) -> &'static [&'static str] {
    if show
        .model
        .power
        .as_ref()
        .is_none_or(|t| t.frames.is_empty())
    {
        return &["←/→ page · c hardware · t timeline", "←/→ page"];
    }
    &[
        "←/→ page · Enter inspect · c hardware · t timeline · y copy · e export",
        "Enter inspect · c hardware · t timeline · y copy",
        "Enter inspect · c hardware · y copy",
        "Enter inspect · y copy",
        "Enter inspect",
    ]
}

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let frozen = show.ui.power.as_ref();
    let trace = frozen.map(|it| &it.trace).or(show.model.power.as_ref());
    let mut panel = Panel {
        width: usize::from(area.width.saturating_sub(2)),
        offset: show.model.utc_offset_s,
        theme: show.theme,
        rows: Vec::new(),
    };
    if let Some(trace) = trace.filter(|trace| !trace.frames.is_empty()) {
        let window = Window {
            from_ms: trace.frames[0].at_ms,
            to_ms: trace.frames[trace.frames.len() - 1].at_ms,
        };
        if frozen.is_none() {
            let from = panel.time(window.from_ms);
            let to = panel.time(window.to_ms);
            panel.text(
                &format!("Fast power  {from} – {to} · last reading at right"),
                show.theme.title_style(),
            );
        }
        panel.charts(trace, window, frozen);
        if let Some(inspection) = frozen {
            let charts = panel.rows.len();
            panel.sample(inspection);
            // Keep the charts in place while stepping between short and
            // long polls, unless they would crowd out the poll itself.
            if charts + 3 > usize::from(area.height) {
                panel.rows.rotate_left(charts);
            }
        } else {
            panel.change(&show.model.events.events);
            for line in trace.lines() {
                let style = if line.ends_with(" flagged") {
                    show.theme.danger_style()
                } else {
                    show.theme.text_style()
                };
                panel.text(&line, style);
            }
            panel.text(
                "Click a bar for its poll. Each row has its own scale. Dots mark gaps. Board sensors may refresh slower than polling.",
                show.theme.muted_style(),
            );
        }
    } else {
        panel.text(
            "No fast samples yet. The recorder needs a readable local power or voltage sensor.",
            show.theme.muted_style(),
        );
        panel.change(&show.model.events.events);
    }
    let start = page_start(canvas, area, panel.rows.len(), show);
    let mut rows = RowCursor::new(area);
    for item in panel.rows.into_iter().skip(start) {
        let Some(row) = rows.next_row() else { break };
        match item {
            Row::Text(line, style, action) => {
                canvas.write(row, &line, style);
                if let Some(key) = action {
                    canvas.hit(row, Hit::Key(key));
                }
            }
            Row::Peaks(name, peaks) => peaks.draw(canvas, row, &name, show.theme),
        }
    }
}

enum Row {
    Text(String, Style, Option<KeyCode>),
    Peaks(String, Peaks),
}

struct Panel<'a> {
    width: usize,
    offset: i32,
    theme: &'a ThemePalette,
    rows: Vec<Row>,
}

impl Panel<'_> {
    fn time(&self, ms: i64) -> String {
        let time = format_local_second(utc_ns(ms), self.offset);
        format!("{time}.{:03}", ms.rem_euclid(1_000))
    }

    fn text(&mut self, words: &str, style: Style) {
        self.rows.extend(
            wrap_words(&clean(words), self.width)
                .into_iter()
                .map(|line| Row::Text(format!(" {line}"), style, None)),
        );
    }

    fn change(&mut self, events: &[Logged]) {
        let Some(logged) = events.iter().find(|it| it.kind == EventKind::PowerLimit) else {
            self.text("No recorded limit changes.", self.theme.muted_style());
            return;
        };
        let event = &logged.event;
        let when = timestamp(event.at_ms, self.offset);
        let change = format!(
            "Last limit change  {when} · {} · {} · c history",
            event.subject, event.summary
        );
        let style = Style::new().fg(self.theme.warning);
        for text in wrap_words(&clean(&change), self.width) {
            self.rows.push(Row::Text(
                format!(" {text}"),
                style,
                Some(KeyCode::Char('c')),
            ));
        }
    }

    fn sample(&mut self, inspection: &PowerInspection) {
        let frames = &inspection.trace.frames;
        let frame = &frames[inspection.index];
        let time = timestamp(frame.at_ms, self.offset);
        let source = inspection
            .event
            .map_or_else(|| "Frozen".to_owned(), |number| format!("#{number}"));
        self.text(
            &format!(
                "{source}  {time} · poll {} of {}",
                inspection.index + 1,
                frames.len()
            ),
            self.theme.title_style(),
        );
        for cpu in &frame.cpu {
            let line = if cpu.interval_ms > 0.0 {
                format!(
                    "{}  {:.2} W over {:.2} ms",
                    cpu.name, cpu.watts, cpu.interval_ms
                )
            } else {
                format!("{}  {:.2} W", cpu.name, cpu.watts)
            };
            self.text(&line, self.theme.text_style());
        }
        for gpu in &frame.gpu {
            let style = self.theme.gpu_style(&gpu.name, self.theme.label_style());
            let source = if gpu.instant { " · instant field" } else { "" };
            self.text(&format!("{}  {}{source}", gpu.name, gpu.id), style);
            if gpu.samples.is_empty() {
                self.text("No new driver samples", self.theme.muted_style());
            }
            for &(us, watts) in &gpu.samples {
                let time = self.time(us.div_euclid(1_000));
                self.text(
                    &format!("  {time}{:03}  {watts:.3} W", us.rem_euclid(1_000)),
                    self.theme.text_style(),
                );
            }
        }
        self.board(frame);
        for limit in &frame.limits {
            self.text(
                &format!("{} limit  {:.2} W · {}", limit.name, limit.watts, limit.id),
                self.theme.label_style(),
            );
        }
        for issue in &frame.issues {
            self.text(issue, Style::new().fg(self.theme.warning));
        }
    }

    fn board(&mut self, frame: &Frame) {
        for rail in &frame.rails {
            let mut parts = vec![format!("{}  {:.3} V", rail.name, rail.volts)];
            if let Some(low) = rail.low {
                parts.push(format!("low threshold {low:.3} V"));
            }
            if let Some(high) = rail.high {
                parts.push(format!("high threshold {high:.3} V"));
            }
            if let Some(alarm) = rail.alarm {
                parts.push(if alarm { "alarm" } else { "alarm clear" }.to_owned());
            }
            let style = if rail.warning() {
                self.theme.danger_style()
            } else {
                self.theme.text_style()
            };
            self.text(&parts.join(" · "), style);
        }
    }

    fn charts(&mut self, trace: &Trace, window: Window, frozen: Option<&PowerInspection>) {
        let columns = self.width.saturating_sub(PEAK_LABEL + VALUE_WIDTH + 1);
        if columns == 0 {
            return;
        }
        let mut by_device = BTreeMap::new();
        let mut rails = BTreeMap::new();
        for (index, frame) in trace.frames.iter().enumerate() {
            let here = position(window, frame.at_ms, columns);
            let show_value = frozen.is_none_or(|inspection| inspection.index == index);
            for cpu in &frame.cpu {
                by_device
                    .entry((cpu.name.as_str(), ""))
                    .or_insert_with(|| Peaks::new(columns, None))
                    .take(here, cpu.watts, index, show_value);
            }
            for gpu in &frame.gpu {
                let series = by_device
                    .entry((gpu.name.as_str(), gpu.id.as_str()))
                    .or_insert_with(|| Peaks::new(columns, None));
                for &(us, watts) in &gpu.samples {
                    series.take(
                        position(window, us.div_euclid(1_000), columns),
                        watts,
                        index,
                        show_value,
                    );
                }
            }
            for rail in &frame.rails {
                let series = rails
                    .entry((rail.name.as_str(), ""))
                    .or_insert_with(|| Peaks::new(columns, Some(rail.volts)));
                series.take(here, rail.volts, index, show_value);
                series.warning |= rail.warning();
            }
        }
        if let Some(inspection) = frozen
            && !(by_device.is_empty() && rails.is_empty())
        {
            let ms = trace.frames[inspection.index].at_ms;
            let indent = PEAK_LABEL + 2 + position(window, ms, columns);
            self.rows.push(Row::Text(
                format!("{}▼", " ".repeat(indent)),
                Style::new().fg(self.theme.accent),
                None,
            ));
        }
        for ((name, _), peaks) in by_device.into_iter().chain(rails) {
            if peaks.bars.iter().any(Option::is_some) {
                self.rows.push(Row::Peaks(clean(name), peaks));
            }
        }
    }
}

const PEAK_LABEL: usize = 18;
const VALUE_WIDTH: usize = 10;

struct Peaks {
    bars: Vec<Option<f64>>,
    polls: Vec<usize>,
    /// A voltage can dip or spike. Keep the largest excursion from the
    /// first reading of the window in each cell, in either direction.
    reference: Option<f64>,
    reading: Option<f64>,
    warning: bool,
}

impl Peaks {
    fn new(columns: usize, reference: Option<f64>) -> Self {
        Self {
            bars: vec![None; columns],
            polls: vec![0; columns],
            reference,
            reading: None,
            warning: false,
        }
    }

    fn take(&mut self, column: usize, value: f64, poll: usize, show_value: bool) {
        if show_value {
            self.reading = Some(value);
        }
        let score = |v: f64| self.reference.map_or(v, |start| (v - start).abs());
        if self.bars[column].is_none_or(|high| score(value) > score(high)) {
            self.bars[column] = Some(value);
            self.polls[column] = poll;
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>, row: Rect, name: &str, theme: &ThemePalette) {
        let (left, rest) = split_columns(row, saturate_u16(PEAK_LABEL + 1));
        let (plot, right) = split_columns(rest, saturate_u16(self.bars.len()));
        let label = format!(" {}", truncate_to_width(name, PEAK_LABEL));
        canvas.write(left, &label, theme.gpu_style(name, theme.label_style()));
        let color = if self.warning {
            theme.danger
        } else if self.reference.is_some() {
            theme.secondary
        } else {
            theme.gpu_label_color(name).unwrap_or(theme.primary)
        };
        let reading = match self.reading {
            Some(v) if self.reference.is_some() => format!("{v:7.3} V"),
            Some(w) => format!("{w:7.1} W"),
            None => "      —".to_owned(),
        };
        canvas.write(right, &reading, Style::new().fg(color));
        let mut bars = Vec::with_capacity(self.bars.len() * 2);
        for (column, &value) in self.bars.iter().enumerate() {
            bars.extend([value; 2]);
            if value.is_some() {
                let cell = Rect {
                    x: plot.x + saturate_u16(column),
                    width: 1,
                    ..plot
                };
                canvas.hit(cell, Hit::Power(self.polls[column]));
            }
        }
        if self.reference.is_some() {
            voltage_plot(canvas, plot, &mut bars, theme, self.warning);
        } else {
            Chart::of_bars(&bars, None, Rgb::from(color))
                .mark_gaps("·", theme.text_dim)
                .draw(canvas, plot);
        }
    }
}

/// Show voltage changes on the range of this sensor. Measuring from zero
/// would hide even a 0.5 V dip on a 12 V rail on a single terminal row.
pub(super) fn voltage_plot(
    canvas: &mut Canvas<'_>,
    plot: Rect,
    bars: &mut [Option<f64>],
    theme: &ThemePalette,
    warning: bool,
) {
    let color = if warning {
        theme.danger
    } else {
        theme.secondary
    };
    let low = bars
        .iter()
        .flatten()
        .copied()
        .reduce(f64::min)
        .unwrap_or_default();
    for v in bars.iter_mut().flatten() {
        *v -= low;
    }
    if bars.iter().flatten().any(|v| *v > 0.0) {
        Chart::of_bars(bars, None, Rgb::from(color))
            .mark_gaps("·", theme.text_dim)
            .draw(canvas, plot);
        return;
    }
    // Like the charts, align short histories with the right edge.
    let start = plot
        .right()
        .saturating_sub(saturate_u16(bars.len().div_ceil(2)));
    for (i, pair) in bars.chunks(2).enumerate() {
        let cell = Rect {
            x: start + saturate_u16(i),
            width: 1,
            ..plot
        };
        if pair.iter().any(Option::is_some) {
            canvas.write(cell, "─", Style::new().fg(color));
        } else {
            canvas.write(cell, "·", theme.muted_style());
        }
    }
}
