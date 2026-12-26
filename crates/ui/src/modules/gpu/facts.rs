//! What the GPU view asks of a card's values (D-47 to D-50): an exact count,
//! the throttle reasons in words and colors, and the driver's attributes.

use dgxtop_core::gpu_state::{brakes, throttle_reasons};
use dgxtop_core::view::{GpuCard, GpuDetails, MetricCell};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::format::clean;
use crate::theme::ThemePalette;

/// A current whole number (the throttle bits).
pub(super) fn exact_count(cell: &MetricCell) -> Option<u64> {
    cell.value.filter(|_| cell.state.has_value())?.whole()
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

/// What of heat and hardware signals slows `card` down now (D-146, D-176);
/// 0 when nothing does, or the GPU tells no reasons.
fn brakes_on(card: &GpuCard) -> u64 {
    exact_count(&card.throttle_reasons).map_or(0, brakes)
}

/// `▼ thermal slowdown`: what slows the GPU down right now, for the lines
/// read at a glance. Its usual limits are not told there.
pub(super) fn slowdown_spans(card: &GpuCard, theme: &ThemePalette) -> Vec<Span<'static>> {
    let reasons = brakes_on(card);
    if reasons == 0 {
        return Vec::new();
    }
    let style = theme.danger_style().add_modifier(Modifier::BOLD);
    vec![Span::styled(
        format!(" {SLOWED} {}", throttle_text(reasons)),
        style,
    )]
}

/// Leads a slowdown on a line read at a glance.
const SLOWED: &str = "▼";

/// The style of the card's throttle reasons: a usual limit is no trouble.
pub(super) fn throttle_style(card: &GpuCard, theme: &ThemePalette) -> Style {
    if brakes_on(card) == 0 {
        theme.text_style()
    } else {
        theme.danger_style()
    }
}

/// An attribute of the card's driver metadata or its details, by key
/// (`dgxtop_core::entity::attributes`).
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
    use dgxtop_core::metric::Unit;
    use dgxtop_core::view::CellState;

    #[test]
    fn only_a_count_read_exactly_is_one() {
        assert_eq!(exact_count(&exact(8, Unit::Count)), Some(8));
        assert_eq!(exact_count(&ok(1.0, Unit::Count)), None);
        let late = missing(Unit::Count, CellState::Warmup);
        assert_eq!(exact_count(&late), None);
    }
}
