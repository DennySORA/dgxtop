//! The line for messages (D-176): one at a time, at the right end of the
//! last row, beside the keys. Nothing makes way for it and it covers
//! nothing; keys that have no room beside it are left out while it is there.

use crossterm::event::KeyCode;
use dgxtop_core::process_history::{EndCause, signal_name};
use dgxtop_core::view::{Alert, Severity};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::color::Rgb;
use crate::format::{clean, display_width, format_span_seconds, truncate_to_width};
use crate::modules::Show;
use crate::num::saturate_u16;
use crate::scene::{Above, Canvas, Hit};
use crate::state::{Answer, Message, Mode};
use crate::theme::ThemePalette;
use crate::widgets::{Caps, caps_width};

/// How much of its color the ground of a message takes.
const TINT: f32 = 0.14;
/// The columns of its mark and of the blanks around it and its words.
const MARGINS: u16 = 4;
/// The columns its words have before any of its keys gets some.
const WORDS_FIRST: u16 = 32;
/// Between what is wrong and what helps.
const PART: &str = " · ";

/// Draws what there is to say at the right end of `row`; what is left of
/// the row for the keys.
pub(super) fn draw(canvas: &mut Canvas<'_>, row: Rect, show: &Show<'_>) -> Rect {
    let Show { model, ui, theme } = *show;
    // What is typed or asked has the row.
    let now = ui.messages.now(&model.alerts);
    let Some((message, others)) = now.filter(|_| ui.mode == Mode::Normal) else {
        return row;
    };
    let words = Words::of(message, others);
    let keys = keys(message, row.width.saturating_sub(words.least() + MARGINS));
    let beside = MARGINS + caps_width(&keys);
    let words = words.line(row.width.saturating_sub(beside), theme);
    let width = saturate_u16(words.width()) + beside;
    let area = Rect::new(row.right().saturating_sub(width), row.y, width, 1);
    let (mark, hue) = mark(message, theme);
    let ground = theme.ground.mix(Rgb::from(hue), TINT);
    canvas.layer(identity(message), Above::Message, area, |line| {
        let ground = Style::new().bg(ground.into());
        line.buffer_mut().set_style(area, ground);
        if message.run().is_some() {
            line.hit(area, Hit::Key(KeyCode::Char('f')));
        }
        let mark_at = Rect::new(area.x + 1, area.y, 1, 1);
        line.write(mark_at, mark, Style::new().fg(hue));
        let words_at = Rect::new(area.x + 3, area.y, saturate_u16(words.width()), 1);
        line.line(words_at, &words);
        let keys_at = Rect {
            x: area.right() - caps_width(&keys),
            width: caps_width(&keys),
            ..area
        };
        let mut caps = Caps::new(line, keys_at, theme);
        for (key, action) in keys {
            caps.cap(key, action);
        }
    });
    Rect {
        width: row.width - width,
        ..row
    }
}

/// The keys that do something about it, as many as have `room`.
fn keys(message: Message<'_>, room: u16) -> Vec<(&'static str, &'static str)> {
    let open = message.run().map(|_| ("f", "open"));
    let hide = message.stays().then_some(("Esc", "hide"));
    let mut keys: Vec<_> = open.into_iter().chain(hide).collect();
    while caps_width(&keys) > room {
        keys.remove(0);
    }
    keys
}

/// The same message keeps this while its figures change.
fn identity(message: Message<'_>) -> String {
    match message {
        Message::Answer(_) => "answer".to_owned(),
        Message::Ended(run) | Message::Failed(run) => run.key.summary(),
        Message::Alert(alert) => alert.subject.clone(),
    }
}

/// How serious it is; a run that ended well has the color of its process.
fn mark(message: Message<'_>, theme: &ThemePalette) -> (&'static str, Color) {
    if let Message::Ended(run) = message {
        return ("■", theme.job_color(run.slot));
    }
    let severity = message.severity();
    let mark = match severity {
        Severity::Info => "●",
        Severity::Warning => "▲",
        Severity::Error => "✕",
    };
    (mark, theme.severity_color(severity))
}

/// What a message says, the most important first.
struct Words {
    /// The name of the run it is about.
    name: String,
    /// Cut where it has no room.
    what: String,
    /// Each left out whole where it has none: half a figure reads as another.
    details: Vec<String>,
    /// How much more there is to tell: `  +2`.
    others: String,
}

impl Words {
    fn of(message: Message<'_>, others: usize) -> Self {
        let others = (others > 0).then(|| format!("  +{others}"));
        let others = others.unwrap_or_default();
        match message {
            Message::Answer(Answer { text, .. }) | Message::Alert(Alert { text, .. }) => {
                let text = clean(text);
                let mut parts = text.split(PART);
                Self {
                    name: String::new(),
                    what: parts.next().unwrap_or_default().to_owned(),
                    details: parts.map(|part| format!("{PART}{part}")).collect(),
                    others,
                }
            }
            Message::Ended(run) | Message::Failed(run) => {
                let ran = format_span_seconds(run.runtime_ns / 1_000_000_000);
                Self {
                    name: clean(&run.name),
                    what: format!(" {}", how_it_ended(run.cause)),
                    details: vec![format!(" after {ran}"), format!(", at {}", run.ended_at)],
                    others,
                }
            }
        }
    }

    /// The columns it has to have before its keys.
    fn least(&self) -> u16 {
        let parts = [&self.name, &self.what, &self.others];
        let width = parts.map(|part| display_width(part)).iter().sum();
        saturate_u16(width).min(WORDS_FIRST)
    }

    /// As much of it as fits in `room` columns.
    fn line(self, room: u16, theme: &ThemePalette) -> Line<'static> {
        let mut left = usize::from(room).saturating_sub(display_width(&self.others));
        let beside_what = left.saturating_sub(display_width(&self.what));
        let name = truncate_to_width(&self.name, beside_what.max(left / 2));
        left -= display_width(&name);
        let mut what = truncate_to_width(&self.what, left);
        left -= display_width(&what);
        for detail in self.details {
            let width = display_width(&detail);
            if width > left {
                break;
            }
            left -= width;
            what.push_str(&detail);
        }
        let bold = theme.text_style().add_modifier(Modifier::BOLD);
        Line::from(vec![
            Span::styled(name, bold),
            Span::styled(what, theme.text_style()),
            Span::styled(self.others, theme.label_style()),
        ])
    }
}

/// How it ended, as the rest of a sentence about it.
fn how_it_ended(cause: EndCause) -> String {
    match cause {
        EndCause::Exit(0) => "finished".to_owned(),
        EndCause::Exit(code) => format!("failed with exit code {code}"),
        EndCause::Signal(signal) => {
            let signal = signal_name(signal).map_or_else(|| signal.to_string(), str::to_owned);
            let how = if cause.is_failure() {
                "crashed"
            } else {
                "was ended"
            };
            format!("{how} ({signal})")
        }
        EndCause::OutOfMemory => "ran out of memory".to_owned(),
        EndCause::GpuError(code) => format!("failed on a GPU error (Xid {code})"),
        EndCause::SignaledByDgxtop(_)
        | EndCause::NotVisible
        | EndCause::WhileAway
        | EndCause::HostRestarted => "ended".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::view::FinishedRun;

    use super::*;
    use crate::stage::{Screen, at_rest};
    use crate::state::UiState;
    use crate::test_fixtures::{finished_run, view_model};

    fn alert(text: &str) -> Alert {
        Alert {
            severity: Severity::Error,
            text: text.to_owned(),
            subject: text.to_owned(),
            run: None,
        }
    }

    /// The last row in `columns` with these `alerts`, and what is left of it.
    fn drawn(columns: u16, ui: &UiState, alerts: Vec<Alert>) -> (Screen, Rect) {
        let mut model = view_model(ViewKind::Overview, 1);
        model.alerts = alerts;
        let show = Show {
            model: &model,
            ui,
            theme: ThemePalette::dark(),
        };
        let row = Rect::new(0, 0, columns, 1);
        let mut left = row;
        let screen = at_rest(row, |canvas| left = draw(canvas, row, &show));
        (screen, left)
    }

    fn ended(cause: EndCause) -> UiState {
        let mut ui = UiState::default();
        ui.messages.follow(&[], Duration::ZERO);
        let run = FinishedRun {
            cause,
            ..finished_run(7)
        };
        ui.messages.follow(&[run], Duration::ZERO);
        ui
    }

    /// It stands at the right end, whatever it says, and leaves the rest of
    /// the row alone.
    #[test]
    fn a_message_takes_the_right_end_of_the_row() {
        let heat = "GPU 0 is slowed by heat: 91 °C, 1500 of 3090 MHz · check its cooling";
        let (screen, left) = drawn(136, &UiState::default(), vec![alert(heat), alert("other")]);
        let row = screen.row(0);
        let expected = format!(" ✕ {heat}  +1   Esc  hide ");
        assert!(row.ends_with(&expected), "{row}");
        assert_eq!(usize::from(left.width) + display_width(&expected), 136);
        let blank = usize::from(left.width);
        assert_eq!(row.chars().take(blank).collect::<String>().trim(), "");
        let (screen, left) = drawn(136, &UiState::default(), Vec::new());
        assert_eq!((screen.row(0).trim(), left.width), ("", 136));
    }

    /// What names no key goes by itself; what stays says how to hide it.
    #[test]
    fn a_run_says_how_it_ended_and_leads_to_its_history() {
        for (cause, expected) in [
            (
                EndCause::Exit(0),
                " ■ job-7 finished after 2h 15m, at 14:02   f  open ",
            ),
            (
                EndCause::OutOfMemory,
                " ✕ job-7 ran out of memory after 2h 15m, at 14:02   f  open    Esc  hide ",
            ),
        ] {
            let (screen, _) = drawn(136, &ended(cause), Vec::new());
            let row = screen.row(0);
            assert!(row.ends_with(expected), "{row}");
        }
        assert_eq!(how_it_ended(EndCause::Signal(15)), "was ended (SIGTERM)");
        assert_eq!(how_it_ended(EndCause::Signal(11)), "crashed (SIGSEGV)");
        assert_eq!(how_it_ended(EndCause::Exit(1)), "failed with exit code 1");
    }

    /// The details go first, then the keys, and then the end of its words.
    #[test]
    fn a_narrow_row_keeps_what_matters() {
        let failed = ended(EndCause::Exit(1));
        for (columns, expected) in [
            (
                70,
                " ✕ job-7 failed with exit code 1 after 2h 15m   f  open    Esc  hide ",
            ),
            (
                60,
                " ✕ job-7 failed with exit code 1   f  open    Esc  hide ",
            ),
            (50, " ✕ job-7 failed with exit code 1   Esc  hide "),
            (40, " ✕ job-7 failed with exit code 1 "),
            (30, " ✕ job-7 failed with exit co… "),
        ] {
            let (screen, _) = drawn(columns, &failed, Vec::new());
            let row = screen.row(0);
            assert!(row.ends_with(expected), "{row}");
        }
    }
}
