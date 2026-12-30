//! What went wrong with the machine (D-177, D-182, D-187): at the left each
//! trouble of the page's class once, the latest first, equal ones that came
//! one after the other as one row; at the right what is known of the one
//! under the cursor. Below the list stands on which days they came. Opened,
//! a trouble has the whole page to itself.

mod before;
mod days;
mod details;
mod list;

use crossterm::event::KeyCode;
use dgxtop_core::event::folds::Fold;
use dgxtop_core::event::{EventClass, EventKind};
use dgxtop_core::view::ViewModel;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use self::days::Days;
use self::details::Details;
use super::flow::{Flow, GAP, Part};
use super::sections::Section;
use super::strips::Heads;
use super::words::Told;
use crate::format::{clean, format_local_datetime};
use crate::modules::Show;
use crate::scene::{Canvas, Hit};
use crate::state::SystemPage;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{
    ARROWS_TURN, PAGE_KEYS_TURN, Tail, draw_empty_panel, draw_on_border, page_tails, split_columns,
};

/// From so many columns on the list and what is known of a trouble stand
/// beside each other.
const BESIDE_WIDTH: u16 = 104;
/// The list takes so much of the width, within these columns.
const LIST_SHARE: (u16, u16) = (3, 7);
const LEAST_LIST: u16 = 46;
const MOST_LIST: u16 = 84;
/// What the machine as a whole is called as a subject.
const MACHINE: &str = "machine";
/// How the names of services end.
const SERVICE: &str = ".service";
/// Below so many rows the list has them all.
const LEAST_FOR_BOTH: u16 = 14;
/// The rows a list keeps above its days.
const LEAST_ABOVE_DAYS: u16 = 14;

/// The rows that `page` lists, the latest first.
pub(crate) fn listed(model: &ViewModel, page: SystemPage) -> Vec<&Fold> {
    match page {
        SystemPage::Class(class) => model.events.rows(class).collect(),
        SystemPage::Load | SystemPage::Machine | SystemPage::Power | SystemPage::Timeline => {
            Vec::new()
        }
    }
}

/// The list of `class` and what is known of the one under the cursor.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    class: EventClass,
    show: &Show<'_>,
) -> Vec<Tail> {
    let state = &show.ui.system;
    let rows = listed(show.model, SystemPage::Class(class));
    let Some(at) = state.row_in(&rows) else {
        return draw_nothing(canvas, area, class, show);
    };
    let is_beside = area.width >= BESIDE_WIDTH;
    if state.is_open {
        let beside = <[Rect; 2]>::from(split_columns(area, area.width / 2));
        let columns = if is_beside { &beside[..] } else { &[area] };
        draw_details(canvas, area, columns, rows[at], show);
        return Vec::new();
    }
    let (left, right) = if is_beside {
        let (share, of) = LIST_SHARE;
        split_columns(area, (area.width * share / of).clamp(LEAST_LIST, MOST_LIST))
    } else if area.height < LEAST_FOR_BOTH {
        (area, Rect::default())
    } else {
        let needed = list::least_rows(rows.len());
        let height = needed.min(area.height * 2 / 5);
        let under = Rect {
            y: area.y + height + GAP,
            height: area.height - height - GAP,
            ..area
        };
        (Rect { height, ..area }, under)
    };
    draw_rows(canvas, left, (&rows, at), show);
    if !right.is_empty() {
        draw_details(canvas, right, &[right], rows[at], show);
    }
    Vec::new()
}

/// The list, and under it the days of what is on it: these take what the
/// list leaves, and of a long one so much that they still show.
fn draw_rows(canvas: &mut Canvas<'_>, area: Rect, (rows, at): (&[&Fold], usize), show: &Show<'_>) {
    let days = Days::of(rows, area.width, show);
    let (least, most) = days.heights();
    let needed = list::needed_rows(rows, show.model.utc_offset_s);
    let height = area.height.saturating_sub(needed + GAP);
    let height = height.clamp(least, most);
    if area.height < height + GAP + LEAST_ABOVE_DAYS {
        list::draw(canvas, area, (rows, at), show);
        return;
    }
    let list = Rect {
        height: area.height - height - GAP,
        ..area
    };
    let under = Rect {
        y: list.bottom() + GAP,
        height,
        ..area
    };
    list::draw(canvas, list, (rows, at), show);
    let view = &show.model.events;
    let picked = show.ui.system.occurrence_in(rows[at], view);
    let picked = view.member(rows[at], picked).map(|problem| problem.last_ms);
    days.draw(canvas, under, picked, show);
}

/// Draws what is known of `row` into `columns`, the page of it that shows;
/// what does not fill them stands in one as wide as `area`.
fn draw_details(
    canvas: &mut Canvas<'_>,
    area: Rect,
    columns: &[Rect],
    row: &Fold,
    show: &Show<'_>,
) {
    let width = columns.iter().map(|column| column.width).min();
    let Some(details) = Details::of(row, show, width.unwrap_or(0)) else {
        return;
    };
    let ticks = details.ticks();
    let heads = Heads {
        now: "last",
        most: "reached",
        ticks: &ticks,
        // The whole time around it is on the timeline.
        hit: |_| Hit::Key(KeyCode::Char('t')),
        ..Heads::of_the_system()
    };
    let column = columns.first().copied().unwrap_or(area);
    let flow = Flow::new(details.parts(), column, columns.len());
    if columns.len() > 1 && !flow.fills_a_page() {
        return draw_details(canvas, area, &[area], row, show);
    }
    canvas.hit(area, Hit::Details);
    let count = flow.pages().max(1);
    let page = show.ui.page().min(count - 1);
    flow.draw(canvas, columns, page, &heads, show.theme);
    canvas.pages(page, count - 1 - page);
    // Along the list go the arrows, along what is opened too.
    let keys = if show.ui.system.is_open {
        ARROWS_TURN
    } else {
        PAGE_KEYS_TURN
    };
    let tails = page_tails((page, count), Vec::new(), "part", keys);
    if let Some(last) = columns.last() {
        let inside = Rect {
            x: last.x + 1,
            width: last.width.saturating_sub(2),
            height: last.height.saturating_sub(1),
            ..*last
        };
        draw_on_border(canvas, inside, &tails, show.theme);
    }
}

/// What a page looked for, where it found none of it; or why it could not
/// look.
fn draw_nothing(
    canvas: &mut Canvas<'_>,
    area: Rect,
    class: EventClass,
    show: &Show<'_>,
) -> Vec<Tail> {
    let (theme, view) = (show.theme, &show.model.events);
    let not_yet = (!view.is_ready).then_some("reading the system's journal");
    if let Some(why) = view.trouble.as_deref().or(not_yet) {
        draw_empty_panel(canvas, area, "What happened", why, theme);
        return Vec::new();
    }
    let good = Style::new().fg(theme.success).add_modifier(Modifier::BOLD);
    let mut section = Section::new(vec![Span::styled("Nothing found", good)], area.width);
    let far = "nothing of this kind went wrong as far back as the system's journal goes";
    section.row(vec![Span::styled(far, theme.text_style())]);
    // A restart is told of with the others and is no trouble.
    let kinds = EventKind::ALL.iter();
    let kinds = kinds.filter(|kind| kind.class() == class && **kind != EventKind::Restart);
    let widest = kinds.clone().map(|kind| kind.title().len()).max();
    let widest = widest.unwrap_or(0);
    for kind in kinds {
        let lead = vec![
            Span::styled("✓ ", good),
            theme.value(format!("{:widest$}  ", kind.title())),
        ];
        // Its words are in no color: none of it happened.
        section.told(lead, &Told::plain(kind.meaning(), theme.label_style()));
    }
    let flow = Flow::new(vec![Part::Words(section)], area, 1);
    let count = flow.pages().max(1);
    let page = show.ui.page().min(count - 1);
    canvas.pages(page, count - 1 - page);
    flow.draw(canvas, &[area], page, &Heads::of_the_system(), theme);
    page_tails((page, count), Vec::new(), "part", PAGE_KEYS_TURN)
}

/// Red for what stopped or broke something, amber for the rest.
pub(super) const fn kind_color(kind: EventKind, theme: &ThemePalette) -> Color {
    if kind.is_serious() {
        theme.danger
    } else {
        theme.warning
    }
}

/// The columns of the longest title among `troubles` that has a name after
/// it: the names of a list stand under each other.
pub(super) fn titles_width<'a>(troubles: impl Iterator<Item = (EventKind, &'a str)>) -> usize {
    let named = troubles.filter(|(_, subject)| *subject != MACHINE);
    let widths = named.map(|(kind, _)| kind.title().len());
    widths.max().unwrap_or(0)
}

/// What a trouble happened to, in its color, two blanks behind the longest
/// of the `titles`; `None` where that is the machine as a whole.
pub(super) fn subject_of(
    kind: EventKind,
    subject: &str,
    titles: usize,
    theme: &ThemePalette,
) -> Option<Span<'static>> {
    let mut subject = clean(subject);
    if subject == MACHINE {
        return None;
    }
    let color = if kind.class() == EventClass::Programs {
        theme.subject_color(Subject::Software)
    } else {
        theme.part_color(&subject)
    };
    // The kind says what it is.
    if kind == EventKind::ServiceFailure && subject.ends_with(SERVICE) {
        subject.truncate(subject.len() - SERVICE.len());
    }
    let gap = titles.saturating_sub(kind.title().len()) + 2;
    let subject = format!("{:gap$}{subject}", "");
    Some(Span::styled(subject, Style::new().fg(color)))
}

pub(super) const fn utc_ns(at_ms: i64) -> i64 {
    at_ms.saturating_mul(1_000_000)
}

pub(super) fn timestamp(ms: i64, offset_s: i32) -> String {
    let time = format_local_datetime(utc_ns(ms), offset_s);
    format!("{time}.{:03}", ms.rem_euclid(1_000))
}

/// `at_ms` in whole days on the local calendar.
fn day_of(at_ms: i64, offset_s: i32) -> i64 {
    (at_ms + i64::from(offset_s) * 1_000).div_euclid(dgxtop_core::event::timeline::DAY_MS)
}

#[cfg(test)]
mod tests;
