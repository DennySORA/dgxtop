//! The GPUs. On the Overview they share one panel: each has a headline, its
//! utilization with a chart under the bar, and its memory (D-38, D-43), in
//! as many rows as there are for each. The GPU view shows one of them: four
//! live bars over all it reports, in blocks laid out in columns (D-50,
//! [`view`]).

mod blocks;
mod columns;
mod facts;
mod readings;
mod view;

use dgxtop_core::view::{GpuCard, GpuView, ViewModel};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use self::facts::{reported, slowdown_spans};
use self::readings::{OVERVIEW_READINGS, overview_readings, render_bar};
use super::Show;
use super::common::{
    NO_DATA_ROWS, RowCursor, cell_spans, draw_line, fan_speed_spans, message, no_data, panel,
    power_icon, separator, split_columns, temperature_spans,
};
use crate::format::{CellDetail, clean, display_width, value_text};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::widgets::{Gauge, draw_divider};

/// The most rows a GPU takes on the Overview: its headline, its two bars and
/// the chart under the first.
const MOST_ROWS: u16 = 5;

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

/// How the GPUs share the rows of the Overview's panel: each has as many as
/// the others, and once they are whole a line stands between two (D-66).
#[derive(Debug, Clone, Copy)]
struct Shares {
    gpus: u16,
    each: u16,
    divided: bool,
}

impl Shares {
    fn of(gpu: &GpuView, rows: u16) -> Self {
        let gpus = saturate_u16(gpu.cards.len()).max(1);
        Self {
            gpus,
            each: (rows / gpus).min(MOST_ROWS),
            divided: rows >= gpus.saturating_mul(MOST_ROWS + 1) - 1,
        }
    }

    const fn rows(self) -> u16 {
        let lines = if self.divided { self.gpus - 1 } else { 0 };
        self.gpus.saturating_mul(self.each).saturating_add(lines)
    }
}

/// The rows the panel of the Overview makes use of, out of `room`.
pub(crate) fn rows(show: &Show<'_>, room: u16) -> u16 {
    let gpu = show.model.modules.gpu.as_deref();
    let Some(gpu) = gpu.filter(|gpu| !gpu.cards.is_empty()) else {
        return NO_DATA_ROWS;
    };
    let around = 2 + u16::from(gpu.unavailable_reason.is_some());
    around + Shares::of(gpu, room.saturating_sub(around)).rows()
}

/// The GPUs, or a panel that says why there are none.
fn cards<'a>(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'a>) -> Option<&'a GpuView> {
    let nothing = match show.model.modules.gpu.as_deref() {
        Some(gpu) if !gpu.cards.is_empty() => return Some(gpu),
        Some(gpu) => gpu.unavailable_reason.as_deref().map_or_else(
            || "no GPUs reported".to_owned(),
            |reason| format!("GPU unavailable: {}", clean(reason)),
        ),
        None => no_data("gpu"),
    };
    let inner = panel(canvas, area, "GPU", show.theme);
    message(canvas, inner, &nothing, show.theme.muted_style());
    None
}

/// One GPU, as the GPU view shows it ([`view`]).
pub(crate) fn draw_view(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let Some(gpu) = cards(canvas, area, show) else {
        return;
    };
    let picked = show.ui.gpu.as_ref();
    let picked = picked.and_then(|id| gpu.cards.iter().find(|card| card.entity_id == *id));
    if let Some(shown) = picked.or_else(|| gpu.cards.first()) {
        view::render_gpu_view(canvas, area, (gpu, shown), show);
    }
}

/// The Overview's panel (module docs).
pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let Some(gpu) = cards(canvas, area, show) else {
        return;
    };
    let theme = show.theme;
    let count = gpu.cards.len();
    let inner = panel(canvas, area, &format!("GPUs  {count}x"), theme);
    let mut rows = RowCursor::new(inner);
    // Some GPUs could not be read.
    if let Some(reason) = gpu.unavailable_reason.as_deref()
        && let Some(row) = rows.next_row()
    {
        let text = format!("partial: {}", clean(reason));
        let line = Line::from(Span::styled(text, theme.label_style()));
        draw_line(canvas.buffer_mut(), row, &line);
    }
    let shares = Shares::of(gpu, rows.remaining());
    // More GPUs than rows: the last row counts the ones without.
    let shown = if shares.each == 0 {
        usize::from(rows.remaining()).saturating_sub(1)
    } else {
        count
    };
    let widths = ReadingWidths::of(gpu);
    for (index, card) in gpu.cards.iter().take(shown).enumerate() {
        if index > 0
            && shares.divided
            && let Some(row) = rows.next_row()
        {
            draw_divider(canvas, row, &[], theme);
        }
        let Some(block) = rows.take(shares.each.max(1)) else {
            break;
        };
        draw_gpu(canvas, block, card, widths, theme);
        canvas.hit(block, Hit::Gpu(card.entity_id.clone()));
    }
    if shown < count
        && let Some(row) = rows.next_row()
    {
        let text = format!("+{} more GPUs", count - shown);
        let line = Line::from(Span::styled(text, theme.muted_style()));
        draw_line(canvas.buffer_mut(), row, &line);
    }
}

/// One GPU in the rows of `area`: the headline, then its bars, beside each
/// other where only one row is left for both, then the chart (D-43). The
/// memory bar has none.
fn draw_gpu(
    canvas: &mut Canvas<'_>,
    area: Rect,
    card: &GpuCard,
    widths: ReadingWidths,
    theme: &ThemePalette,
) {
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        draw_line(canvas.buffer_mut(), row, &headline(card, theme));
    }
    let [utilization, memory] = overview_readings(card);
    let [of_utilization, of_memory] = widths.kinds;
    if rows.remaining() == 1 {
        let Some(row) = rows.next_row() else { return };
        let (left, right) = split_columns(row, row.width / 2);
        let beside = [
            (left, utilization, of_utilization),
            (right, memory, of_memory),
        ];
        for (half, reading, width) in beside {
            render_bar(canvas, half, &reading, (width, width), theme);
        }
        return;
    }
    let bar = rows.take(rows.remaining().saturating_sub(1));
    if let Some(bar) = bar.filter(|bar| !bar.is_empty()) {
        let width = (of_utilization, widths.column);
        render_bar(canvas, bar, &utilization, width, theme);
    }
    if let Some(bar) = rows.next_row() {
        render_bar(canvas, bar, &memory, (of_memory, widths.column), theme);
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
fn headline(card: &GpuCard, theme: &ThemePalette) -> Line<'static> {
    let mut spans = Vec::from(identity_spans(card, theme));
    spans.push(separator(theme));
    spans.extend(temperature_spans(
        &card.temperature,
        CellDetail::Glance,
        theme,
    ));
    spans.extend(slowdown_spans(card, theme));
    spans.push(separator(theme));
    spans.push(power_icon(theme));
    spans.extend(power_spans(card, theme));
    if let Some(clock) = card.clocks.first() {
        spans.push(separator(theme));
        spans.extend(cell_spans(&clock.cell, CellDetail::Glance, theme));
    }
    spans.extend(fan_spans(card, theme));
    Line::from(spans)
}

/// `120 W / 250 W`; the draw alone when the GPU reports no limit.
fn power_spans(card: &GpuCard, theme: &ThemePalette) -> Vec<Span<'static>> {
    let mut spans = cell_spans(&card.power_draw, CellDetail::Glance, theme);
    if reported(&card.power_limit) {
        spans.push(Span::styled(" / ", theme.muted_style()));
        spans.extend(cell_spans(&card.power_limit, CellDetail::Glance, theme));
    }
    spans
}

/// ` │ fan 45%`; nothing when the GPU reports no fan.
fn fan_spans(card: &GpuCard, theme: &ThemePalette) -> Vec<Span<'static>> {
    if !reported(&card.fan) {
        return Vec::new();
    }
    let mut spans = vec![separator(theme), Span::styled("fan ", theme.label_style())];
    spans.extend(fan_speed_spans(&card.fan, CellDetail::Glance, theme));
    spans
}

/// A card's label in its GPU's color (D-123), bold like a title.
fn gpu_label_style(card: &GpuCard, theme: &ThemePalette) -> Style {
    theme.gpu_style(&card.label, theme.title_style())
}

/// `GPU 0 │ NVIDIA GeForce RTX 5080` all in the GPU's color (D-123,
/// D-125): the label bold, the bar and the model beside it plain. The bars
/// after it stay gray (D-66).
fn identity_spans(card: &GpuCard, theme: &ThemePalette) -> [Span<'static>; 3] {
    let model = theme.gpu_style(&card.label, theme.text_style());
    [
        Span::styled(clean(&card.label), gpu_label_style(card, theme)),
        separator(theme).style(model),
        Span::styled(clean(&card.name), model),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, gpu_view, missing, ok, text_of};
    use dgxtop_core::metric::CanonicalUnit;
    use dgxtop_core::view::CellState;
    use ratatui::style::Modifier;

    /// A headline names the GPU in its own color (D-123): the label bold,
    /// the bar and the model beside it too (D-125), the bars after them
    /// gray; and writes the temperature in the level color of its share of
    /// 100 °C (D-104).
    #[test]
    fn a_headline_colors_the_gpu_and_the_temperature() {
        let theme = ThemePalette::dark();
        let cards = gpu_view().cards;
        for (number, card) in (0..).zip(&cards) {
            let headline = headline(card, theme);
            let color = Some(theme.gpu_color(number));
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
            assert_eq!(next.style, theme.muted_style());
        }
        let headline = headline(&cards[0], theme);
        let mut spans = headline.spans.iter();
        let temperature = spans.find(|span| span.content == "71°C").unwrap();
        let color = crate::test_fixtures::temperature_color(71.0);
        assert_eq!(temperature.style.fg, Some(color));
    }

    /// A GB10 reports neither a power limit nor a fan: the headline leaves
    /// both out instead of naming their state.
    #[test]
    fn a_headline_leaves_out_what_the_gpu_does_not_report() {
        let theme = ThemePalette::dark();
        let mut card = gpu_view().cards.remove(1);
        card.power_limit = missing(CanonicalUnit::Watts, CellState::Unsupported);
        card.fan = missing(CanonicalUnit::Percent, CellState::Unavailable);
        let headline = text_of(&headline(&card, theme));
        assert!(headline.contains("120 W"), "{headline}");
        for text in [" / ", "fan", "unsupported", "unavailable"] {
            assert!(!headline.contains(text), "{headline}");
        }
    }

    #[test]
    fn a_headline_shows_a_reported_limit_and_fan() {
        let theme = ThemePalette::dark();
        let mut card = gpu_view().cards.remove(0);
        // The fan speed in its level color, green up to 50 % (D-126).
        for (speed, color) in [(45.0, theme.success), (75.0, theme.warning)] {
            card.fan = ok(speed, CanonicalUnit::Percent);
            let headline = headline(&card, theme);
            let line = text_of(&headline);
            assert!(line.contains("120 W / 250 W"), "{line}");
            assert!(line.contains(&format!("fan {speed:.0}")), "{line}");
            let mut spans = headline.spans.iter();
            let label = spans.position(|span| span.content == "fan ").unwrap();
            assert_eq!(headline.spans[label + 1].style.fg, Some(color), "{line}");
        }
    }

    /// The panel takes only rows it fills: the GPUs have the same number of
    /// them, and a gray line sets them apart once they are whole (D-66).
    #[test]
    fn the_gpus_share_the_rows_and_leave_none_empty() {
        let theme = ThemePalette::dark();
        let model = crate::test_fixtures::view_model(dgxtop_core::commands::ViewKind::Overview, 1);
        let ui = UiState::default();
        let show = Show {
            model: &model,
            ui: &ui,
            theme,
        };
        let taken = [40, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4].map(|room| rows(&show, room));
        assert_eq!(taken, [13, 13, 12, 10, 10, 8, 8, 6, 6, 4, 4]);
        for rows in [13, 12, 10, 8, 6, 4] {
            let screen = drawn(&model, &ui, (120, rows), draw);
            let text = screen.text();
            let [first, second] = ["GPU 0 │", "GPU 1 │"].map(|label| screen.row_of(label).unwrap());
            let line = screen.row(second - 1);
            let divided = line.trim_matches(['├', '┤', '─']).is_empty();
            assert_eq!(divided, rows == 13, "{text}");
            let line = u16::from(divided);
            assert_eq!(second - first, (rows - 2 - line) / 2 + line);
            let empty = |y: &u16| screen.row(*y).trim_matches(['│', ' ']).is_empty();
            assert_eq!((1..rows - 1).filter(empty).count(), 0, "{text}");
            assert_eq!(text.contains("90.0%"), rows > 4, "{text}");
            assert_eq!(text.contains("12.3 GiB / 80.0 GiB"), rows > 4, "{text}");
        }
        let line = drawn(&model, &ui, (120, 13), draw);
        assert_eq!(Some(line[(5, 6)].fg), theme.border_style().fg);
    }

    /// With more GPUs than rows the last row counts the ones left out.
    #[test]
    fn more_gpus_than_rows_are_counted() {
        let mut model =
            crate::test_fixtures::view_model(dgxtop_core::commands::ViewKind::Overview, 1);
        let gpu = std::sync::Arc::make_mut(model.modules.gpu.as_mut().unwrap());
        gpu.cards = std::iter::repeat_n(gpu.cards[0].clone(), 8).collect();
        let screen = drawn(&model, &UiState::default(), (120, 6), draw);
        assert_eq!(screen.text().matches("GPU 0 │").count(), 3);
        assert!(screen.row(4).contains("+5 more GPUs"), "{}", screen.text());
    }

    /// While the driver holds the GPU's clocks down, the line read at a
    /// glance says so right after the temperature (D-146): heat in the
    /// danger color, a power cap in the warning color, both bold. Idle and
    /// set clocks, no reason, or a GPU that reports none add nothing.
    #[test]
    fn a_headline_says_when_the_gpu_is_slowed_down() {
        let theme = ThemePalette::dark();
        let mut card = gpu_view().cards.remove(0);
        let bits = |bits: u64| crate::test_fixtures::exact(bits, CanonicalUnit::Count);
        let notice = |card: &GpuCard| -> Option<(String, Style)> {
            headline(card, theme)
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
        let headline = text_of(&headline(&card, theme));
        assert!(headline.contains("°C ▼ thermal slowdown │ "), "{headline}");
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
        let theme = ThemePalette::dark();
        let mut card = gpu_view().cards.remove(0);
        card.power_limit = missing(CanonicalUnit::Watts, CellState::ReadFailed);
        let headline = text_of(&headline(&card, theme));
        assert!(headline.contains("120 W / "), "{headline}");
    }
}
