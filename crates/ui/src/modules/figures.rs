//! Readings as the lines of a panel write them, and what sets them apart.

use dgxtop_core::view::MetricCell;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::format::describe_cell;
use crate::theme::ThemePalette;

/// What stands in a panel until its first readings.
pub(crate) const NOT_READ: &str = "no readings yet";

/// A reading in `style`, then what is to be told with it.
pub(crate) fn glance(cell: &MetricCell, style: Style, theme: &ThemePalette) -> Vec<Span<'static>> {
    let text = describe_cell(cell);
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

/// `■ ` before what has this color elsewhere.
pub(crate) fn swatch(color: Color) -> Span<'static> {
    Span::styled("■ ", Style::new().fg(color))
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

/// `lead`, then `items` with `between` two of them, on as few lines of
/// `width` columns as they fit: one that does not goes whole on a line of
/// its own under the first, so none is cut while there are rows.
pub(crate) fn flow(
    lead: Span<'static>,
    items: impl IntoIterator<Item: IntoIterator<Item = Span<'static>>>,
    between: &Span<'static>,
    width: u16,
) -> Vec<Line<'static>> {
    let indent = " ".repeat(lead.width());
    let mut lines = Vec::new();
    let mut line = Line::from(lead);
    for (index, item) in items.into_iter().enumerate() {
        let item = Line::from_iter(item);
        let fits = line.width() + between.width() + item.width() <= usize::from(width);
        if index > 0 && fits {
            line.push_span(between.clone());
        } else if index > 0 {
            lines.push(std::mem::replace(&mut line, Line::raw(indent.clone())));
        }
        line.extend(item);
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::texts_of;

    /// Items follow their lead on one line while they fit; one that does not
    /// goes under the first item, whole, and one too long for any line stays
    /// on the lead's.
    #[test]
    fn items_wrap_whole_under_the_first() {
        let theme = ThemePalette::dark();
        let lines = |width: u16| -> Vec<String> {
            let items = ["2.0 GiB / 8.0 GiB", "in 0 B/s", "out 0 B/s"];
            let items = items.map(|item| [Span::raw(item)]);
            texts_of(&flow(Span::raw("swap  "), items, &separator(theme), width))
        };
        let whole = "swap  2.0 GiB / 8.0 GiB │ in 0 B/s │ out 0 B/s";
        assert_eq!(lines(80), [whole]);
        assert_eq!(lines(46), [whole]);
        assert_eq!(
            lines(45),
            ["swap  2.0 GiB / 8.0 GiB │ in 0 B/s", "      out 0 B/s"]
        );
        assert_eq!(
            lines(10),
            [
                "swap  2.0 GiB / 8.0 GiB",
                "      in 0 B/s",
                "      out 0 B/s"
            ]
        );
    }
}
