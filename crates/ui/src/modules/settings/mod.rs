//! The Settings view: a form with every setting in plain words, what it is
//! set to and what that does. A change counts at once. Under it stand the
//! sources the readings come from.

mod form;
mod sources;

use std::borrow::Cow;

use dgxtop_core::num::ToF64Lossy as _;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::Show;
use crate::color::Rgb;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::widgets::{
    Choice, Fill, RowCursor, Segment, Window, draw_bar, draw_choices, draw_panel, draw_rule,
    draw_scrollbar, light_box, light_row, note_on_border,
};
pub(crate) use form::{Entry, Field};
use form::{GROUPS, Value};

/// The keys acting on the form, at the right of its title (D-70).
const KEYS: [&str; 2] = [
    "j/k/↑/↓ select · h/l/←/→ change · Space next",
    "↑/↓ select · ←/→ change",
];
/// Those on the row that writes the package.
const EXPORT_KEYS: [&str; 2] = ["j/k/↑/↓ select · Enter write it", "Enter write it"];
const SAVED: &str = "every change is kept for the next start";
const EXPORT_HEADING: &str = "Report";
const EXPORT_NAME: &str = "Error report";
const EXPORT_TELLS: &str = "all logs and readings around every error, for a person or an LLM";
/// Said of a setting the command line holds, in place of what it does.
const HELD: &str = "set on the command line for this run; a change here is kept";
const SELECTION_MARKER: &str = "▶";
/// Columns of the marker, of a setting's name and of its values.
const MARKER_WIDTH: u16 = 2;
const NAME_WIDTH: u16 = 17;
const VALUES_WIDTH: u16 = 39;
/// The column what a value does begins at.
const SENTENCE_AT: u16 = 1 + MARKER_WIDTH + NAME_WIDTH + VALUES_WIDTH;
/// Columns of a value on a scale and of the scale beside it.
const SCALE_VALUE_WIDTH: u16 = 8;
const SCALE_WIDTH: u16 = 22;
/// The fewest rows the sources are worth: their panel with two of them.
const LEAST_SOURCES: u16 = 5;

/// A line of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Blank,
    Heading(&'static str),
    Entry(usize, Entry),
}

/// The form line by line, with a blank one between two groups when it is
/// `roomy`.
fn lines(roomy: bool) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut entries = Entry::all().enumerate();
    let groups = GROUPS.iter().map(|it| (it.heading, it.fields.len()));
    for (heading, count) in groups.chain([(EXPORT_HEADING, 1)]) {
        if roomy && !lines.is_empty() {
            lines.push(Line::Blank);
        }
        lines.push(Line::Heading(heading));
        let entries = entries.by_ref().take(count);
        lines.extend(entries.map(|(index, entry)| Line::Entry(index, entry)));
    }
    lines
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let view = show.model.modules.settings.as_deref();
    let readers = view.map_or(&[][..], |view| &view.readers);
    let trouble = usize::from(show.model.settings_trouble.is_some());
    let height = |lines: &[Line]| saturate_u16(lines.len() + trouble + 2);
    let (roomy, tight) = (lines(true), lines(false));
    let sources = sources::rows(readers);
    let lines = if height(&roomy) + sources <= area.height {
        roomy
    } else {
        tight
    };
    let mut form = Rect {
        height: height(&lines).min(area.height),
        ..area
    };
    let left = area.height - form.height;
    if left >= LEAST_SOURCES {
        let under = Rect {
            y: form.bottom(),
            height: left,
            ..area
        };
        sources::draw(canvas, under, readers, show);
    } else {
        form.height = area.height;
    }
    draw_form(canvas, form, &lines, show);
}

fn draw_form(canvas: &mut Canvas<'_>, area: Rect, lines: &[Line], show: &Show<'_>) {
    let theme = show.theme;
    let selected = Entry::all().nth(show.ui.setting);
    let keys = match selected {
        Some(Entry::Export) => EXPORT_KEYS,
        _ => KEYS,
    };
    let inner = draw_panel(canvas, area, "Settings", &keys, theme);
    let mut rows = RowCursor::new(inner);
    // Where the rows have no room for what their values do, the border says
    // it of the selected one.
    let sentences = Field::all().map(|field| of_a_field(field, show).len());
    let widest = sentences.chain([EXPORT_TELLS.len()]).max();
    let beside = usize::from(inner.width.saturating_sub(SENTENCE_AT));
    let has_room = widest.is_none_or(|widest| widest <= beside);
    if let Some(trouble) = &show.model.settings_trouble {
        if let Some(row) = rows.next_row() {
            canvas.write(row, trouble, Style::new().fg(theme.warning));
        }
    } else {
        let told = selected.filter(|_| !has_room);
        let note = told.map_or(Cow::Borrowed(SAVED), |entry| tells(entry, show));
        note_on_border(canvas, area, &note, theme);
    }
    let Some(body) = rows.rest() else { return };
    let selected = lines
        .iter()
        .position(|line| matches!(line, Line::Entry(index, _) if *index == show.ui.setting));
    let window = Window::around(selected, lines.len(), usize::from(body.height));
    let mut rows = RowCursor::new(body);
    for line in lines.iter().skip(window.first).take(window.shown) {
        let Some(row) = rows.next_row() else { break };
        match line {
            Line::Blank => {}
            Line::Heading(heading) => draw_heading(canvas, row, heading, theme),
            Line::Entry(index, entry) => {
                draw_entry(canvas, row, (*index, *entry), has_room, show);
            }
        }
    }
    draw_scrollbar(canvas, body, window, theme);
}

fn draw_heading(canvas: &mut Canvas<'_>, row: Rect, heading: &'static str, theme: &ThemePalette) {
    let style = Style::new().fg(theme.primary).add_modifier(Modifier::BOLD);
    let lead = [Span::raw(" "), Span::styled(heading, style)];
    draw_rule(canvas, row, (&lead, Rgb::from(theme.primary)), &[], theme);
}

/// What the row does, or where what it did last is.
fn tells<'a>(entry: Entry, show: &Show<'a>) -> Cow<'a, str> {
    match (entry, &show.ui.export.last) {
        (Entry::Field(field), _) => of_a_field(field, show).into(),
        (Entry::Export, None) => EXPORT_TELLS.into(),
        (Entry::Export, Some(file)) => format!("last: {file}").into(),
    }
}

/// What the value of `field` does, or why it is not the one that was set.
fn of_a_field(field: Field, show: &Show<'_>) -> &'static str {
    if field.is_held(show.model.held) {
        return HELD;
    }
    let limit = match field {
        Field::Theme => show.ui.limits.colors,
        Field::Motion => show.ui.limits.motion,
        _ => None,
    };
    limit.unwrap_or_else(|| field.tells(&show.ui.settings))
}

/// `▶ Theme   dark  cyan  green  amber   the colors of the whole screen`, the
/// sentence where the rows have room for one.
fn draw_entry(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (index, entry): (usize, Entry),
    has_room: bool,
    show: &Show<'_>,
) {
    let theme = show.theme;
    let selected = index == show.ui.setting;
    canvas.hit(row, Hit::Setting(index));
    let (marker, name_style) = if selected {
        light_row(canvas, row, "setting", theme);
        (SELECTION_MARKER, theme.chosen_style())
    } else {
        (" ", theme.text_style())
    };
    let mut columns = Columns(Rect {
        x: row.x + 1,
        width: row.width.saturating_sub(1),
        ..row
    });
    let marker_style = Style::new().fg(theme.accent);
    canvas.write(columns.next(MARKER_WIDTH), marker, marker_style);
    let (name, is_held) = match entry {
        Entry::Field(field) => (field.name(), field.is_held(show.model.held)),
        Entry::Export => (EXPORT_NAME, false),
    };
    canvas.write(columns.next(NAME_WIDTH), name, name_style);
    let values = columns.next(VALUES_WIDTH);
    match entry {
        Entry::Field(field) if field.is_scale() => draw_scale(canvas, values, field, show),
        Entry::Field(field) => draw_values(canvas, values, field, show),
        Entry::Export => draw_export(canvas, values, show),
    }
    if has_room {
        let style = if is_held {
            Style::new().fg(theme.warning)
        } else if selected {
            theme.text_style()
        } else {
            theme.label_style()
        };
        canvas.write(columns.0, &tells(entry, show), style);
    }
}

/// The button that has the package written, or that it is being written.
fn draw_export(canvas: &mut Canvas<'_>, place: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let (text, style) = if show.ui.export.is_running {
        (" writing…", theme.muted_style())
    } else {
        let style = Style::new().fg(theme.accent);
        (" ▸ write it now ", style.add_modifier(Modifier::BOLD))
    };
    canvas.write(place, text, style);
    let button = Rect {
        width: saturate_u16(display_width(text)).min(place.width),
        ..place
    };
    canvas.hit(button, Hit::Export);
}

/// What is left of a row, given out from the left.
struct Columns(Rect);

impl Columns {
    fn next(&mut self, width: u16) -> Rect {
        let width = width.min(self.0.width);
        let taken = Rect { width, ..self.0 };
        self.0.x += width;
        self.0.width -= width;
        taken
    }
}

/// Every value beside the other, the light behind the one it has.
fn draw_values(canvas: &mut Canvas<'_>, place: Rect, field: Field, show: &Show<'_>) {
    let values = field.values(&show.ui.settings).into_iter();
    let choices = values.map(|value| Choice {
        badge: None,
        text: value.text,
        chosen: value.chosen,
        color: value.color,
        hit: Hit::Set(value.sets),
    });
    draw_choices(canvas, place, field.light(), choices, show.theme);
}

/// `◂ 1 s ▸ ▆▆▆▆▆▆▆▆▆▆`: the value between the ones beside it, then how far
/// up the scale it is.
fn draw_scale(canvas: &mut Canvas<'_>, place: Rect, field: Field, show: &Show<'_>) {
    let theme = show.theme;
    let settings = &show.ui.settings;
    let mut columns = Columns(place);
    let arrow = |canvas: &mut Canvas<'_>, columns: &mut Columns, forward| {
        let place = columns.next(3);
        let beside = field.beside(settings, forward);
        let style = if beside.is_some() {
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            theme.muted_style()
        };
        let text = if forward { " ▸ " } else { " ◂ " };
        canvas.write(place, text, style);
        if let Some(sets) = beside {
            canvas.hit(place, Hit::Set(sets));
        }
    };
    arrow(canvas, &mut columns, false);
    let value = columns.next(SCALE_VALUE_WIDTH);
    let text = format!("{:^1$}", field.value(settings), usize::from(value.width));
    let style = theme.text_style().add_modifier(Modifier::BOLD);
    canvas.write(value, &text, style);
    light_box(canvas, value, field.light(), None, theme);
    arrow(canvas, &mut columns, true);
    let scale = columns.next(SCALE_WIDTH);
    let values = field.values(settings);
    draw_steps(canvas, scale, &values, theme);
}

/// The scale's `values` as one bar, filled up to the one it has; a click on
/// a step sets it.
fn draw_steps(canvas: &mut Canvas<'_>, scale: Rect, values: &[Value], theme: &ThemePalette) {
    let count = saturate_u16(values.len()).max(1);
    let end_of = |step: u16| scale.x + scale.width * step / count;
    let steps = values.iter().position(|value| value.chosen);
    let filled = Segment {
        fraction: steps.map_or(0, |at| at + 1).to_f64_lossy() / f64::from(count),
        color: theme.primary,
    };
    draw_bar(canvas, scale, &Fill::Shares(vec![filled]), theme);
    for (step, value) in (0..).zip(values) {
        let place = Rect {
            x: end_of(step),
            width: end_of(step + 1) - end_of(step),
            ..scale
        };
        canvas.hit(place, Hit::Set(value.sets.clone()));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use dgxtop_core::action::Stopping;
    use dgxtop_core::commands::{Setting, ViewKind};
    use dgxtop_core::view::ViewModel;

    use super::*;
    use crate::stage::{Screen, at_rest};
    use crate::state::UiState;
    use crate::test_fixtures;

    fn drawn(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Screen {
        at_rest(Rect::new(0, 0, size.0, size.1), |canvas| {
            let show = Show {
                model,
                ui,
                theme: ThemePalette::for_theme(ui.settings.theme),
            };
            draw(canvas, canvas.area(), &show);
        })
    }

    fn settings() -> ViewModel {
        test_fixtures::view_model(ViewKind::Settings, 1)
    }

    /// Each setting stands on a row of its own with what its value does, and
    /// each of its values is a place to click.
    #[test]
    fn a_row_tells_a_setting_and_what_it_does() {
        let ui = UiState::default();
        let screen = drawn(&settings(), &ui, (136, 38));
        for (index, field) in Field::all().enumerate() {
            let row = screen.row(screen.area_of(&Hit::Setting(index)).unwrap().y);
            assert!(row.contains(field.name()), "{row}");
            assert!(row.contains(&field.value(&ui.settings)), "{row}");
            assert!(row.contains(field.tells(&ui.settings)), "{row}");
            for value in field.values(&ui.settings) {
                assert!(screen.area_of(&Hit::Set(value.sets)).is_some(), "{row}");
            }
        }
        assert!(screen.contains("Data sources"));
        assert!(screen.contains(SAVED));
    }

    /// A short screen scrolls to the row under the cursor; the sources stand
    /// under the form only where there is room.
    #[test]
    fn a_short_screen_scrolls() {
        let last = Entry::all().count() - 1;
        let ui = UiState {
            setting: last,
            ..UiState::default()
        };
        let screen = drawn(&settings(), &ui, (100, 10));
        assert!(screen.contains("GPU Processes"), "{}", screen.text());
        assert!(!screen.contains("Theme") && !screen.contains("Data sources"));
        let row = screen.row(screen.area_of(&Hit::Setting(last)).unwrap().y);
        assert!(row.contains(SELECTION_MARKER), "{row}");
    }

    /// What an option of the command line holds says so, and trouble with
    /// the file comes first.
    #[test]
    fn what_is_not_as_usual_is_told() {
        let mut model = settings();
        model.held.theme = true;
        model.settings_trouble = Some("config.json could not be written".into());
        let mut ui = UiState::default();
        ui.settings
            .change(&Setting::Stopping(Stopping::Never), Duration::ZERO);
        let screen = drawn(&model, &ui, (136, 38));
        assert!(screen.row(1).contains("config.json could not be written"));
        assert!(!screen.contains(SAVED));
        assert!(screen.contains(HELD));
        assert!(screen.contains("read-only: K and F9 end nothing"));
    }
}
