//! What went wrong with the machine, on the System view (D-177, D-182): each
//! trouble once, on the page of its class, and under the list, or alone when
//! opened, what is known of the one under the cursor. The first page lists
//! those of the last days above the machine itself.

mod details;

use dgxtop_core::event::clues::suspects;
use dgxtop_core::event::problems::Problem;
use dgxtop_core::event::{Event, EventKind, EventsView, Logged};
use dgxtop_core::view::ViewModel;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use self::details::Details;
pub(super) use self::details::FIGURES;
use super::Show;
use crate::format::{clean, counted, format_local_datetime, format_local_short};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::SystemPage;
use crate::theme::ThemePalette;
use crate::widgets::{
    Column, RowCursor, Table, TableCell, Tail, Window, draw_divider, light_row, say,
};

/// The keys of the list and of an opened event, the fullest first.
pub(super) const MACHINE_KEYS: &[&str] = &[
    "h/l/←/→ page · j/k/↑/↓ select · Enter open · p power · t timeline · y copy · e export",
    "h/l page · j/k select · Enter open · p power · t timeline · y copy · e export",
    "←/→ page · Enter open · p power · t timeline · e export",
    "Enter open · p power · t timeline",
    "Enter open · p power",
    "Enter open",
];
pub(super) const POWER_LIST_KEYS: &[&str] = &[
    "h/l/←/→ page · j/k/↑/↓ select · Enter open · p samples · t timeline · y copy · e export",
    "←/→ page · Enter open · p samples · t timeline · y copy · e export",
    "Enter open · p samples · t timeline",
    "Enter open · p samples",
    "Enter open",
];
pub(super) const POWER_OPENED_KEYS: &[&str] = &[
    "Enter back · p samples · t timeline · y copy · e export",
    "Enter back · p samples · t timeline",
    "Enter back · p samples",
    "Enter back",
];
pub(super) const LIST_KEYS: &[&str] = &[
    "h/l/←/→ page · j/k/↑/↓ select · Enter open · t timeline · y copy · e export",
    "h/l page · j/k select · Enter open · t timeline · y copy · e export",
    "←/→ page · Enter open · t timeline · e export",
    "Enter open · t timeline",
    "Enter open",
];
pub(super) const OPENED_KEYS: &[&str] = &[
    "Enter back · t timeline · y copy · e export",
    "Enter back · t timeline",
    "Enter back",
];

const COLUMNS: [Column; 5] = [
    Column::left("LAST", 11, 250),
    Column::left("WHAT", 12, 240).prefer(21),
    Column::left("OF", 8, 230).flexible(),
    Column::right("TIMES", 5, 120),
    Column::left("FIRST", 11, 100),
];
/// Stands before what NVIDIA's driver reported or stood in.
const OF_THE_DRIVER: &str = "◆ ";
const OF_OTHERS: &str = "  ";
/// Below so many rows the list has them all.
const LEAST_FOR_BOTH: u16 = 11;
/// Of the first page the findings take one row in so many, and no more or
/// less rows than these.
const FINDINGS_SHARE: u16 = 6;
const LEAST_FINDINGS: u16 = 2;
const MOST_FINDINGS: u16 = 6;

/// The troubles that `page` lists: on the first one those of the last days,
/// the gravest first, on the others the latest first.
pub(crate) fn listed(model: &ViewModel, page: SystemPage) -> Vec<&Problem> {
    match page {
        SystemPage::Machine => model.events.findings(model.now_ms),
        SystemPage::Timeline | SystemPage::Power => Vec::new(),
        SystemPage::Class(class) => model.events.of(class).collect(),
    }
}

/// The list of a page and what is known of the one under the cursor.
pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let state = &show.ui.system;
    let view = &*show.model.events;
    let problems = listed(show.model, state.page);
    let found = state.row_in(&problems);
    let Some((at, page)) = found.and_then(|at| {
        let details = Details::of(problems[at], show, usize::from(area.width))?;
        Some((at, details))
    }) else {
        let nothing = "nothing of this kind went wrong as far back as the system's journal goes";
        say(canvas, area, &why_nothing(view, nothing), theme);
        return;
    };
    if state.is_open {
        page.draw_pages(canvas, area, show.ui.page());
        return;
    }
    let mut rows = RowCursor::new(area);
    let details = page.rows(false);
    let needed = saturate_u16(problems.len()) + 1;
    let list = if area.height < LEAST_FOR_BOTH {
        area.height
    } else {
        // What the details leave blank is the list's.
        let left = area.height.saturating_sub(saturate_u16(details.len()) + 1);
        needed.min(left.max(area.height * 2 / 5))
    };
    if let Some(list) = rows.take(list) {
        draw_list(canvas, list, (&problems, at), show);
    }
    let Some(divider) = rows.next_row() else {
        return;
    };
    let hidden = details.len().saturating_sub(usize::from(rows.remaining()));
    let hidden = (hidden > 0).then(|| format!("+{hidden} lines"));
    let keys = if hidden.is_some() { "Enter open" } else { "" };
    let notes = [legend(show.model, &problems), hidden];
    draw_divider(canvas, divider, &tails(notes, keys), theme);
    for detail in details {
        let Some(row) = rows.next_row() else { break };
        detail.draw(canvas, row, theme);
    }
}

/// Why a list is empty: the journal is not read yet, or cannot be.
fn why_nothing(view: &EventsView, nothing: &str) -> String {
    let nothing = if view.is_ready {
        nothing
    } else {
        "reading the system's journal"
    };
    view.trouble.clone().unwrap_or_else(|| nothing.to_owned())
}

/// What the last days brought, at the top of the first page and parted from
/// what follows: a few rows around the cursor, or one that says that there
/// is nothing.
pub(super) fn draw_findings(canvas: &mut Canvas<'_>, rows: &mut RowCursor, show: &Show<'_>) {
    let theme = show.theme;
    let view = &*show.model.events;
    let problems = listed(show.model, SystemPage::Machine);
    let Some(at) = show.ui.system.row_in(&problems) else {
        let Some(row) = rows.next_row() else { return };
        let words = why_nothing(view, "nothing suspicious in the last 7 days");
        let (mark, color) = match (&view.trouble, view.is_ready) {
            (Some(_), _) => ("! ", theme.warning),
            (None, true) => ("✓ ", theme.success),
            (None, false) => ("", theme.text_muted),
        };
        let line = [
            Span::styled(mark, Style::new().fg(color)),
            Span::styled(words, theme.label_style()),
        ];
        canvas.line(row, &Line::from_iter(line));
        return;
    };
    let count = saturate_u16(problems.len());
    let most = rows.remaining() / FINDINGS_SHARE;
    let shown = count.min(most.clamp(LEAST_FINDINGS, MOST_FINDINGS));
    if let Some(list) = rows.take(shown + 1) {
        draw_list(canvas, list, (&problems, at), show);
    }
    if let Some(divider) = rows.next_row() {
        let found = format!("{} in the last 7 days", counted(problems.len(), "finding"));
        let note = if shown < count {
            format!("{shown} of {found}")
        } else {
            found
        };
        let notes = [legend(show.model, &problems), Some(note)];
        draw_divider(canvas, divider, &tails(notes, ""), theme);
    }
}

/// What the mark of a row says, where one has it.
fn legend(model: &ViewModel, problems: &[&Problem]) -> Option<String> {
    let is_marked = |problem: &&&Problem| {
        let latest = model.events.latest(problem);
        latest.is_some_and(|logged| logged.event.is_of_the_driver(problem.kind))
    };
    let marked = problems.iter().find(is_marked);
    marked.map(|_| format!("{OF_THE_DRIVER}NVIDIA's driver"))
}

/// Both notes for a divider, the last alone where there is no room for more.
fn tails(notes: [Option<String>; 2], keys: &'static str) -> Vec<Tail> {
    let [_, last] = &notes;
    let last = last.clone();
    let both = notes.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let both = (!both.is_empty()).then_some(both);
    [both, last]
        .into_iter()
        .flatten()
        .map(|it| (it, keys))
        .collect()
}

fn draw_list(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (problems, at): (&[&Problem], usize),
    show: &Show<'_>,
) {
    let theme = show.theme;
    let table = Table::new(&COLUMNS, area.width, theme);
    let mut rows = RowCursor::new(area);
    if let Some(header) = rows.next_row() {
        table.draw_header(canvas, header, &[]);
    }
    let window = Window::around(Some(at), problems.len(), usize::from(rows.remaining()));
    for (index, problem) in problems.iter().enumerate().skip(window.first) {
        let Some(logged) = show.model.events.latest(problem) else {
            continue;
        };
        let Some(row) = rows.next_row() else { break };
        let cells = cells(problem, logged, show.model.utc_offset_s, theme);
        let highlight = (index == at).then(|| theme.chosen_style());
        table.draw_row(canvas, row, &cells, highlight);
        if index == at {
            light_row(canvas, row, "event", theme);
        }
        canvas.hit(row, Hit::Event(problem.number));
    }
}

fn cells(
    problem: &Problem,
    logged: &Logged,
    offset_s: i32,
    theme: &ThemePalette,
) -> [TableCell; COLUMNS.len()] {
    let kind = problem.kind;
    let time = |at_ms| format_local_short(utc_ns(at_ms), offset_s);
    // What happened once is told by when it began.
    let (last, times, first) = if problem.times > 1 {
        let times = format!("{}×", problem.times);
        (time(problem.last_ms), times, time(problem.first_ms))
    } else {
        (time(problem.first_ms), String::new(), String::new())
    };
    let mark = if logged.event.is_of_the_driver(kind) {
        (OF_THE_DRIVER.to_owned(), Some(theme.accent))
    } else {
        (OF_OTHERS.to_owned(), None)
    };
    let what = [mark, (kind.title().to_owned(), None)];
    [
        TableCell::new(last, theme.label_style()),
        TableCell::of_parts(what, Style::new().fg(kind_color(kind, theme))),
        TableCell::new(told(problem, logged), theme.text_style()),
        TableCell::new(times, theme.label_style()),
        TableCell::new(first, theme.muted_style()),
    ]
}

/// `sdb · it does not answer`, the subject only where the words leave it
/// out.
fn told(problem: &Problem, logged: &Logged) -> String {
    let Event {
        summary,
        clues,
        trace,
        ..
    } = &logged.event;
    let (subject, summary) = (clean(&problem.subject), clean(summary));
    if problem.kind == EventKind::SuddenStop {
        let suspect = suspects(clues).first().map(|(part, _)| part.words());
        return suspect.map_or_else(
            || summary.clone(),
            |part| format!("{summary} · suspect: {part}"),
        );
    }
    if trace.is_some() || summary.contains(&subject) {
        summary
    } else {
        format!("{subject} · {summary}")
    }
}

const fn kind_color(kind: EventKind, theme: &ThemePalette) -> Color {
    if kind.is_serious() {
        theme.danger
    } else {
        theme.warning
    }
}

pub(super) const fn utc_ns(at_ms: i64) -> i64 {
    at_ms.saturating_mul(1_000_000)
}

pub(super) fn timestamp(ms: i64, offset_s: i32) -> String {
    let time = format_local_datetime(utc_ns(ms), offset_s);
    format!("{time}.{:03}", ms.rem_euclid(1_000))
}

/// `GPU & driver 3`
pub(super) fn page_name(page: SystemPage, model: &ViewModel) -> String {
    let title = match page {
        SystemPage::Machine => return "Machine".to_owned(),
        SystemPage::Timeline => return "Timeline".to_owned(),
        SystemPage::Power => return "Power".to_owned(),
        SystemPage::Class(class) => class.title(),
    };
    match listed(model, page).len() {
        0 => title.to_owned(),
        count => format!("{title} {count}"),
    }
}

#[cfg(test)]
mod tests;
