//! The last row: the keys that work everywhere, or what is being typed into
//! the filter, and the line for messages at its right end.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::message;
use crate::format::{display_width, format_interval_ms, truncate_to_width};
use crate::modules::Show;
use crate::scene::Canvas;
use crate::state::{FilterText, Mode, UiState};
use crate::theme::ThemePalette;
use crate::views::Tab;
use crate::widgets::Caps;

/// Columns kept beside the filter's text for the keys.
const KEYS_ROOM: usize = 60;

/// Draws the last row of a view, or of the `live` view.
pub(super) fn draw(canvas: &mut Canvas<'_>, row: Rect, live: bool, show: &Show<'_>) {
    let left = message::draw(canvas, row, show);
    if live {
        draw_live_keys(&mut Caps::new(canvas, left, show.theme), show.ui);
    } else {
        draw_keys(canvas, left, show.ui, show.theme);
    }
}

/// Where the screen has no room for the panels, there is none to go back to.
fn draw_live_keys(caps: &mut Caps<'_, '_>, ui: &UiState) {
    if ui.asked.live {
        caps.cap("0", "back");
    }
    caps.cap(&format!("1–{}", Tab::ALL.len()), "views");
    caps.cap("q", "quit");
}

/// The keys that mean something now.
pub(super) fn draw_keys(canvas: &mut Canvas<'_>, row: Rect, ui: &UiState, theme: &ThemePalette) {
    let mut caps = Caps::new(canvas, row, theme);
    match ui.mode {
        Mode::Normal => {
            caps.cap("q", "quit");
            caps.cap("0", "live");
            caps.cap("Tab", "view");
            let interval = format_interval_ms(ui.settings.interval_ms);
            caps.cap_of("+/-", "interval", &format!(" {interval}"));
        }
        Mode::Filter => {
            let room = usize::from(row.width).saturating_sub(KEYS_ROOM).max(8);
            let badge = Style::new()
                .fg(theme.ground.into())
                .bg(theme.warning)
                .add_modifier(Modifier::BOLD);
            caps.gap();
            caps.text(" FILTER name or PID ", badge);
            caps.text(
                &format!(" /{}", typed(ui.filter(), room)),
                theme.text_style(),
            );
            caps.cap("Enter", "keep");
            caps.cap("Esc", "clear");
        }
        Mode::Asking(_) => {
            caps.cap("q", "quit");
            caps.cap("y/Enter", "confirm");
            caps.cap("n/Esc", "cancel");
        }
    }
}

/// The filter's text with a bar at the cursor, cut so the cursor stays in
/// sight.
fn typed(filter: &FilterText, room: usize) -> String {
    let (before, after) = filter.halves();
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
