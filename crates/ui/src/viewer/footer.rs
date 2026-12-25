//! The footer: the keys that work everywhere, what is being typed into the
//! filter, and how often readings are taken.

use dgxtop_core::view::ViewModel;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::header::interval_text;
use crate::format::{display_width, truncate_to_width};
use crate::scene::Canvas;
use crate::state::{FilterText, Mode, UiState};
use crate::theme::ThemePalette;
use crate::widgets::Caps;

/// Columns kept beside the filter's text for the keys.
const KEYS_ROOM: usize = 60;

/// The keys that mean something now; `model` is there once readings are.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (ui, model): (&UiState, Option<&ViewModel>),
    theme: &ThemePalette,
) {
    let mut caps = Caps::new(canvas, row, theme);
    match ui.mode {
        Mode::Normal => {
            caps.cap("q", "quit");
            caps.cap("0", "live");
            caps.cap("Tab", "view");
            caps.cap("+/-", "interval");
            if let Some(model) = model {
                caps.text(&format!(" {}", interval_text(model)), theme.text_style());
            }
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
