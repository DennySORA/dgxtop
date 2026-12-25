//! A panel that fails while it is drawn says so in its place; the others go
//! on.

use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use dgxtop_core::text::truncate_utf8;
use ratatui::layout::Rect;

use super::notes;
use crate::format::clean;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// The most of a panic's message that is shown.
const MAX_MESSAGE_BYTES: usize = 200;

thread_local! {
    static DRAWING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread draws a panel: a panic in it ends the panel, not the
/// program, so the panic hook keeps quiet.
pub(crate) fn is_drawing() -> bool {
    DRAWING.with(Cell::get)
}

/// Draws the panel `title` in `area`, or what went wrong with it.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    theme: &ThemePalette,
    paint: impl FnOnce(&mut Canvas<'_>),
) {
    let before = canvas.mark();
    DRAWING.with(|drawing| drawing.set(true));
    // What a failed panel left behind is taken back below.
    let drawn = catch_unwind(AssertUnwindSafe(|| paint(canvas)));
    DRAWING.with(|drawing| drawing.set(false));
    if let Err(panic) = drawn {
        canvas.take_back(&before, area);
        notes::draw_failure(canvas, area, title, &message(panic.as_ref()), theme);
    }
}

fn message(panic: &(dyn Any + Send)) -> String {
    let text = panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    let text = text.unwrap_or("it did not say why");
    clean(truncate_utf8(text, MAX_MESSAGE_BYTES))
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
                assert!(is_drawing());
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
            assert!(!is_drawing());
        });
        assert_eq!(screen.scene.hits.len(), 1);
        assert!(screen.contains("stays") && !screen.contains("goes"));
        assert!(screen.contains("Disk") && screen.contains("no room for 42"));
    }
}
