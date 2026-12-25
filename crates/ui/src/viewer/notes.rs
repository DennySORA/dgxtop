//! What stands where a view cannot: before the first readings, on a screen
//! too small for any view, and in place of a panel that failed.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};

use super::header::draw_brand;
use super::layout::{MIN_COLUMNS, MIN_ROWS};
use super::messages::wrap_words;
use super::ui_state::UiState;
use crate::format::clean;
use crate::scene::{Canvas, Sky};
use crate::theme::ThemePalette;

/// Before the first readings: the brand and the sky.
pub(super) fn draw_waiting(canvas: &mut Canvas<'_>, area: Rect, theme: &ThemePalette) {
    draw_brand(canvas, area, theme.muted_style(), theme);
    canvas.sky(Sky {
        area: Rect::new(area.x, area.y + 1, area.width, area.height - 1),
        reach: area.height / 2,
        load: 0.35,
        ground: theme.ground,
        hues: theme.brand,
        meteors: false,
    });
    let text = "reading the sensors…";
    canvas.buffer_mut().set_stringn(
        area.x + 1,
        area.y + 2,
        text,
        usize::from(area.width.saturating_sub(1)),
        theme.label_style(),
    );
}

/// Below the smallest size: what is needed, and the keys that still work.
pub(super) fn draw_too_small(
    canvas: &mut Canvas<'_>,
    area: Rect,
    ui: &UiState,
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let keys = if ui.is_confirming() {
        "q quit · y send · n cancel"
    } else {
        "q quit"
    };
    let width = usize::from(area.width);
    let bottom = area.bottom() - 1;
    let buffer = canvas.buffer_mut();
    buffer.set_stringn(area.x, bottom, keys, width, theme.title_style());
    let message = format!("terminal too small (need {MIN_COLUMNS}x{MIN_ROWS})");
    let style = Style::new().fg(theme.warning);
    for (y, line) in (area.y..bottom).zip(wrap_words(&message, width)) {
        buffer.set_stringn(area.x, y, line, width, style);
    }
}

/// Replaces a panicked module's area, named by its manifest title (the
/// module could not draw its own); other modules are unaffected.
pub(super) fn draw_module_error(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    message: &str,
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.danger))
        .title(Span::styled(
            format!(" module error · {} ", clean(title)),
            Style::new().fg(theme.danger).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    canvas.render_widget(block, area);
    let text = format!(
        "module error: {} failed while rendering ({}); other modules keep updating",
        clean(title),
        clean(message)
    );
    draw_note(canvas, inner, &text, Style::new().fg(theme.danger));
}

/// A sentence where a panel does not fit.
pub(super) fn draw_note(canvas: &mut Canvas<'_>, area: Rect, text: &str, style: Style) {
    if area.is_empty() {
        return;
    }
    let line = Line::from(Span::styled(text.to_owned(), style));
    canvas.render_widget(Paragraph::new(line).wrap(Wrap { trim: true }), area);
}
