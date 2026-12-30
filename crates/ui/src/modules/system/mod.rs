//! The System view (D-167, D-177, D-187, D-192): how busy the machine was,
//! what goes on inside it and what went wrong with it, on pages of their own.
//! Every page has the same frame.
//!
//! - The row of pages, each with how many troubles wait on it in the color
//!   of how much they matter, and at its right the keys leading on. What is
//!   told on a page is told on no other.
//! - What the page draws at the left, what that means in words at the right,
//!   each in panels with a title in the color of its subject. Only a narrow
//!   screen has them under each other.
//!
//! The pages: the [`load`] of the machine, the [`machine`] itself, the
//! troubles of each class ([`events`]), its [`power`] and the [`timeline`] of
//! the last day.

pub(crate) mod events;
mod facts;
mod flow;
mod load;
mod machine;
mod power;
mod programs;
mod readings;
mod recorded;
mod sections;
mod snapshot;
mod strips;
mod time_row;
mod timeline;
mod words;

use dgxtop_core::event::folds::Urgency;
use dgxtop_core::view::ViewModel;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::Show;
use crate::scene::{Canvas, Hit};
use crate::state::SystemPage;
use crate::theme::ThemePalette;
use crate::widgets::{Choice, RowCursor, Tail, draw_choices};

/// The keys that lead to another page or act on all of them, the fullest
/// first. Those of the arrows stand last, over those of the row of times.
const PAGE_KEYS: [&str; 4] = [
    "e export · h/l/←/→ tab",
    "e export · ←/→ tab",
    "h/l/←/→ tab",
    "←/→ tab",
];

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let mut rows = RowCursor::new(area);
    let Some(row) = rows.next_row() else { return };
    let Some(body) = rows.rest() else { return };
    let tails = match show.ui.system.page {
        // Looked into, a stop's power has the page it was opened on.
        _ if show.ui.power.is_some() => power::draw(canvas, body, show),
        SystemPage::Load => load::draw(canvas, body, show),
        SystemPage::Machine => machine::draw(canvas, body, show),
        SystemPage::Class(class) => events::draw(canvas, body, class, show),
        SystemPage::Power => power::draw(canvas, body, show),
        SystemPage::Timeline => timeline::draw(canvas, body, show),
    };
    draw_pages(canvas, row, &tails, show);
}

/// ` Load  Machine  Crashes & hangs 4 …`, and at the right end which part of
/// a page shows, and the keys.
fn draw_pages(canvas: &mut Canvas<'_>, row: Rect, tails: &[Tail], show: &Show<'_>) {
    let theme = show.theme;
    let pages = SystemPage::ALL.into_iter().map(|page| Choice {
        text: page_name(page).to_owned(),
        chosen: page == show.ui.system.page,
        color: None,
        badge: badge(page, show.model, theme),
        hit: Hit::SystemPage(page),
    });
    // Room for the shortest word on which part of the page this is.
    let least = tails
        .last()
        .map_or(0, |(note, _)| time_row::end_width(note));
    let places = Rect {
        width: row.width.saturating_sub(least),
        ..row
    };
    let mut rest = draw_choices(canvas, places, "system", pages, theme);
    rest.width = row.right().saturating_sub(rest.x);
    // Which part of the page shows is told in fewer words before the keys
    // that lead to the other pages go, but it matters more than they do.
    let named = |(note, turn): &Tail| PAGE_KEYS.map(|keys| (note.clone(), joined(turn, keys)));
    let alone = tails
        .iter()
        .map(|(note, turn)| (note.clone(), (*turn).to_owned()));
    let mut fitting = tails
        .iter()
        .flat_map(named)
        .chain(alone)
        .chain(PAGE_KEYS.map(|keys| (String::new(), keys.to_owned())));
    fitting.find(|(note, keys)| {
        let note = (note.clone(), theme.text_dim);
        time_row::write_end(canvas, rest, (Some(&note), keys), theme)
    });
}

/// The keys of `turn`, then `keys`.
fn joined(turn: &str, keys: &str) -> String {
    let both = [turn, keys].into_iter().filter(|keys| !keys.is_empty());
    both.collect::<Vec<_>>().join(" · ")
}

/// What a page of the System view is called in the row of them.
pub(crate) const fn page_name(page: SystemPage) -> &'static str {
    match page {
        SystemPage::Load => "Load",
        SystemPage::Machine => "Machine",
        SystemPage::Class(class) => class.title(),
        SystemPage::Power => "Power",
        SystemPage::Timeline => "Timeline",
    }
}

/// How many rows wait on a page of troubles, in the color of the gravest
/// that is news; without any the page's name says enough.
fn badge(page: SystemPage, model: &ViewModel, theme: &ThemePalette) -> Option<(String, Color)> {
    let SystemPage::Class(class) = page else {
        return None;
    };
    let urgency = model.events.urgency(class, model.now_ms)?;
    let count = model.events.rows(class).count();
    Some((count.to_string(), urgency_color(urgency, theme)))
}

/// Red for a failure and amber for the rest while they are news, gray after.
const fn urgency_color(urgency: Urgency, theme: &ThemePalette) -> Color {
    match urgency {
        Urgency::Grave => theme.danger,
        Urgency::Recent => theme.warning,
        Urgency::Past => theme.text_muted,
    }
}
