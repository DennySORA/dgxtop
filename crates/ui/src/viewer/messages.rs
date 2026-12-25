//! What the program has to say: lasting warnings in rows of their own under
//! the header, the outcome of what was just done as messages that slide in
//! at the right, and a question over the dimmed view.

use dgxtop_core::action::Signal;
use dgxtop_core::view::{Banner, BannerLevel, OverloadState, ViewModel};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use super::hidden_banners::HiddenBanners;
use super::ui_state::{ModeView, Notice, UiState};
use crate::color::Rgb;
use crate::format::{clean, counted, display_width, format_interval_ms};
use crate::num::saturate_u16;
use crate::scene::{Above, Canvas};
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
pub(super) struct Warning {
    pub level: BannerLevel,
    pub text: String,
    /// `Esc` hides it (D-147).
    pub hides: bool,
}

impl Warning {
    fn of(banner: &Banner) -> Self {
        Self {
            level: banner.level,
            text: clean(&banner.text),
            hides: banner.topic.is_some(),
        }
    }

    /// The rows it takes on a screen `width` wide.
    pub(super) fn height(&self, width: u16) -> u16 {
        saturate_u16(self.lines(width).len())
    }

    fn lines(&self, width: u16) -> Vec<String> {
        let kept = 3 + if self.hides { HIDE_ROOM } else { 0 };
        wrap_words(&self.text, usize::from(width.saturating_sub(kept)))
    }

    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, area: Rect, theme: &ThemePalette) {
        if area.is_empty() {
            return;
        }
        let color = theme.banner_color(self.level);
        let ground = theme.ground.mix(Rgb::from(color), TINT);
        let buffer = canvas.buffer_mut();
        buffer.set_style(area, Style::new().bg(ground.into()));
        for (y, line) in (area.top()..area.bottom()).zip(self.lines(area.width)) {
            buffer.set_string(area.x, y, EDGE, Style::new().fg(color));
            buffer.set_string(area.x + 2, y, &line, theme.text_style());
        }
        if self.hides {
            let x = area.right().saturating_sub(HIDE_ROOM);
            Caps::new(canvas, Rect::new(x, area.y, HIDE_ROOM, 1), theme).cap("Esc", "hide");
        }
    }
}

/// The columns `Esc hide` takes.
const HIDE_ROOM: u16 = 12;

/// The lasting warnings of a frame, the most serious first.
pub(super) fn warnings(
    model: &ViewModel,
    hidden: &HiddenBanners,
    registry_warnings: &[String],
) -> Vec<Warning> {
    let shown = model
        .banners
        .iter()
        .filter(|banner| banner.level != BannerLevel::Confirmation && hidden.shows(banner));
    let mut warnings: Vec<Warning> = shown.map(Warning::of).collect();
    warnings.extend(overload(model));
    warnings.extend(registry_warnings.iter().map(|warning| Warning {
        level: BannerLevel::Warning,
        text: format!("display module rejected: {}", clean(warning)),
        hides: false,
    }));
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
    notices: &[Notice],
    theme: &ThemePalette,
) {
    let mut floor = body.bottom();
    for (index, notice) in notices.iter().enumerate().rev() {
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
        let repeats = notices
            .iter()
            .take(index)
            .filter(|other| other.text == notice.text)
            .count();
        canvas.layer(
            format!("notice {repeats} {}", notice.text),
            Above::Toast,
            area,
            |cells| draw_toast(cells, notice.level, &lines, theme),
        );
    }
}

fn draw_toast(cells: &mut Buffer, level: BannerLevel, lines: &[String], theme: &ThemePalette) {
    let color = theme.banner_color(level);
    let mark = match level {
        BannerLevel::Info => "●",
        BannerLevel::Warning | BannerLevel::Confirmation => "▲",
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
struct Question {
    title: String,
    /// What it is about, the first line in bright letters.
    lines: Vec<String>,
    /// What `y` does.
    yes: &'static str,
}

/// Asks what `ui` waits for an answer to, in the middle of `body`.
pub(super) fn draw_question(
    canvas: &mut Canvas<'_>,
    body: Rect,
    ui: &UiState,
    model: &ViewModel,
    theme: &ThemePalette,
) {
    let Some(question) = question(ui, model) else {
        return;
    };
    let longest = question
        .lines
        .iter()
        .map(|line| display_width(line))
        .max()
        .unwrap_or(0);
    let width = saturate_u16(longest + 6)
        .clamp(QUESTION_WIDTHS.0, QUESTION_WIDTHS.1)
        .min(body.width);
    let room = usize::from(width.saturating_sub(6)).max(1);
    let lines: Vec<Line<'_>> = question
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
    canvas.layer("question", Above::Question(theme.ground), area, |cells| {
        draw_dialog(cells, &question, &lines, theme);
    });
    let yes = Rect::new(area.x + 3, area.bottom().saturating_sub(2), 3, 1);
    canvas.key(yes, "y", theme.danger.into());
}

fn draw_dialog(cells: &mut Buffer, question: &Question, lines: &[Line<'_>], theme: &ThemePalette) {
    let area = cells.area;
    paint_card(cells, theme.danger.into(), theme);
    let title = Style::new().fg(theme.danger).add_modifier(Modifier::BOLD);
    cells.set_string(3, 1, &question.title, title);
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
    let (x, _) = cells.set_stringn(3, y, " y ", 3, yes);
    let (x, _) = cells.set_stringn(x + 1, y, question.yes, 40, theme.text_style());
    let (x, _) = cells.set_stringn(x + 3, y, " n ", 3, no);
    cells.set_stringn(x + 1, y, "cancel", 40, theme.text_style());
}

fn question(ui: &UiState, model: &ViewModel) -> Option<Question> {
    match &ui.mode {
        ModeView::ConfirmDelete {
            runs,
            running,
            every,
        } => Some(delete_runs(*runs, *running, *every)),
        ModeView::Confirm { target, signal, .. } => {
            let name = model
                .modules
                .processes
                .as_deref()
                .and_then(|processes| processes.rows.iter().find(|row| row.key == *target))
                .map_or_else(|| "process".to_owned(), |row| clean(&row.name));
            Some(send_signal(*signal, &name, target.pid.get()))
        }
        ModeView::Normal | ModeView::Filter { .. } => None,
    }
}

fn send_signal(signal: Signal, name: &str, pid: i32) -> Question {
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
    Question {
        title: title.to_owned(),
        lines: vec![format!("{name} · pid {pid}"), effect.to_owned()],
        yes,
    }
}

fn delete_runs(runs: usize, running: usize, every: bool) -> Question {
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
    Question {
        title: "Delete from the Process History?".to_owned(),
        lines,
        yes: "delete",
    }
}

/// `text` in lines of at most `width` columns, broken between words; a word
/// longer than a line is broken where it ends.
pub(super) fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split(' ') {
        let wanted = display_width(word);
        let blank = usize::from(!line.is_empty());
        if used + blank + wanted <= width {
            if blank == 1 {
                line.push(' ');
            }
            line.push_str(word);
            used += blank + wanted;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        for character in word.chars() {
            let columns = character.width().unwrap_or(0);
            if used + columns > width && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push(character);
            used += columns;
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;
    use crate::test_fixtures;
    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::view::BannerTopic;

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

    fn rows(cells: &Buffer) -> Vec<String> {
        cells
            .content
            .chunks(usize::from(cells.area.width))
            .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
            .collect()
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
            warnings(&model, hidden, &[])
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
        let one = delete_runs(1, 0, false);
        assert_eq!(
            one.lines,
            ["1 ended run and their samples", "This cannot be undone."]
        );
        let every = delete_runs(523, 2, true);
        assert_eq!(every.lines[0], "all 523 ended runs and their samples");
        assert_eq!(
            every.lines[2],
            "2 running runs stay: a run is kept until it ends."
        );
    }

    /// A question stands over the view with its two keys.
    #[test]
    fn a_question_names_the_process_and_its_keys() {
        let model = test_fixtures::view_model(ViewKind::Overview, 1);
        let ui = UiState {
            mode: ModeView::Confirm {
                target: test_fixtures::process_key(4242, 90_100),
                signal: Signal::Sigterm,
                remaining_ms: None,
            },
            ..UiState::default()
        };
        let area = Rect::new(0, 0, 136, 40);
        let (cells, ()) = at_rest(area, |canvas| {
            draw_question(canvas, area, &ui, &model, ThemePalette::dark());
        });
        let text = rows(&cells).join("\n");
        for wanted in ["End this process?", "pid 4242", " y  end it", " n  cancel"] {
            assert!(text.contains(wanted), "{wanted}: {text}");
        }
    }

    /// Messages stack above each other at the right, the newest lowest.
    #[test]
    fn messages_stack_at_the_bottom_right() {
        let notice = |level, text: &str| Notice {
            level,
            text: text.into(),
        };
        let notices = [
            notice(BannerLevel::Info, "the first"),
            notice(BannerLevel::Error, "the second"),
        ];
        let area = Rect::new(0, 0, 136, 40);
        let (cells, ()) = at_rest(area, |canvas| {
            draw_notices(canvas, area, &notices, ThemePalette::dark());
        });
        let rows = rows(&cells);
        assert!(rows[38].trim_end().ends_with("▌ ✕ the second"), "{rows:?}");
        assert!(rows[35].trim_end().ends_with("▌ ● the first"), "{rows:?}");
    }

    #[test]
    fn words_wrap_and_a_long_one_breaks() {
        assert_eq!(wrap_words("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap_words("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap_words("", 3), [""]);
    }
}
