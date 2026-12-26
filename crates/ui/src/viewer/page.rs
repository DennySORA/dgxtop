//! The Overview as text (D-185), for where no screen can be drawn: a pipe, a
//! file, a terminal that only knows how to write lines.

use std::time::Duration;

use dgxtop_core::config::Motion;
use dgxtop_core::view::{ProcessesView, ViewModel};
use ratatui::layout::Rect;

use super::{is_read, overview};
use crate::format::format_local_datetime;
use crate::modules::Show;
use crate::stage::Stage;
use crate::state::UiState;
use crate::terminal::{Ability, Colors, Fit, Glyphs, is_utf8};
use crate::theme::ThemePalette;

/// The columns of a line where nobody says how many there are.
const COLUMNS: u16 = 120;
/// Fewer or more than these help nobody.
const LEAST_COLUMNS: u16 = 60;
const MOST_COLUMNS: u16 = 240;
/// More processes than these rows hold are counted on the last one.
const MOST_ROWS: u16 = 1000;

/// Whether a page can tell all it has room for: beyond what a screen opens
/// on, the shares of the processes, which need two looks as well.
#[must_use]
pub fn is_page_read(model: &ViewModel) -> bool {
    let processes = model.modules.processes.as_deref();
    let has_shares = |view: &ProcessesView| view.rows.iter().all(|row| row.cpu_percent.is_some());
    is_read(model) && processes.is_some_and(has_shares)
}

/// The machine as `model` tells of it. The variables of the environment say
/// how long a line is and whether the reader understands more than letters.
#[must_use]
pub fn page(model: &ViewModel, variable: &impl Fn(&str) -> Option<String>) -> String {
    let is_utf8 = is_utf8(&|name: &str| variable(name).unwrap_or_default());
    let columns = columns(variable);
    let mut ui = UiState::default();
    ui.settings.follow(&model.settings, Duration::ZERO);
    let theme = ThemePalette::for_theme(ui.settings.theme);
    let show = Show {
        model,
        ui: &ui,
        theme,
    };
    let rows = overview::whole(columns, &show).min(MOST_ROWS);
    let mut stage = Stage::new(Motion::Off, true);
    stage.draw(Rect::new(0, 0, columns, rows), Duration::ZERO, |canvas| {
        canvas.print();
        overview::draw(canvas, canvas.area(), &show);
        None
    });
    let (frame, _) = stage.frame(Duration::ZERO);
    let mut fit = Fit::new(Ability {
        colors: Colors::None,
        glyphs: if is_utf8 { Glyphs::All } else { Glyphs::Ascii },
        has_clipboard: false,
    });
    let now = format_local_datetime(model.now_ms.saturating_mul(1_000_000), model.utc_offset_s);
    let host = &model.header.host_name;
    let version = env!("CARGO_PKG_VERSION");
    let mut text = format!("dgxtop {version} on {host}, {now}\n");
    for (row, _) in frame.rows() {
        let mut line = String::new();
        for cell in row {
            line.push_str(fit.cell(cell).symbol());
        }
        // The place of a chart, which has no past to show.
        let is_blank = line.chars().all(|it| matches!(it, ' ' | '│' | '|'));
        if !is_blank {
            text.push_str(line.trim_end());
            text.push('\n');
        }
    }
    text
}

/// As many as the variable says, else as the terminal has from which it was
/// started.
fn columns(variable: &impl Fn(&str) -> Option<String>) -> u16 {
    let told = variable("COLUMNS").and_then(|columns| columns.parse().ok());
    let seen = || {
        let size = crossterm::terminal::window_size().ok()?;
        Some(size.columns).filter(|columns| *columns > 0)
    };
    let columns = told.or_else(seen).unwrap_or(COLUMNS);
    columns.clamp(LEAST_COLUMNS, MOST_COLUMNS)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::commands::ViewKind;

    use super::*;
    use crate::test_fixtures::{processes_view, view_model};

    fn printed(columns: &str, locale: &str) -> String {
        let mut model = view_model(ViewKind::Overview, 7);
        model.modules.processes = Some(processes_view(30).into());
        page(&model, &|name| match name {
            "COLUMNS" => Some(columns.to_owned()),
            "LANG" => Some(locale.to_owned()),
            _ => None,
        })
    }

    /// A page is text that ends where its lines end: every process, no key
    /// that nobody can press, and nothing a file or an old terminal would
    /// show as signs.
    #[test]
    fn a_page_tells_everything_in_plain_lines() {
        let text = printed("120", "C");
        assert!(text.is_ascii() && !text.contains('\u{1b}'), "{text}");
        assert!(text.lines().all(|line| line.len() <= 120), "{text}");
        for key in ["fold", "zoom", "filter", "select", "no trend data"] {
            assert!(!text.contains(key), "{key} in {text}");
        }
        let model = processes_view(30);
        for row in &model.rows {
            let pid = row.key.pid.get().to_string();
            assert!(text.contains(&pid), "{pid} in {text}");
        }
        assert!(text.contains("util #"), "{text}");
        assert!(printed("120", "C.UTF-8").contains("util ▆"));
    }

    #[test]
    fn a_line_is_as_long_as_the_reader_has_room() {
        let widest = |columns: &str| {
            let text = printed(columns, "C");
            text.lines().map(str::len).max().unwrap_or(0)
        };
        assert_eq!([widest("80"), widest("200")], [80, 200]);
        assert_eq!([widest("0"), widest("9999")], [60, 240]);
    }
}
