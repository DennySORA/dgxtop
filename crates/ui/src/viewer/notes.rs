//! What stands where a view cannot: before the first readings, on a screen
//! too small for any view, and in place of a panel that failed.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use super::SMALLEST;
use super::header::draw_brand;
use crate::format::wrap_words;
use crate::scene::{Canvas, Meteors, Sky};
use crate::state::{Mode, UiState};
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
        meteors: Meteors::Never,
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
    let keys = if matches!(ui.mode, Mode::Asking(_)) {
        "q quit · y send · n cancel"
    } else {
        "q quit"
    };
    let width = usize::from(area.width);
    let bottom = area.bottom() - 1;
    let buffer = canvas.buffer_mut();
    buffer.set_stringn(area.x, bottom, keys, width, theme.title_style());
    let (columns, rows) = SMALLEST;
    let message = format!("terminal too small (need {columns}x{rows})");
    let style = Style::new().fg(theme.warning);
    for (y, line) in (area.y..bottom).zip(wrap_words(&message, width)) {
        buffer.set_stringn(area.x, y, line, width, style);
    }
}

/// In place of a panel that failed: what is known about it.
pub(super) fn draw_failure(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    message: &str,
    theme: &ThemePalette,
) {
    let style = Style::new().fg(theme.danger);
    let title = format!(" {title} cannot be drawn ");
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(style)
        .title(Span::styled(title, style.add_modifier(Modifier::BOLD)));
    let text = format!(
        "{message}. The other panels go on; this one is tried again with the next readings."
    );
    let text = Paragraph::new(Line::styled(text, theme.text_style())).wrap(Wrap { trim: true });
    canvas.render_widget(text.block(block), area);
}
