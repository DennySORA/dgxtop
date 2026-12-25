//! Readings as the lines of a panel write them, and what sets them apart.

use dgxtop_core::view::MetricCell;
use ratatui::style::Style;
use ratatui::text::Span;

use crate::format::{CellDetail, describe_cell};
use crate::theme::ThemePalette;

/// What stands in a panel until its first readings.
pub(crate) const NOT_READ: &str = "no readings yet";

/// A reading in `style`, then what is to be told with it, for a line read at
/// a glance.
pub(crate) fn glance(cell: &MetricCell, style: Style, theme: &ThemePalette) -> Vec<Span<'static>> {
    told(cell, CellDetail::Glance, style, theme)
}

/// A reading in `style`, then as much about it as `detail` asks for.
pub(crate) fn told(
    cell: &MetricCell,
    detail: CellDetail,
    style: Style,
    theme: &ThemePalette,
) -> Vec<Span<'static>> {
    let text = describe_cell(cell, detail);
    let mut spans = vec![Span::styled(text.primary, style)];
    for annotation in text.annotations {
        spans.push(Span::styled(" · ", theme.muted_style()));
        spans.push(Span::styled(annotation, theme.label_style()));
    }
    spans
}

/// `name ` before what it names.
pub(crate) fn named(name: &str, theme: &ThemePalette) -> Span<'static> {
    Span::styled(format!("{name} "), theme.label_style())
}

/// `⚡` before a power.
pub(crate) fn power_icon(theme: &ThemePalette) -> Span<'static> {
    Span::styled("⚡", Style::new().fg(theme.warning))
}

/// Between items of one kind on a line.
pub(crate) fn gap(theme: &ThemePalette) -> Span<'static> {
    Span::styled("  ", theme.muted_style())
}

/// ` │ ` between the parts of a line that say different things (D-66).
pub(crate) fn separator(theme: &ThemePalette) -> Span<'static> {
    Span::styled(" │ ", theme.muted_style())
}
