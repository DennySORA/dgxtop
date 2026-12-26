//! Stall pressure (D-135): the share of the last 10 s, 60 s and 300 s in
//! which tasks waited for a resource, each average in its level color, green
//! up to 1 %. It is time lost waiting, not how full the resource is.

use dgxtop_core::view::{MetricCell, PressureView};
use ratatui::text::{Line, Span};

use super::figures::{gap, named, separator};
use crate::format::value_text;
use crate::theme::ThemePalette;

/// What the three averages span, written after them.
pub(super) const SPANS: &str = "(10s 1m 5m)";
/// The lowest average written above `0.0%`.
const SHOWN_PERCENT: f64 = 0.05;

/// `pressure` while its line has something to say (D-143): an average that
/// reads above `0.0%`, or one that is not read as it should be and says why.
/// The five-minute average falls slowly, so a line stays for minutes after
/// the last stall.
pub(super) fn telling(pressure: Option<&PressureView>) -> Option<&PressureView> {
    let tells = |cell: &MetricCell| {
        cell.value_f64()
            .is_none_or(|percent| percent >= SHOWN_PERCENT)
    };
    pressure.filter(|pressure| {
        let full = pressure.full.iter().flatten();
        pressure.some.iter().chain(full).any(tells)
    })
}

/// `pressure some 2.4% 0.9% 0.2% │ full 0.8% 0.3% 0.1%  (10s 1m 5m)`; the
/// CPU has no `full`.
pub(super) fn line(pressure: &PressureView, theme: &ThemePalette) -> Line<'static> {
    let mut line = short_line(pressure, theme);
    line.push_span(gap(theme));
    line.push_span(Span::styled(SPANS, theme.muted_style()));
    line
}

/// [`line()`] without what its averages span, where there is no room for it.
pub(super) fn short_line(pressure: &PressureView, theme: &ThemePalette) -> Line<'static> {
    let mut spans = vec![named("pressure", theme), named("some", theme)];
    spans.extend(averages(&pressure.some, theme));
    if let Some(full) = &pressure.full {
        spans.extend([separator(theme), named("full", theme)]);
        spans.extend(averages(full, theme));
    }
    Line::from(spans)
}

/// `2.4% 0.9% 0.2%`, the shortest span first.
pub(super) fn averages(cells: &[MetricCell; 3], theme: &ThemePalette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for cell in cells {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(value_text(cell), theme.pressure_style(cell)));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::pressure_view;
    use dgxtop_core::metric::Unit;
    use dgxtop_core::view::CellState;

    /// A pressure has a line while one of its averages reads above `0.0%`
    /// or is not read as it should be (D-143); all at nothing, or a kernel
    /// without PSI, has none.
    #[test]
    fn a_pressure_tells_something_above_nothing_or_unread() {
        let tells = |pressure: &PressureView| telling(Some(pressure)).is_some();
        assert!(telling(None).is_none());
        assert!(!tells(&pressure_view([0.0; 3], Some([0.0; 3]))));
        assert!(!tells(&pressure_view([0.04, 0.0, 0.0], None)), "reads 0.0%");
        assert!(tells(&pressure_view([0.0, 0.0, 0.05], None)));
        assert!(tells(&pressure_view([0.0; 3], Some([0.0, 0.3, 0.0]))));
        let mut unread = pressure_view([0.0; 3], None);
        unread.some[1] = MetricCell::missing(Unit::Percent, CellState::ReadFailed);
        assert!(tells(&unread), "a failed read says so");
    }
}
