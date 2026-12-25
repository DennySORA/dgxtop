//! GPU module: in the overview one panel with, per GPU, a headline, the
//! utilization bar with its chart under it and the memory bar (D-38, D-43);
//! the GPU view shows one GPU: four live bars over its live and deep
//! information in blocks of rows, laid out in columns (D-50, [`view`]).

mod blocks;
mod columns;
mod facts;
mod readings;
mod view;

use dgxtop_core::view::{
    GpuCard, GpuView, OVERVIEW_GPU_CHART_ROWS, OVERVIEW_GPU_ROWS, ViewModel, overview_gpus_rows,
};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use self::facts::{reported, slowdown_spans};
use self::readings::{OVERVIEW_READINGS, overview_readings, render_bar};
use super::ModuleBuildError;
use super::common::{
    ManifestSpec, Output, RowCursor, build_manifest, cell_label, cell_spans, draw_line,
    fan_speed_spans, fraction_ratio, gauge_row, labeled_cell, message, no_data, panel,
    percent_ratio, power_icon, render_chart, separator, split_columns, temperature_spans,
};
use crate::format::{CellDetail, clean, display_width, value_text};
use crate::num::saturate_u16;
use crate::registry::{
    DisplayContext, DisplayModule, DisplayModuleManifest, OverviewCell, RenderOutput, Slot,
    controls,
};
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{Gauge, draw_divider};

const MAX_CARD_ROWS: u16 = 3;

/// Module id of the GPU panel and the GPU view.
pub const GPU_MODULE_ID: &str = "gpu";

/// How busy the busiest GPU is, 0 to 1.
pub(crate) fn busiest_gpu(model: &ViewModel) -> f64 {
    let cards = model.modules.gpu.as_deref().map(|gpu| gpu.cards.iter());
    cards
        .into_iter()
        .flatten()
        .filter_map(|card| card.utilization.value_f64())
        .fold(0.0, f64::max)
        / 100.0
}

/// The card's memory as one bar with its value: the framebuffer in use, or
/// what a unified-memory GPU holds of the RAM.
pub(crate) fn memory_gauge(
    canvas: &mut Canvas<'_>,
    area: Rect,
    card: &GpuCard,
    theme: &ThemePalette,
) {
    let [_, memory] = overview_readings(card);
    let label = saturate_u16(memory.label.len()) + 1;
    canvas
        .buffer_mut()
        .set_string(area.x, area.y, memory.label, theme.label_style());
    let bar = Rect {
        x: area.x + label,
        width: area.width.saturating_sub(label),
        ..area
    };
    Gauge::new(memory.ratio(), &memory.value, theme)
        .level(memory.level())
        .draw(canvas, bar);
}

/// `62°C   312 W   2715 MHz   fan 62%`: what the card reports of itself
/// now, and what slows it down, as far as it fits in `room` columns.
pub(crate) fn live_facts(card: &GpuCard, theme: &ThemePalette, room: usize) -> Line<'static> {
    let mut facts: Vec<Vec<Span<'static>>> = Vec::new();
    if reported(&card.temperature) {
        let mut temperature = vec![Span::styled(
            value_text(&card.temperature),
            theme.temperature_style(&card.temperature),
        )];
        temperature.extend(slowdown_spans(card, theme));
        facts.push(temperature);
    }
    let clock = card.clocks.first().map(|clock| &clock.cell);
    for cell in std::iter::once(&card.power_draw).chain(clock) {
        if reported(cell) {
            facts.push(vec![Span::styled(value_text(cell), theme.text_style())]);
        }
    }
    if reported(&card.fan) {
        facts.push(vec![
            Span::styled("fan ", theme.label_style()),
            Span::styled(value_text(&card.fan), theme.fan_style(&card.fan)),
        ]);
    }
    let mut line = Line::default();
    for fact in facts {
        let gap = if line.spans.is_empty() { "" } else { "   " };
        let fact = std::iter::once(Span::raw(gap)).chain(fact);
        let longer = Line::from_iter(line.spans.iter().cloned().chain(fact));
        if longer.width() > room {
            break;
        }
        line = longer;
    }
    line
}

#[derive(Debug)]
pub struct GpuModule {
    manifest: DisplayModuleManifest,
}

impl GpuModule {
    /// # Errors
    ///
    /// Returns a `ModuleBuildError` when the module's static manifest is
    /// invalid, which is a build defect.
    pub fn new() -> Result<Self, ModuleBuildError> {
        Ok(Self {
            manifest: build_manifest(&ManifestSpec {
                id: GPU_MODULE_ID,
                title: "GPU devices",
                min_columns: 36,
                min_rows: 4,
                // Above the CPU: the GPU row grows first (D-38).
                priority: 95,
                slots: &[Slot::Overview, Slot::Detail],
            })?,
        })
    }
}

impl DisplayModule for GpuModule {
    fn manifest(&self) -> &DisplayModuleManifest {
        &self.manifest
    }

    fn overview_cell(&self) -> Option<OverviewCell> {
        Some(OverviewCell::at(1, 0, 100))
    }

    fn preferred_rows(&self, model: &ViewModel, _width: u16, slot: Slot) -> Option<u16> {
        if slot == Slot::Detail {
            return None;
        }
        let Some(gpu) = model.modules.gpu.as_deref() else {
            return Some(3);
        };
        if gpu.cards.is_empty() {
            return Some(3);
        }
        let reason = u16::from(gpu.unavailable_reason.is_some());
        let count = saturate_u16(gpu.cards.len());
        Some(2 + reason + overview_gpus_rows(count))
    }

    fn render(
        &self,
        context: &DisplayContext,
        model: &ViewModel,
        area: Rect,
        canvas: &mut Canvas<'_>,
    ) -> RenderOutput {
        let mut output = Output::default();
        let Some(gpu) = model.modules.gpu.as_deref() else {
            let inner = panel(canvas, area, "GPU", context);
            message(canvas, inner, &no_data("gpu"), context.theme.muted_style());
            output.label("gpu: no data");
            return output.finish();
        };
        if gpu.cards.is_empty() {
            let inner = panel(canvas, area, "GPU", context);
            let reason = gpu.unavailable_reason.as_deref().map_or_else(
                || "no GPUs reported".to_owned(),
                |reason| format!("GPU unavailable: {}", clean(reason)),
            );
            message(canvas, inner, &reason, context.theme.muted_style());
            output.label(format!("gpu: {reason}"));
            return output.finish();
        }
        if context.slot == Slot::Detail {
            self.render_detail(context, model, gpu, area, canvas, &mut output);
        } else {
            self.render_overview(context, model, gpu, area, canvas, &mut output);
        }
        output.finish()
    }
}

impl GpuModule {
    /// The overview GPU panel (module docs): a gray divider between two GPUs
    /// when the panel has the rows for it (D-66); a panel too short for the
    /// gauges falls back to one compact row per GPU.
    fn render_overview(
        &self,
        context: &DisplayContext,
        model: &ViewModel,
        gpu: &GpuView,
        area: Rect,
        canvas: &mut Canvas<'_>,
        output: &mut Output,
    ) {
        let count = gpu.cards.len();
        let title = format!("GPUs  {count}x");
        let inner = panel(canvas, area, &title, context);
        let mut rows = RowCursor::new(inner);
        Self::render_partial_reason(gpu, &mut rows, canvas, context);
        if rows.remaining() / saturate_u16(count).max(1) < OVERVIEW_GPU_ROWS {
            if let Some(list) = rows.rest() {
                self.render_card_list(context, model, gpu, list, canvas, output);
            }
            return;
        }
        let widths = ReadingWidths::of(gpu);
        let dividers = rows.remaining() >= overview_gpus_rows(saturate_u16(count));
        for (index, card) in gpu.cards.iter().enumerate() {
            if index > 0
                && dividers
                && let Some(row) = rows.next_row()
            {
                draw_divider(canvas, row, &[], context.theme);
            }
            let Some(block) = rows.take(OVERVIEW_GPU_ROWS) else {
                break;
            };
            render_overview_gpu(canvas, block, card, widths, context);
            output.entity_target(
                model,
                &self.manifest,
                controls::GPU_CARD,
                block,
                card.entity_id.clone(),
            );
            add_card_labels(output, card, context);
        }
    }

    /// `partial: <reason>` when some GPUs could not be read.
    fn render_partial_reason(
        gpu: &GpuView,
        rows: &mut RowCursor,
        canvas: &mut Canvas<'_>,
        context: &DisplayContext,
    ) {
        if let Some(reason) = gpu.unavailable_reason.as_deref()
            && let Some(row) = rows.next_row()
        {
            let text = format!("partial: {}", clean(reason));
            draw_line(
                canvas.buffer_mut(),
                row,
                &Line::from(Span::styled(text, context.theme.label_style())),
            );
        }
    }

    /// One to three rows per GPU when the panel is too short for frames.
    fn render_card_list(
        &self,
        context: &DisplayContext,
        model: &ViewModel,
        gpu: &GpuView,
        area: Rect,
        canvas: &mut Canvas<'_>,
        output: &mut Output,
    ) {
        let mut rows = RowCursor::new(area);
        let count = saturate_u16(gpu.cards.len());
        let per_card = (rows.remaining() / count.max(1)).clamp(1, MAX_CARD_ROWS);
        let capacity = usize::from(rows.remaining() / per_card);
        let overflow = gpu.cards.len() > capacity && capacity > 1;
        let shown = if overflow {
            capacity - 1
        } else {
            gpu.cards.len().min(capacity)
        };
        for card in gpu.cards.iter().take(shown) {
            let Some(card_area) = rows.take(per_card) else {
                break;
            };
            render_card(canvas, card_area, card, context);
            output.entity_target(
                model,
                &self.manifest,
                controls::GPU_CARD,
                card_area,
                card.entity_id.clone(),
            );
            add_card_labels(output, card, context);
        }
        if overflow && let Some(row) = rows.next_row() {
            let text = format!(
                "+{} more GPUs (press 2 for the GPU view)",
                gpu.cards.len() - shown
            );
            canvas.buffer_mut().set_stringn(
                row.x,
                row.y,
                text,
                usize::from(row.width),
                context.theme.muted_style(),
            );
        }
    }

    /// The GPU view of the selected GPU ([`view`]).
    fn render_detail(
        &self,
        context: &DisplayContext,
        model: &ViewModel,
        gpu: &GpuView,
        area: Rect,
        canvas: &mut Canvas<'_>,
        output: &mut Output,
    ) {
        if let Some(selected) = selected_card(gpu, model) {
            view::render_gpu_view(
                &self.manifest,
                context,
                model,
                (gpu, selected),
                area,
                canvas,
                output,
            );
        }
    }
}

/// One GPU in the overview (D-43): the headline, the utilization bar with
/// its chart under it, and the memory bar (VRAM, or the RAM a unified GPU's
/// processes hold), which has no chart.
fn render_overview_gpu(
    canvas: &mut Canvas<'_>,
    area: Rect,
    card: &GpuCard,
    widths: ReadingWidths,
    context: &DisplayContext,
) {
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        draw_line(canvas.buffer_mut(), row, &overview_headline(card, context));
    }
    let [utilization, memory] = overview_readings(card);
    let [utilization_width, memory_width] = widths.kinds;
    if let Some(bar) = rows.take(1 + OVERVIEW_GPU_CHART_ROWS) {
        render_bar(
            canvas,
            bar,
            &utilization,
            (utilization_width, widths.column),
            context,
        );
    }
    if let Some(bar) = rows.next_row() {
        render_bar(canvas, bar, &memory, (memory_width, widths.column), context);
    }
}

/// Value widths of the overview GPU bars: one column for every bar, so all
/// gauges line up, and per reading the widest of its kind, so the
/// utilizations of all GPUs end on one column, as do their memories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadingWidths {
    column: u16,
    kinds: [u16; OVERVIEW_READINGS],
}

impl ReadingWidths {
    fn of(gpu: &GpuView) -> Self {
        let mut kinds = [0; OVERVIEW_READINGS];
        for card in &gpu.cards {
            for (kind, reading) in kinds.iter_mut().zip(overview_readings(card)) {
                *kind = (*kind).max(saturate_u16(display_width(&reading.value)));
            }
        }
        Self {
            column: kinds.iter().copied().max().unwrap_or(0),
            kinds,
        }
    }
}

/// `GPU 0 │ NVIDIA GB10 │ 71°C │ ⚡120 W / 250 W │ 1980 MHz │ fan 45%`
/// (D-66); `96°C ▼ thermal slowdown` while the driver holds the GPU's
/// clocks down (D-146).
fn overview_headline(card: &GpuCard, context: &DisplayContext) -> Line<'static> {
    let mut spans = Vec::from(identity_spans(card, context));
    spans.push(separator(context));
    spans.extend(temperature_spans(
        &card.temperature,
        CellDetail::GLANCE,
        context,
    ));
    spans.extend(slowdown_spans(card, context.theme));
    spans.push(separator(context));
    spans.push(power_icon(context));
    spans.extend(power_spans(card, context));
    if let Some(clock) = card.clocks.first() {
        spans.push(separator(context));
        spans.extend(cell_spans(&clock.cell, CellDetail::GLANCE, context));
    }
    spans.extend(fan_spans(card, context));
    Line::from(spans)
}

/// `120 W / 250 W`; the draw alone when the GPU reports no limit.
fn power_spans(card: &GpuCard, context: &DisplayContext) -> Vec<Span<'static>> {
    let mut spans = cell_spans(&card.power_draw, CellDetail::GLANCE, context);
    if reported(&card.power_limit) {
        spans.push(Span::styled(" / ", context.theme.muted_style()));
        spans.extend(cell_spans(&card.power_limit, CellDetail::GLANCE, context));
    }
    spans
}

/// ` │ fan 45%`; nothing when the GPU reports no fan.
fn fan_spans(card: &GpuCard, context: &DisplayContext) -> Vec<Span<'static>> {
    if !reported(&card.fan) {
        return Vec::new();
    }
    let mut spans = vec![
        separator(context),
        Span::styled("fan ", context.theme.label_style()),
    ];
    spans.extend(fan_speed_spans(&card.fan, CellDetail::GLANCE, context));
    spans
}

/// The GPU shown in detail: projection selection, then session, then first.
fn selected_card<'a>(gpu: &'a GpuView, model: &ViewModel) -> Option<&'a GpuCard> {
    let wanted = gpu
        .selected
        .as_ref()
        .or(model.session.selected_entity_id.as_ref());
    wanted
        .and_then(|id| gpu.cards.iter().find(|card| &card.entity_id == id))
        .or_else(|| gpu.cards.first())
}

fn render_card(canvas: &mut Canvas<'_>, area: Rect, card: &GpuCard, context: &DisplayContext) {
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        draw_line(canvas.buffer_mut(), row, &card_headline(card, context));
    }
    if let Some(row) = rows.next_row() {
        let (left, right) = split_columns(row, row.width / 2);
        gauge_row(
            canvas,
            left,
            "util",
            5,
            percent_ratio(&card.utilization),
            &value_text(&card.utilization),
            context,
        );
        if card.unified_memory {
            let mut spans = vec![Span::styled("mem ", context.theme.label_style())];
            spans.push(Span::styled("system RAM · ", context.theme.muted_style()));
            spans.extend(labeled_cell(
                "GPU processes",
                &card.process_allocated,
                CellDetail::COMPACT,
                context,
            ));
            draw_line(canvas.buffer_mut(), right, &Line::from(spans));
        } else {
            let memory = format!(
                "{} / {}",
                value_text(&card.framebuffer_used),
                value_text(&card.framebuffer_total)
            );
            gauge_row(
                canvas,
                right,
                "mem",
                4,
                fraction_ratio(&card.framebuffer_used, &card.framebuffer_total),
                &memory,
                context,
            );
        }
    }
    if let Some(row) = rows.next_row() {
        render_chart(
            canvas,
            row,
            &card.utilization_trend.points,
            Some(100.0),
            context,
        );
    }
}

/// A card's label in its GPU's color (D-123), bold like a title.
fn gpu_label_style(card: &GpuCard, context: &DisplayContext) -> Style {
    let theme = &context.theme;
    theme.gpu_style(&card.label, theme.title_style())
}

/// `GPU 0 │ NVIDIA GeForce RTX 5080` all in the GPU's color (D-123,
/// D-125): the label bold, the bar and the model beside it plain. The bars
/// after it stay gray (D-66).
fn identity_spans(card: &GpuCard, context: &DisplayContext) -> [Span<'static>; 3] {
    let theme = &context.theme;
    let model = theme.gpu_style(&card.label, theme.text_style());
    [
        Span::styled(clean(&card.label), gpu_label_style(card, context)),
        separator(context).style(model),
        Span::styled(clean(&card.name), model),
    ]
}

fn card_headline(card: &GpuCard, context: &DisplayContext) -> Line<'static> {
    let mut spans = Vec::from(identity_spans(card, context));
    spans.push(separator(context));
    spans.extend(temperature_spans(
        &card.temperature,
        CellDetail::GLANCE,
        context,
    ));
    spans.extend(slowdown_spans(card, context.theme));
    spans.push(separator(context));
    spans.extend(power_spans(card, context));
    spans.extend(fan_spans(card, context));
    Line::from(spans)
}

fn add_card_labels(output: &mut Output, card: &GpuCard, context: &DisplayContext) {
    let label = clean(&card.label);
    output.label(cell_label(
        &format!("gpu {label} utilization"),
        &card.utilization,
        context,
    ));
    output.label(cell_label(
        &format!("gpu {label} temperature"),
        &card.temperature,
        context,
    ));
    output.label(cell_label(
        &format!("gpu {label} power"),
        &card.power_draw,
        context,
    ));
    output.label(cell_label(
        &format!("gpu {label} framebuffer used"),
        &card.framebuffer_used,
        context,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures::{display_context, gpu_view, missing, ok};
    use dgxtop_core::metric::CanonicalUnit;
    use dgxtop_core::view::CellState;
    use ratatui::style::Modifier;

    fn text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    /// Both headlines name the GPU in its own color (D-123): the label
    /// bold, the bar and the model beside it too (D-125), the bars after
    /// them gray; and write the temperature in the level color of its share
    /// of 100 °C (D-104).
    #[test]
    fn headlines_color_the_gpu_and_the_temperature() {
        let context = display_context();
        let cards = gpu_view().cards;
        for (number, card) in (0..).zip(&cards) {
            for headline in [
                overview_headline(card, &context),
                card_headline(card, &context),
            ] {
                let color = Some(context.theme.gpu_color(number));
                let [label, bar, model, next] = &headline.spans[..4] else {
                    unreachable!("a headline starts with four spans");
                };
                assert_eq!(label.content, format!("GPU {number}"));
                assert_eq!(label.style.fg, color);
                assert!(label.style.add_modifier.contains(Modifier::BOLD));
                assert_eq!((bar.content.as_ref(), bar.style.fg), (" │ ", color));
                assert_eq!(
                    (model.content.as_ref(), model.style.fg),
                    (card.name.as_str(), color)
                );
                assert!(!model.style.add_modifier.contains(Modifier::BOLD));
                assert_eq!(next.style, context.theme.muted_style());
            }
        }
        let card = &cards[0];
        for headline in [
            overview_headline(card, &context),
            card_headline(card, &context),
        ] {
            let temperature = headline
                .spans
                .iter()
                .find(|span| span.content == "71°C")
                .unwrap();
            assert_eq!(
                temperature.style.fg,
                Some(crate::test_fixtures::temperature_color(71.0))
            );
        }
    }

    /// A GB10 reports neither a power limit nor a fan: the headlines leave
    /// both out instead of naming their state.
    #[test]
    fn headlines_leave_out_a_limit_and_a_fan_the_gpu_does_not_report() {
        let context = display_context();
        let mut card = gpu_view().cards.remove(1);
        card.power_limit = missing(CanonicalUnit::Watts, CellState::Unsupported);
        card.fan = missing(CanonicalUnit::Percent, CellState::Unavailable);
        for headline in [
            text(&overview_headline(&card, &context)),
            text(&card_headline(&card, &context)),
        ] {
            assert!(headline.contains("120 W"), "{headline}");
            assert!(!headline.contains(" / "), "{headline}");
            assert!(!headline.contains("fan"), "{headline}");
            assert!(!headline.contains("unsupported"), "{headline}");
            assert!(!headline.contains("unavailable"), "{headline}");
        }
    }

    #[test]
    fn headlines_show_a_reported_limit_and_fan() {
        let context = display_context();
        let theme = &context.theme;
        let mut card = gpu_view().cards.remove(0);
        // The fan speed in its level color, green up to 50 % (D-126).
        for (speed, color) in [(45.0, theme.success), (75.0, theme.warning)] {
            card.fan = ok(speed, CanonicalUnit::Percent);
            for headline in [
                overview_headline(&card, &context),
                card_headline(&card, &context),
            ] {
                let line = text(&headline);
                assert!(line.contains("120 W / 250 W"), "{line}");
                assert!(line.contains(&format!("fan {speed:.0}")), "{line}");
                let label = headline
                    .spans
                    .iter()
                    .position(|span| span.content == "fan ")
                    .unwrap();
                assert_eq!(headline.spans[label + 1].style.fg, Some(color), "{line}");
            }
        }
    }

    /// A gray line sets two GPUs apart when the panel has the row for it
    /// (D-66); a panel a row short drops the line, never a GPU's rows.
    #[test]
    fn a_gray_line_sets_two_gpus_apart() {
        let context = display_context();
        let model = crate::test_fixtures::view_model(dgxtop_core::commands::ViewKind::Overview, 1);
        let module = GpuModule::new().unwrap();
        let rows = module.preferred_rows(&model, 120, Slot::Overview).unwrap();
        let draw = |height: u16| -> Vec<String> {
            let (buffer, ()) = at_rest(Rect::new(0, 0, 120, height), |canvas| {
                module.render(&context, &model, canvas.area(), canvas);
            });
            (0..height)
                .map(|y| (0..120).map(|x| buffer[(x, y)].symbol()).collect())
                .collect()
        };
        let headline = |lines: &[String], label: &str| {
            lines
                .iter()
                .position(|line| line.contains(&format!("{label} │")))
                .unwrap_or_else(|| panic!("{label}:\n{}", lines.join("\n")))
        };
        let lines = draw(rows);
        let (first, second) = (headline(&lines, "GPU 0"), headline(&lines, "GPU 1"));
        let divider = second - 1;
        assert_eq!(divider, first + usize::from(OVERVIEW_GPU_ROWS));
        assert!(
            lines[divider]
                .trim_matches(['├', '┤'])
                .chars()
                .all(|symbol| symbol == '─'),
            "{}",
            lines.join("\n")
        );
        let x = lines[divider]
            .chars()
            .position(|symbol| symbol == '─')
            .unwrap();
        let cell = {
            let (buffer, _) = at_rest(Rect::new(0, 0, 120, rows), |canvas| {
                module.render(&context, &model, canvas.area(), canvas)
            });
            buffer[(u16::try_from(x).unwrap(), u16::try_from(divider).unwrap())].clone()
        };
        assert_eq!(Some(cell.fg), context.theme.border_style().fg, "gray");
        let short = draw(rows - 1);
        let (first, second) = (headline(&short, "GPU 0"), headline(&short, "GPU 1"));
        assert_eq!(second, first + usize::from(OVERVIEW_GPU_ROWS), "no line");
    }

    /// While the driver holds the GPU's clocks down, the line read at a
    /// glance says so right after the temperature (D-146): heat in the
    /// danger color, a power cap in the warning color, both bold. Idle and
    /// set clocks, no reason, or a GPU that reports none add nothing.
    #[test]
    fn a_headline_says_when_the_gpu_is_slowed_down() {
        let context = display_context();
        let theme = &context.theme;
        let mut card = gpu_view().cards.remove(0);
        let bits = |bits: u64| crate::test_fixtures::exact(bits, CanonicalUnit::Count);
        let notice = |card: &GpuCard| -> Option<(String, Style)> {
            overview_headline(card, &context)
                .spans
                .iter()
                .find(|span| span.content.contains('▼'))
                .map(|span| (span.content.to_string(), span.style))
        };
        card.throttle_reasons = bits(0x20 | 0x1);
        let (words, style) = notice(&card).unwrap();
        assert_eq!(words, " ▼ thermal slowdown");
        assert_eq!(style.fg, Some(theme.danger));
        assert!(style.add_modifier.contains(Modifier::BOLD));
        let headline = text(&overview_headline(&card, &context));
        assert!(headline.contains("°C ▼ thermal slowdown │ "), "{headline}");
        assert!(
            text(&card_headline(&card, &context)).contains("▼ thermal slowdown"),
            "the GPU view's cards say it too"
        );
        card.throttle_reasons = bits(0x4);
        let (words, style) = notice(&card).unwrap();
        assert_eq!(words, " ▼ power cap");
        assert_eq!(style.fg, Some(theme.warning));
        card.throttle_reasons = bits(0x4 | 0x40);
        assert_eq!(
            notice(&card).unwrap().0,
            " ▼ power cap, hardware thermal slowdown"
        );
        for quiet in [
            bits(0),
            bits(0x1 | 0x2),
            missing(CanonicalUnit::Count, CellState::Unsupported),
        ] {
            card.throttle_reasons = quiet;
            assert!(notice(&card).is_none());
        }
    }

    /// A value that failed to read is still shown with its state: only what
    /// the GPU never reports is left out.
    #[test]
    fn headlines_keep_a_limit_that_failed_to_read() {
        let context = display_context();
        let mut card = gpu_view().cards.remove(0);
        card.power_limit = missing(CanonicalUnit::Watts, CellState::ReadFailed);
        let headline = text(&overview_headline(&card, &context));
        assert!(headline.contains("120 W / "), "{headline}");
    }
}
