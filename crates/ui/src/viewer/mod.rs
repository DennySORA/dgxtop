//! What stands on the screen: the header, the lasting warnings, a view or
//! the live view, the footer, and above them what is said and asked.
//!
//! It is drawn from the readings and the state of the interface alone, once
//! for each change of them.

mod footer;
mod header;
mod isolation;
mod live;
mod messages;
mod notes;
mod overview;

use dgxtop_core::commands::ViewKind;
use dgxtop_core::view::{CellState, MetricCell, ViewModel};
use ratatui::layout::Rect;

pub(crate) use isolation::is_drawing;

use crate::modules::{Show, gpu, history, settings};
use crate::scene::Canvas;
use crate::stage::Place;
use crate::state::{Live, Mode, UiState};
use crate::theme::ThemePalette;
use crate::views::Tab;
use header::Header;

/// The smallest screen a view is drawn on, in columns and rows.
const SMALLEST: (u16, u16) = (40, 10);
/// The smallest the Overview's panels are drawn on; below it the live view
/// says the same in fewer words.
const SMALLEST_OVERVIEW: (u16, u16) = (80, 24);

/// What a screen is drawn from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Input<'a> {
    /// `None` until the first readings come.
    pub model: Option<&'a ViewModel>,
    pub ui: &'a UiState,
    /// How long ago they came.
    pub age_ms: u64,
}

/// Draws the screen; where it is, for the stage to glide from and to.
pub(crate) fn draw(canvas: &mut Canvas<'_>, input: &Input<'_>) -> Option<Place> {
    let area = canvas.area();
    let ui = input.ui;
    let theme = input
        .model
        .map_or_else(ThemePalette::dark, ThemePalette::for_model);
    let ground = theme.text_style().bg(theme.ground.into());
    canvas.buffer_mut().set_style(area, ground);
    if !fits(area, SMALLEST) {
        notes::draw_too_small(canvas, area, ui, theme);
        return None;
    }
    let Some(model) = input.model else {
        notes::draw_waiting(canvas, area, theme);
        footer::draw(canvas, last_row(area), (ui, None), theme);
        return None;
    };
    let show = Show { model, ui, theme };
    let overview = model.session.view == ViewKind::Overview;
    let live = overview && (ui.live != Live::Off || !fits(area, SMALLEST_OVERVIEW));
    let place = if live {
        live::draw(canvas, &show)
    } else {
        draw_view(canvas, input.age_ms, &show)
    };
    let question = match &ui.mode {
        Mode::Asking(question) => Some(question),
        Mode::Normal | Mode::Filter => None,
    };
    if question.is_some() {
        canvas.cover();
    }
    messages::draw_notices(canvas, place.body, &ui.notices, theme);
    if let Some(question) = question {
        messages::draw_question(canvas, place.body, question, theme);
    }
    if !live {
        footer::draw(canvas, last_row(area), (ui, Some(model)), theme);
    }
    Some(place)
}

const fn fits(area: Rect, (columns, rows): (u16, u16)) -> bool {
    area.width >= columns && area.height >= rows
}

const fn last_row(area: Rect) -> Rect {
    Rect::new(area.x, area.bottom() - 1, area.width, 1)
}

/// The tab shown between the header and the footer.
fn draw_view(canvas: &mut Canvas<'_>, age_ms: u64, show: &Show<'_>) -> Place {
    let area = canvas.area();
    let (model, theme) = (show.model, show.theme);
    let tab = Tab::of(model.session.view, show.ui.history.page);
    canvas.shows(tab);
    let header = Header { model, tab, age_ms };
    header.draw(canvas, Rect { height: 1, ..area }, theme);
    let under = Rect {
        y: area.y + 1,
        height: area.height - 2,
        ..area
    };
    let body = messages::draw_warnings(canvas, under, show);
    let draw = match tab {
        Tab::Overview => overview::draw,
        Tab::Gpu => gpu::draw_view,
        Tab::OverviewHistory | Tab::GpuHistory | Tab::ProcessHistory => history::draw,
        Tab::Settings => settings::draw,
    };
    isolation::draw(canvas, body, tab.title(), theme, |canvas| {
        draw(canvas, body, show);
    });
    Place {
        tab: tab.number(),
        body: under,
        ground: theme.ground,
    }
}

/// Whether what a view opens on has been read: shares and rates need a
/// second look at their counters, a GPU's values the driver's first answer.
pub(crate) fn is_read(model: &ViewModel) -> bool {
    let come = |cell: &MetricCell| {
        cell.value.is_some() || !matches!(cell.state, CellState::Warmup | CellState::Unavailable)
    };
    let (cpu, gpu) = (model.modules.cpu.as_deref(), model.modules.gpu.as_deref());
    cpu.is_none_or(|cpu| come(&cpu.total))
        && gpu.is_none_or(|gpu| gpu.cards.iter().all(|card| come(&card.utilization)))
}

#[cfg(test)]
mod tests;
