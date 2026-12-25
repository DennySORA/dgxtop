//! What the program has to say: lasting warnings in rows of their own under
//! the header, the outcome of what was just done as messages that slide in
//! at the right, and a question over the dimmed view.

use crossterm::event::KeyCode;
use dgxtop_core::action::Signal;
use dgxtop_core::view::{Banner, BannerLevel, OverloadState, ViewModel};
use ratatui::buffer::Buffer;
use ratatui::layout::{Offset, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::color::Rgb;
use crate::format::{clean, counted, display_width, format_interval_ms, wrap_words};
use crate::modules::Show;
use crate::num::saturate_u16;
use crate::scene::{Above, Canvas, Hit};
use crate::state::{HiddenBanners, Notices, Question, RunSet};
use crate::theme::ThemePalette;
use crate::widgets::{Caps, EDGE, paint_card};

/// The most warnings shown at once.
const MAX_WARNINGS: usize = 6;
/// How much of a warning's color its row takes.
const TINT: f32 = 0.13;

/// The widest a message gets, and the columns its edge, mark and margins
/// take.
const TOAST_WIDTH: u16 = 64;
const TOAST_MARGINS: u16 = 6;
/// The narrowest and the widest a question gets.
const QUESTION_WIDTHS: (u16, u16) = (46, 72);

/// A lasting warning.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Warning {
    level: BannerLevel,
    text: String,
    /// `Esc` hides it (D-147).
    hides: bool,
}

impl Warning {
    fn of(banner: &Banner) -> Self {
        Self {
            level: banner.level,
            text: clean(&banner.text),
            hides: banner.topic.is_some(),
        }
    }

    fn lines(&self, width: u16) -> Vec<String> {
        let kept = 3 + if self.hides { HIDE_ROOM } else { 0 };
        wrap_words(&self.text, usize::from(width.saturating_sub(kept)))
    }

    /// Draws it at the top of `area`; the rows it takes.
    fn draw(&self, canvas: &mut Canvas<'_>, area: Rect, theme: &ThemePalette) -> u16 {
        let lines = self.lines(area.width);
        let height = saturate_u16(lines.len()).min(area.height);
        let area = Rect { height, ..area };
        let color = theme.banner_color(self.level);
        let ground = theme.ground.mix(Rgb::from(color), TINT);
        let buffer = canvas.buffer_mut();
        buffer.set_style(area, Style::new().bg(ground.into()));
        for (y, line) in (area.top()..area.bottom()).zip(lines) {
            buffer.set_string(area.x, y, EDGE, Style::new().fg(color));
            buffer.set_string(area.x + 2, y, line, theme.text_style());
        }
        if self.hides {
            let x = area.right().saturating_sub(HIDE_ROOM);
            Caps::new(canvas, Rect::new(x, area.y, HIDE_ROOM, 1), theme).cap("Esc", "hide");
        }
        height
    }
}

/// The columns `Esc hide` takes.
const HIDE_ROOM: u16 = 12;

/// Draws the lasting warnings at the top of `body`; what is left of it.
pub(super) fn draw_warnings(canvas: &mut Canvas<'_>, body: Rect, show: &Show<'_>) -> Rect {
    let mut left = body;
    for warning in warnings(show.model, &show.ui.hidden_banners) {
        if left.is_empty() {
            break;
        }
        let height = warning.draw(canvas, left, show.theme);
        left.y += height;
        left.height -= height;
    }
    left
}

/// The most serious first.
fn warnings(model: &ViewModel, hidden: &HiddenBanners) -> Vec<Warning> {
    let shown = model.banners.iter().filter(|banner| hidden.shows(banner));
    let mut warnings: Vec<Warning> = shown.map(Warning::of).collect();
    warnings.extend(overload(model));
    warnings.sort_by_key(|warning| std::cmp::Reverse(warning.level));
    warnings.truncate(MAX_WARNINGS);
    warnings
}

/// Says that readings are taken less often than asked, unless a banner of
/// the Manager already does.
fn overload(model: &ViewModel) -> Option<Warning> {
    let header = &model.header;
    let told = |banner: &Banner| banner.text.to_ascii_lowercase().contains("overload");
    if header.overload == OverloadState::Normal || model.banners.iter().any(told) {
        return None;
    }
    Some(Warning {
        level: BannerLevel::Warning,
        text: format!(
            "overload {}: effective interval {} (configured {})",
            header.overload.label(),
            format_interval_ms(header.effective_interval_ms),
            format_interval_ms(header.configured_interval_ms)
        ),
        hides: false,
    })
}

/// Stacks the messages at the bottom right of `body`, the newest lowest.
pub(super) fn draw_notices(
    canvas: &mut Canvas<'_>,
    body: Rect,
    notices: &Notices,
    theme: &ThemePalette,
) {
    let mut floor = body.bottom();
    for notice in notices.iter().rev() {
        let widest = TOAST_WIDTH.min(body.width.saturating_sub(2));
        let room = usize::from(widest.saturating_sub(TOAST_MARGINS)).max(1);
        let lines = wrap_words(&clean(&notice.text), room);
        let text = lines.iter().map(|line| display_width(line)).max();
        let width = saturate_u16(text.unwrap_or(0)) + TOAST_MARGINS;
        let height = saturate_u16(lines.len()) + 2;
        if floor < body.y + height || width > body.width {
            return;
        }
        floor -= height;
        let area = Rect::new(body.right() - width - 1, floor, width, height);
        canvas.layer(
            format!("notice {}", notice.id),
            Above::Toast,
            area,
            |cells| {
                draw_toast(cells, notice.level, &lines, theme);
            },
        );
        canvas.hit(area, Hit::Notice(notice.id));
    }
}

fn draw_toast(cells: &mut Buffer, level: BannerLevel, lines: &[String], theme: &ThemePalette) {
    let color = theme.banner_color(level);
    let mark = match level {
        BannerLevel::Info => "●",
        BannerLevel::Warning => "▲",
        BannerLevel::Error => "✕",
    };
    paint_card(cells, color.into(), theme);
    cells.set_string(2, 1, mark, Style::new().fg(color));
    for (y, line) in (1..).zip(lines) {
        cells.set_string(4, y, line, theme.text_style());
    }
}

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
pub(super) fn draw_question(
    canvas: &mut Canvas<'_>,
    body: Rect,
    question: &Question,
    theme: &ThemePalette,
) {
    let dialog = dialog(question);
    let longest = dialog
        .lines
        .iter()
        .map(|line| display_width(line))
        .max()
        .unwrap_or(0);
    let width = saturate_u16(longest + 6)
        .clamp(QUESTION_WIDTHS.0, QUESTION_WIDTHS.1)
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
    let mut buttons = [Rect::ZERO; 2];
    canvas.layer("question", Above::Question(theme.ground), area, |cells| {
        buttons = draw_dialog(cells, &dialog, &lines, theme);
    });
    let lights = [Rgb::from(theme.danger), theme.track];
    for ((button, key), light) in buttons.into_iter().zip(['y', 'n']).zip(lights) {
        let place = button.offset(Offset::new(area.x.into(), area.y.into()));
        canvas.key(Rect { width: 3, ..place }, KeyCode::Char(key), light);
        canvas.hit(place, Hit::Key(KeyCode::Char(key)));
    }
}

/// Fills the card; its two buttons, `y` and `n`, from the card's corner.
fn draw_dialog(
    cells: &mut Buffer,
    dialog: &Dialog,
    lines: &[Line<'_>],
    theme: &ThemePalette,
) -> [Rect; 2] {
    let area = cells.area;
    paint_card(cells, theme.danger.into(), theme);
    let title = Style::new().fg(theme.danger).add_modifier(Modifier::BOLD);
    cells.set_string(3, 1, &dialog.title, title);
    for (y, line) in (3..area.height.saturating_sub(3)).zip(lines) {
        cells.set_line(3, y, line, area.width.saturating_sub(6));
    }
    let yes = Style::new()
        .fg(theme.ground.into())
        .bg(theme.danger)
        .add_modifier(Modifier::BOLD);
    let no = theme
        .text_style()
        .bg(theme.track.into())
        .add_modifier(Modifier::BOLD);
    let y = area.height.saturating_sub(2);
    let mut x = 3;
    [(" y ", yes, dialog.yes), (" n ", no, "cancel")].map(|(key, style, action)| {
        let first = x;
        (x, _) = cells.set_stringn(x, y, key, 3, style);
        (x, _) = cells.set_stringn(x + 1, y, action, 40, theme.text_style());
        let button = Rect::new(first, y, x - first, 1);
        x += 3;
        button
    })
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
    use std::time::Duration;

    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures;
    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::view::BannerTopic;

    const AREA: Rect = Rect::new(0, 0, 136, 40);

    fn slowdown() -> Banner {
        Banner {
            level: BannerLevel::Warning,
            text: "GPU 0 slowed down".into(),
            topic: Some(BannerTopic {
                subject: "gpu-slowdown:gpu:GPU-a".into(),
                causes: 0x4,
            }),
        }
    }

    /// Errors come before warnings, and a banner the user hid (D-147) takes
    /// no row.
    #[test]
    fn warnings_come_by_weight_and_a_hidden_one_is_left_out() {
        let mut model = test_fixtures::view_model(ViewKind::Overview, 1);
        model.banners = vec![
            slowdown(),
            Banner::new(BannerLevel::Error, "history not kept"),
        ];
        let mut hidden = HiddenBanners::default();
        let texts = |hidden: &HiddenBanners| {
            warnings(&model, hidden)
                .into_iter()
                .map(|warning| warning.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&hidden), ["history not kept", "GPU 0 slowed down"]);
        assert!(hidden.hide_all(&[slowdown()]));
        assert_eq!(texts(&hidden), ["history not kept"]);
    }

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
            draw_question(canvas, AREA, &question, ThemePalette::dark());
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

    /// Messages stack above each other at the right, the newest lowest.
    #[test]
    fn messages_stack_at_the_bottom_right() {
        let mut notices = Notices::default();
        notices.push(BannerLevel::Info, "the first", Duration::ZERO);
        notices.push(BannerLevel::Error, "the second", Duration::ZERO);
        let screen = at_rest(AREA, |canvas| {
            draw_notices(canvas, AREA, &notices, ThemePalette::dark());
        });
        let ends = |y: u16, text: &str| screen.row(y).trim_end().ends_with(text);
        assert!(ends(38, "▌ ✕ the second"), "{}", screen.text());
        assert!(ends(35, "▌ ● the first"), "{}", screen.text());
    }
}
