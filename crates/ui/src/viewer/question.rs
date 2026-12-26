//! A question over the dimmed view, asked before something that cannot be
//! undone.

use crossterm::event::KeyCode;
use dgxtop_core::action::Signal;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::format::{clean, counted, display_width, wrap_words};
use crate::num::saturate_u16;
use crate::scene::{Above, Canvas, Hit};
use crate::state::{Question, RunSet};
use crate::theme::ThemePalette;
use crate::widgets::paint_card;

/// The narrowest and the widest it gets.
const WIDTHS: (u16, u16) = (46, 72);

/// A question as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Dialog {
    title: String,
    /// What it is about, the first line in bright letters.
    lines: Vec<String>,
    /// What `y` does.
    yes: &'static str,
}

/// Asks `question` in the middle of `body`.
pub(super) fn draw(canvas: &mut Canvas<'_>, body: Rect, question: &Question, theme: &ThemePalette) {
    let dialog = dialog(question);
    let longest = dialog
        .lines
        .iter()
        .map(|line| display_width(line))
        .max()
        .unwrap_or(0);
    let width = saturate_u16(longest + 6)
        .clamp(WIDTHS.0, WIDTHS.1)
        .min(body.width);
    let room = usize::from(width.saturating_sub(6)).max(1);
    let lines: Vec<Line<'_>> = dialog
        .lines
        .iter()
        .enumerate()
        .flat_map(|(index, line)| {
            let style = if index == 0 {
                theme.text_style().add_modifier(Modifier::BOLD)
            } else {
                theme.label_style()
            };
            wrap_words(line, room)
                .into_iter()
                .map(move |line| Line::from(Span::styled(line, style)))
        })
        .collect();
    let height = (saturate_u16(lines.len()) + 6).min(body.height);
    let area = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height - height) / 2,
        width,
        height,
    );
    canvas.layer("question", Above::Question(theme.ground), area, |card| {
        draw_dialog(card, &dialog, &lines, theme);
    });
}

fn draw_dialog(card: &mut Canvas<'_>, dialog: &Dialog, lines: &[Line<'_>], theme: &ThemePalette) {
    let area = card.area();
    paint_card(card.buffer_mut(), theme.danger.into(), theme);
    let text = Rect::new(area.x + 3, area.y + 1, area.width.saturating_sub(6), 1);
    card.write(text, &dialog.title, theme.danger_style());
    for (y, line) in (area.y + 3..area.bottom().saturating_sub(3)).zip(lines) {
        card.line(Rect { y, ..text }, line);
    }
    let y = area.bottom().saturating_sub(2);
    let mut x = text.x;
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let yes = bold.fg(theme.ground.into()).bg(theme.danger);
    let no = bold.fg(theme.text).bg(theme.track.into());
    for (key, style, light, action) in [
        ('y', yes, theme.danger.into(), dialog.yes),
        ('n', no, theme.track, "cancel"),
    ] {
        let first = x;
        let cells = card.buffer_mut();
        (x, _) = cells.set_stringn(x, y, format!(" {key} "), 3, style);
        (x, _) = cells.set_stringn(x + 1, y, action, 40, theme.text_style());
        let button = Rect::new(first, y, x - first, 1);
        card.key(Rect { width: 3, ..button }, KeyCode::Char(key), light);
        card.hit(button, Hit::Key(KeyCode::Char(key)));
        x += 3;
    }
}

fn dialog(question: &Question) -> Dialog {
    match question {
        Question::Signal {
            target,
            name,
            signal,
        } => send_signal(*signal, &clean(name), target.pid.get()),
        Question::DeleteRuns { runs, running } => {
            let every = matches!(runs, RunSet::Every { .. });
            delete_runs(runs.len(), *running, every)
        }
    }
}

fn send_signal(signal: Signal, name: &str, pid: i32) -> Dialog {
    let (title, effect, yes) = match signal {
        Signal::Sigterm => (
            "End this process?",
            "SIGTERM asks it to end; it may still save its work.",
            "end it",
        ),
        Signal::Sigkill => (
            "Force this process to end?",
            "SIGKILL ends it at once; what it has not saved is lost.",
            "kill it",
        ),
    };
    Dialog {
        title: title.to_owned(),
        lines: vec![format!("{name} · pid {pid}"), effect.to_owned()],
        yes,
    }
}

fn delete_runs(runs: usize, running: usize, every: bool) -> Dialog {
    // Every one the filter keeps, listed or not (D-128).
    let all = if every { "all " } else { "" };
    let mut lines = vec![
        format!("{all}{} and their samples", counted(runs, "ended run")),
        "This cannot be undone.".to_owned(),
    ];
    if running > 0 {
        lines.push(format!(
            "{} stay{}: a run is kept until it ends.",
            counted(running, "running run"),
            if running == 1 { "s" } else { "" }
        ));
    }
    Dialog {
        title: "Delete from the Process History?".to_owned(),
        lines,
        yes: "delete",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures;

    const AREA: Rect = Rect::new(0, 0, 136, 40);

    /// The question about deleting runs (D-108, D-128) says how many go and
    /// that the running ones stay.
    #[test]
    fn the_question_about_runs_says_what_goes_and_what_stays() {
        let key = |pid| test_fixtures::process_key(pid, 1);
        let one = dialog(&Question::DeleteRuns {
            runs: RunSet::Listed(vec![key(7)]),
            running: 0,
        });
        assert_eq!(
            one.lines,
            ["1 ended run and their samples", "This cannot be undone."]
        );
        let every = dialog(&Question::DeleteRuns {
            runs: RunSet::Every {
                filter: String::new(),
                count: 523,
            },
            running: 2,
        });
        assert_eq!(every.lines[0], "all 523 ended runs and their samples");
        assert_eq!(
            every.lines[2],
            "2 running runs stay: a run is kept until it ends."
        );
    }

    /// A question stands over the view with its two keys.
    #[test]
    fn a_question_names_the_process_and_its_keys() {
        let question = Question::Signal {
            target: test_fixtures::process_key(4242, 90_100),
            name: "python3".into(),
            signal: Signal::Sigterm,
        };
        let screen = at_rest(AREA, |canvas| {
            draw(canvas, AREA, &question, ThemePalette::dark());
        });
        for wanted in [
            "End this process?",
            "python3 · pid 4242",
            " y  end it",
            " n  cancel",
        ] {
            assert!(screen.contains(wanted), "{wanted}: {}", screen.text());
        }
    }
}
