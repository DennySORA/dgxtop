//! The footer: the keys that work everywhere, what is being typed into the
//! filter, and how often readings are taken.

use dgxtop_core::commands::ViewKind;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::ui_state::{ModeView, UiState};
use crate::controller::keymap::{self, ModeKind};
use crate::format::{display_width, truncate_to_width};
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::Caps;

/// The hint that closes the row, beside its present value.
const INTERVAL_HINT: &str = "interval";
/// Columns kept for the hints beside the filter's text.
const HINTS_ROOM: usize = 44;

pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    ui: &UiState,
    view: ViewKind,
    interval: Option<&str>,
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let mut hints = keymap::hints(mode_kind(&ui.mode), view);
    hints.sort_by_key(|(_, hint)| (*hint != "quit", *hint == INTERVAL_HINT));
    let mut caps = Caps::new(canvas, area, theme);
    for (index, (keys, hint)) in hints.into_iter().enumerate() {
        caps.cap(keys, hint);
        if hint == INTERVAL_HINT
            && let Some(interval) = interval
        {
            caps.text(&format!(" {interval}"), theme.text_style());
        }
        if index == 0
            && let ModeView::Filter { buffer, cursor } = &ui.mode
        {
            let room = usize::from(area.width).saturating_sub(HINTS_ROOM).max(8);
            let badge = Style::new()
                .fg(theme.ground.into())
                .bg(theme.warning)
                .add_modifier(Modifier::BOLD);
            caps.gap();
            caps.text(" FILTER name or PID ", badge);
            let typed = format!(" /{}", typed(buffer, *cursor, room));
            caps.text(&typed, theme.text_style());
        }
    }
}

pub(super) const fn mode_kind(mode: &ModeView) -> ModeKind {
    match mode {
        ModeView::Normal => ModeKind::Normal,
        ModeView::Filter { .. } => ModeKind::Filter,
        ModeView::Confirm { .. } | ModeView::ConfirmDelete { .. } => ModeKind::Confirm,
    }
}

/// The filter's text with a bar at the cursor, cut so the cursor stays in
/// sight.
fn typed(text: &str, cursor: usize, room: usize) -> String {
    let (before, after) = text.split_at_checked(cursor).unwrap_or((text, ""));
    let whole = format!("{before}▏{after}");
    if display_width(&whole) <= room {
        return whole;
    }
    let mut shown = format!("{before}▏");
    while display_width(&shown) + 1 > room && !shown.is_empty() {
        shown.remove(0);
    }
    truncate_to_width(&format!("…{shown}{after}"), room)
}
