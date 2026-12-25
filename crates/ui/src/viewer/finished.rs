//! The word about a run that finished: a card at the bottom right with its
//! name in its color and how it ended, how long it ran and the most GPU
//! memory it held. `Enter` or a click opens all that is recorded of it.

use dgxtop_core::metric::Unit;
use dgxtop_core::view::FinishedRun;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::format::{clean, display_width, format_span_seconds, format_value, truncate_to_width};
use crate::modules::figures::swatch;
use crate::num::saturate_u16;
use crate::scene::{Above, Canvas, Hit};
use crate::state::{Mode, UiState};
use crate::theme::ThemePalette;
use crate::widgets::{draw_keys, keys_width, paint_card};

/// The widest a card gets, and the columns its edge and margins take.
const WIDEST: u16 = 64;
const MARGINS: u16 = 4;
/// Two lines and the keys, between a margin above and below.
const ROWS: u16 = 5;
const KEYS: &str = "Enter history · Esc close";

/// Draws the run that has its turn at the foot of `body`; what is left
/// above it.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    body: Rect,
    ui: &UiState,
    theme: &ThemePalette,
) -> Rect {
    let room = WIDEST.min(body.width.saturating_sub(2));
    let Some(told) = ui.finished.told().filter(|_| body.height >= ROWS) else {
        return body;
    };
    let run = told.run;
    let inside = usize::from(room.saturating_sub(MARGINS));
    let lines = [headline(run, inside, theme), figures(run, inside, theme)];
    let waiting = if told.waiting > 0 {
        format!("+{} more", told.waiting)
    } else {
        String::new()
    };
    let last = keys_width(KEYS) + saturate_u16(waiting.len()) + MARGINS;
    let widest = lines.iter().map(|line| saturate_u16(line.width()));
    let width = (widest.fold(last, u16::max) + MARGINS).min(room);
    let area = Rect::new(body.right() - width - 1, body.bottom() - ROWS, width, ROWS);
    canvas.layer(
        format!("finished {}", told.turn),
        Above::Toast,
        area,
        |card| {
            paint_card(card.buffer_mut(), theme.job_color(run.slot).into(), theme);
            card.hit(area, Hit::Finished(run.key.clone()));
            let text = Rect::new(area.x + 2, area.y + 1, width - MARGINS, 1);
            for (y, line) in (text.y..).zip(&lines) {
                card.line(Rect { y, ..text }, line);
            }
            let keys = Rect {
                y: text.y + 2,
                ..text
            };
            let more = Line::styled(waiting, theme.label_style()).right_aligned();
            card.render_widget(more, keys);
            // What is typed or asked has these keys.
            if ui.mode == Mode::Normal {
                draw_keys(card, (keys.x + 1, keys.y), KEYS, theme);
            }
        },
    );
    Rect {
        height: body.height - ROWS,
        ..body
    }
}

/// `■ acme_llm.train  exited (code 0)`.
fn headline(run: &FinishedRun, room: usize, theme: &ThemePalette) -> Line<'static> {
    let end = format!("  {}", run.end.cause.text());
    let color = theme.job_color(run.slot);
    let swatch = swatch(color);
    let room = room.saturating_sub(swatch.width() + display_width(&end));
    let own = Style::new().fg(color);
    Line::from(vec![
        swatch,
        Span::styled(
            truncate_to_width(&clean(&run.name), room),
            own.add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            end,
            if run.end.cause.was_killed() {
                theme.danger_style()
            } else {
                theme.label_style()
            },
        ),
    ])
}

/// `  ran 2h 15m · peak GPU memory 61.8 GiB`, the peak where it was read and
/// has room.
fn figures(run: &FinishedRun, room: usize, theme: &ThemePalette) -> Line<'static> {
    let ran = format_span_seconds(run.runtime_ns / 1_000_000_000);
    let mut spans = vec![
        Span::styled("  ran ", theme.label_style()),
        Span::styled(ran, theme.text_style()),
    ];
    if let Some(peak) = run.peak_gpu_memory {
        spans.extend([
            Span::styled(" · ", theme.muted_style()),
            Span::styled("peak GPU memory ", theme.label_style()),
            Span::styled(format_value(peak, Unit::Bytes), theme.text_style()),
        ]);
    }
    if spans.iter().map(Span::width).sum::<usize>() > room {
        spans.truncate(2);
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use dgxtop_core::process_history::EndCause;

    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures::finished_run;

    /// The card stands at the bottom right, its name in the color of the
    /// process and a kill in the color of danger; a small screen cuts the
    /// name.
    #[test]
    fn a_finished_run_stands_at_the_bottom_right() {
        let theme = ThemePalette::dark();
        let mut run = finished_run(7);
        run.name = "acme_llm.train --resume latest".to_owned();
        run.end.cause = EndCause::OutOfMemory;
        let mut ui = UiState::default();
        ui.finished.follow(&[], Duration::ZERO);
        ui.finished.follow(&[run], Duration::ZERO);
        for ((width, height), name, figures) in [
            ((136, 38), "acme_llm.train --resume latest", "61.8 GiB"),
            ((213, 39), "acme_llm.train --resume latest", "61.8 GiB"),
            ((40, 8), "acme_llm.t…", "ran 2h 15m"),
        ] {
            let body = Rect::new(0, 1, width, height);
            let mut left = body;
            let screen = at_rest(Rect::new(0, 0, width, height + 2), |canvas| {
                left = draw(canvas, body, &ui, theme);
            });
            assert_eq!(left.bottom(), body.bottom() - ROWS);
            let y = left.bottom() + 1;
            let line = format!("▌ ■ {name}  OOM killer (likely)");
            assert!(
                screen.row(y).trim_end().ends_with(&line),
                "{}",
                screen.text()
            );
            let color = |words: &str| {
                let place = screen.place_of(words);
                place.map(|place| screen[place].fg)
            };
            assert_eq!(color("acme"), Some(theme.process_color(2)));
            assert_eq!(color("OOM"), Some(theme.danger));
            assert!(screen.row(y + 1).trim_end().ends_with(figures));
            assert!(screen.contains("▌   Enter history · Esc close"));
        }
    }
}
