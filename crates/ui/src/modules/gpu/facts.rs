//! What the GPU view asks of a card's values (D-47 to D-50): an exact count,
//! the throttle reasons in words and colors, and the driver's attributes.

use dgxtop_core::gpu_state::{
    ThrottleSeverity, slowing_reasons, throttle_reasons, throttle_severity,
};
use dgxtop_core::metric::ScalarView;
use dgxtop_core::view::{GpuCard, GpuDetails, MetricCell};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::format::clean;
use crate::theme::ThemePalette;

/// An exact count's value (the throttle bits).
pub(super) fn exact_count(cell: &MetricCell) -> Option<u64> {
    if !cell.state.has_value() {
        return None;
    }
    match cell.value?.view() {
        ScalarView::U64(count) => Some(count),
        ScalarView::F64(_) => None,
    }
}

/// The reasons set in `bits`, `none` without one.
pub(super) fn throttle_text(bits: u64) -> String {
    let reasons: Vec<&str> = throttle_reasons(bits).map(|reason| reason.label).collect();
    if reasons.is_empty() {
        "none".to_owned()
    } else {
        reasons.join(", ")
    }
}

/// The reasons that slow the work on `card` down right now (D-146); 0 when
/// nothing does, or the GPU reports none.
fn slowing(card: &GpuCard) -> u64 {
    let busy = card.utilization.value_f64();
    exact_count(&card.throttle_reasons).map_or(0, |bits| slowing_reasons(bits, busy))
}

/// `▼ thermal slowdown`: what holds the GPU below its clocks right now,
/// bold in the color of the worst reason (D-146), for the lines read at a
/// glance.
pub(super) fn slowdown_spans(card: &GpuCard, theme: &ThemePalette) -> Vec<Span<'static>> {
    let slowing = slowing(card);
    if slowing == 0 {
        return Vec::new();
    }
    vec![Span::styled(
        format!(" {SLOWED} {}", throttle_text(slowing)),
        throttle_style(slowing, theme).add_modifier(Modifier::BOLD),
    )]
}

/// Leads a slowdown on a line read at a glance.
const SLOWED: &str = "▼";

/// The color of the card's throttle reasons: that of the worst one that
/// slows work down, else the text's.
pub(super) fn throttle_color(card: &GpuCard, theme: &ThemePalette) -> Style {
    throttle_style(slowing(card), theme)
}

/// The color of the worst reason set in `bits`: a slowdown from heat or a
/// hardware signal is critical, a limit a warning, idle and set clocks
/// normal.
fn throttle_style(bits: u64, theme: &ThemePalette) -> Style {
    match throttle_severity(bits) {
        Some(ThrottleSeverity::Alert) => Style::new().fg(theme.danger),
        Some(ThrottleSeverity::Notice) => Style::new().fg(theme.warning),
        Some(ThrottleSeverity::Benign) | None => theme.text_style(),
    }
}

/// An attribute of the card's driver metadata or its details, by key
/// (`dgxtop_core::naming::attributes`).
pub(super) fn attribute(card: &GpuCard, key: &str) -> Option<String> {
    let details = card
        .details
        .as_deref()
        .map_or(&[][..], |details: &GpuDetails| {
            details.attributes.as_slice()
        });
    card.metadata
        .iter()
        .chain(details)
        .find(|(name, _)| name == key)
        .map(|(_, value)| clean(value))
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{exact, missing, ok};
    use dgxtop_core::metric::CanonicalUnit;
    use dgxtop_core::view::CellState;

    #[test]
    fn only_a_count_read_exactly_is_one() {
        assert_eq!(exact_count(&exact(8, CanonicalUnit::Count)), Some(8));
        assert_eq!(exact_count(&ok(1.0, CanonicalUnit::Count)), None);
        let late = missing(CanonicalUnit::Count, CellState::Warmup);
        assert_eq!(exact_count(&late), None);
    }
}
