//! A panel that fails while it is drawn says so in its place; the others go
//! on.

use dgxtop_core::isolated::isolated;
use dgxtop_core::text::truncate_utf8;
use ratatui::layout::Rect;

use super::notes;
use crate::format::clean;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// The most of a panic's message that is shown.
const MAX_MESSAGE_BYTES: usize = 200;

/// Draws the panel `title` in `area`, or what went wrong with it.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    theme: &ThemePalette,
    paint: impl FnOnce(&mut Canvas<'_>),
) {
    let before = canvas.mark();
    if let Err(panic) = isolated(|| paint(canvas)) {
        canvas.take_back(&before, area);
        let message = clean(truncate_utf8(&panic, MAX_MESSAGE_BYTES));
        notes::draw_failure(canvas, area, title, &message, theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;
    use crate::scene::{Hit, Mark, Paint};
    use crate::stage::at_rest;

    /// Nothing it drew stays, and what stood before does.
    #[test]
    fn a_failed_panel_leaves_only_its_message() {
        let area = Rect::new(0, 0, 60, 6);
        let theme = ThemePalette::dark();
        let failed = Rect::new(0, 1, 60, 5);
        let screen = at_rest(area, |canvas| {
            canvas.hit(Rect::new(0, 0, 5, 1), Hit::Cpu);
            canvas
                .buffer_mut()
                .set_string(0, 0, "stays", theme.text_style());
            draw(canvas, failed, "Disk", theme, |canvas| {
                canvas.hit(failed, Hit::Cpu);
                let paint = Paint::Bar {
                    track: Rgb(9, 9, 9),
                    lit: false,
                };
                canvas.part(Rect::new(0, 1, 60, 1), paint, [Mark::default()]);
                canvas
                    .buffer_mut()
                    .set_string(0, 3, "goes", theme.text_style());
                panic!("no room for {}", 42);
            });
        });
        assert_eq!(screen.scene.hits.len(), 1);
        assert!(screen.contains("stays") && !screen.contains("goes"));
        assert!(screen.contains("Disk") && screen.contains("no room for 42"));
    }
}
