//! One [`MetricCell`] in words: its value and unit, or why there is none.
//!
//! `68°C`, `68°C · fallback`, `stale · last 72°C 12s ago`: a cell without a
//! value shows its state and never `0` or a blank.

use dgxtop_core::view::{CellState, MetricCell};

use super::age::format_age;
use super::text::display_width;
use super::units::format_scalar;

/// Visual tone of a formatted cell; the text always carries the same meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellTone {
    Normal,
    Fallback,
    Missing,
    Stale,
}

/// Formatted cell: primary text plus ordered annotations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellText {
    pub primary: String,
    pub annotations: Vec<String>,
    pub tone: CellTone,
}

#[cfg(test)]
impl CellText {
    /// `primary · annotation · annotation`.
    fn joined(&self) -> String {
        let parts = std::iter::once(&self.primary).chain(&self.annotations);
        parts.map(String::as_str).collect::<Vec<_>>().join(" · ")
    }
}

/// Primary text only (value or state label), for narrow table cells.
#[must_use]
pub fn value_text(cell: &MetricCell) -> String {
    match (cell.state.has_value(), cell.value) {
        (true, Some(value)) => format_scalar(value, cell.unit),
        // A "healthy" state without a value is the model's mistake; it must
        // still never be drawn as zero.
        (true, None) => CellState::Unavailable.label().to_owned(),
        (false, _) => cell.state.label().to_owned(),
    }
}

/// [`value_text`], the state shortened to `width` columns.
#[must_use]
pub fn fitting_text(cell: &MetricCell, width: usize) -> String {
    if cell.value_f64().is_some() {
        value_text(cell)
    } else {
        state_label_for_width(cell.state, width).to_owned()
    }
}

/// The value of a cell and what is to be told with it: that a second choice
/// stands in for it, or the last value there was.
#[must_use]
pub fn describe_cell(cell: &MetricCell) -> CellText {
    let fallback = (cell.state == CellState::Degraded).then(|| cell.state.label().to_owned());
    let annotations = [fallback, last_good_annotation(cell)];
    CellText {
        primary: value_text(cell),
        annotations: annotations.into_iter().flatten().collect(),
        tone: cell_tone(cell),
    }
}

/// State label that fits `width` columns, falling back to a short form.
#[must_use]
pub fn state_label_for_width(state: CellState, width: usize) -> &'static str {
    let full = state.label();
    if display_width(full) <= width {
        return full;
    }
    match state {
        CellState::Unsupported => "unsupp.",
        CellState::ReadFailed => "read fail",
        CellState::PermissionDenied => "no perm",
        CellState::Warmup => "warmup",
        CellState::Unavailable => "unavail.",
        CellState::Ok | CellState::Degraded | CellState::Stale => full,
    }
}

/// Tone of a cell without formatting its text.
#[must_use]
pub const fn cell_tone(cell: &MetricCell) -> CellTone {
    match (cell.state, cell.value.is_some()) {
        (CellState::Ok, true) => CellTone::Normal,
        (CellState::Degraded, true) => CellTone::Fallback,
        (CellState::Stale, _) => CellTone::Stale,
        _ => CellTone::Missing,
    }
}

/// `last 72°C 12s ago` next to (never instead of) a missing current value.
fn last_good_annotation(cell: &MetricCell) -> Option<String> {
    let last = cell.last_good.filter(|_| !cell.state.has_value())?;
    Some(format!(
        "last {} {}",
        format_scalar(last.value, cell.unit),
        format_age(last.age_ms)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::metric::{Scalar, Unit};
    use dgxtop_core::view::LastGoodView;

    fn cell(value: f64, state: CellState) -> MetricCell {
        MetricCell {
            value: Scalar::real(value),
            ..MetricCell::missing(Unit::DegC, state)
        }
    }

    #[test]
    fn a_value_is_told_alone_also_when_it_is_zero() {
        assert_eq!(describe_cell(&cell(0.0, CellState::Ok)).joined(), "0°C");
    }

    #[test]
    fn missing_states_render_their_labels_never_zero() {
        for (state, label) in [
            (CellState::Unsupported, "unsupported"),
            (CellState::ReadFailed, "read failed"),
            (CellState::PermissionDenied, "permission denied"),
            (CellState::Warmup, "warming up"),
            (CellState::Unavailable, "unavailable"),
        ] {
            let cell = MetricCell::missing(Unit::Watts, state);
            let text = describe_cell(&cell);
            assert_eq!(text.joined(), label);
            assert_eq!(text.tone, CellTone::Missing);
            assert_eq!(value_text(&cell), label);
        }
    }

    #[test]
    fn ok_state_without_value_is_unavailable_not_zero() {
        let cell = MetricCell::missing(Unit::DegC, CellState::Ok);
        assert_eq!(value_text(&cell), "unavailable");
    }

    #[test]
    fn the_last_value_is_told_with_its_age_while_there_is_no_present_one() {
        let last_good = Some(LastGoodView {
            value: Scalar::Whole(72),
            age_ms: 10_000,
        });
        for (state, told) in [
            (CellState::Stale, "stale · last 72°C 10s ago"),
            (CellState::ReadFailed, "read failed · last 72°C 10s ago"),
        ] {
            let cell = MetricCell {
                last_good,
                ..MetricCell::missing(Unit::DegC, state)
            };
            assert_eq!(describe_cell(&cell).joined(), told);
        }
        let now = MetricCell {
            last_good,
            ..cell(70.0, CellState::Ok)
        };
        assert_eq!(describe_cell(&now).joined(), "70°C");
    }

    #[test]
    fn a_second_choice_says_so() {
        let text = describe_cell(&cell(50.0, CellState::Degraded));
        assert_eq!(text.joined(), "50°C · fallback");
        assert_eq!(text.tone, CellTone::Fallback);
    }
}
