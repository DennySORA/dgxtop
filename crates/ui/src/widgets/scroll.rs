//! A list longer than its place: the part of it that shows, and a bar that
//! says where that lies.

use ratatui::layout::Rect;

use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// Which rows of a list are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Window {
    pub first: usize,
    pub shown: usize,
    /// All the rows there are.
    pub count: usize,
}

impl Window {
    /// The `room` rows around the selected one, `at`, which stays in the
    /// middle but at both ends of the list.
    pub(crate) fn around(at: Option<usize>, count: usize, room: usize) -> Self {
        let first = at.map_or(0, |at| at.saturating_sub(room / 2));
        Self {
            first: first.min(count.saturating_sub(room)),
            shown: count.min(room),
            count,
        }
    }
}

/// Where `window` lies in a list longer than it, on the right border of
/// `body`.
pub(crate) fn draw_scrollbar(
    canvas: &mut Canvas<'_>,
    body: Rect,
    window: Window,
    theme: &ThemePalette,
) {
    if body.is_empty() || window.count <= window.shown {
        return;
    }
    let height = usize::from(body.height);
    let start = window.first * height / window.count;
    let length = (window.shown * height / window.count).max(1);
    for (index, y) in (body.top()..body.bottom()).enumerate() {
        let (symbol, style) = if (start..start + length).contains(&index) {
            ("┃", theme.title_style())
        } else {
            ("│", theme.muted_style())
        };
        canvas
            .buffer_mut()
            .set_string(body.right() - 1, y, symbol, style);
    }
}
