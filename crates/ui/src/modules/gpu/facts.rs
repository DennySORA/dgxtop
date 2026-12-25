//! What the GPU view asks of a card's values (D-47 to D-50): whether the
//! device reports one, its exact count, the throttle reasons in words and
//! colors, and the driver's attributes. A value the device does not report
//! is left out, so no row lists one; the card's note names it once.

use dgxtop_core::gpu_state::{
    ThrottleSeverity, slowing_reasons, throttle_reasons, throttle_severity,
};
use dgxtop_core::metric::ScalarView;
use dgxtop_core::view::{GpuCard, GpuDetails, MetricCell};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::format::clean;
use crate::registry::DisplayContext;

/// Whether the GPU view lists `cell`: not when the device does not support
/// it or reports nothing for it, which the card's notes explain.
pub(super) use crate::modules::common::reported;

/// Whether `cell` holds a value to show.
pub(super) use crate::modules::common::has_value;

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
pub(super) fn slowdown_spans(card: &GpuCard, context: &DisplayContext) -> Vec<Span<'static>> {
    let slowing = slowing(card);
    if slowing == 0 {
        return Vec::new();
    }
    vec![Span::styled(
        format!(" {SLOWED} {}", throttle_text(slowing)),
        throttle_style(slowing, context).add_modifier(Modifier::BOLD),
    )]
}

/// Leads a slowdown on a line read at a glance.
const SLOWED: &str = "▼";

/// The color of the card's throttle reasons: that of the worst one that
/// slows work down, else the text's.
pub(super) fn throttle_color(card: &GpuCard, context: &DisplayContext) -> Style {
    throttle_style(slowing(card), context)
}

/// The color of the worst reason set in `bits`: a slowdown from heat or a
/// hardware signal is critical, a limit a warning, idle and set clocks
/// normal.
fn throttle_style(bits: u64, context: &DisplayContext) -> Style {
    let theme = &context.theme;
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
    use crate::test_fixtures::{missing, ok};
    use dgxtop_core::metric::CanonicalUnit;
    use dgxtop_core::view::CellState;

    #[test]
    fn unsupported_and_unreported_values_are_left_out() {
        assert!(!reported(&missing(
            CanonicalUnit::Count,
            CellState::Unsupported
        )));
        assert!(!reported(&missing(
            CanonicalUnit::Count,
            CellState::Unavailable
        )));
        // A value that is late or unreadable says so.
        assert!(reported(&missing(CanonicalUnit::Count, CellState::Warmup)));
        assert!(reported(&missing(
            CanonicalUnit::Count,
            CellState::PermissionDenied
        )));
        assert!(reported(&ok(1.0, CanonicalUnit::Count)));
        assert!(!has_value(&missing(
            CanonicalUnit::Count,
            CellState::Warmup
        )));
        assert_eq!(exact_count(&ok(1.0, CanonicalUnit::Count)), None);
    }
}
