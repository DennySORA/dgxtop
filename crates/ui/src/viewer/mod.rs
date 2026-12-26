//! What stands on the screen: the header, the lasting warnings, a view or
//! the live view, the footer, and above them what is said and asked.
//!
//! It is drawn from the readings and the state of the interface alone, once
//! for each change of them.

mod finished;
mod footer;
mod header;
mod isolation;
mod live;
mod messages;
mod notes;
mod overview;

use dgxtop_core::view::{CellState, MetricCell, ViewModel};
use ratatui::layout::Rect;

use crate::modules::{Show, gpu, history, settings, system};
use crate::scene::Canvas;
use crate::stage::Place;
use crate::state::{Mode, UiState};
use crate::theme::ThemePalette;
use crate::views::Tab;
use header::Header;

/// The smallest screen a view is drawn on, in columns and rows.
const SMALLEST: (u16, u16) = (40, 10);
/// The smallest the Overview's panels are drawn on: the CPU, the memory and
/// the GPUs. Below it the live view says the same in fewer words.
const SMALLEST_OVERVIEW: (u16, u16) = (40, 14);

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
    let theme = ThemePalette::for_theme(ui.settings.theme);
    let ground = theme.text_style().bg(theme.ground.into());
    canvas.buffer_mut().set_style(area, ground);
    if !fits(area, SMALLEST) {
        notes::draw_too_small(canvas, area, ui, theme);
        return None;
    }
    let Some(model) = input.model else {
        notes::draw_waiting(canvas, area, theme);
        footer::draw(canvas, last_row(area), ui, theme);
        return None;
    };
    let show = Show { model, ui, theme };
    let overview = ui.shown.tab == Tab::Overview;
    let live = ui.shown.live || overview && !fits(area, SMALLEST_OVERVIEW);
    let place = if live {
        live::draw(canvas, &show)
    } else {
        draw_view(canvas, input.age_ms, &show)
    };
    let body = finished::draw(canvas, place.body, ui, theme);
    let question = match &ui.mode {
        Mode::Asking(question) => Some(question),
        Mode::Normal | Mode::Filter => None,
    };
    if question.is_some() {
        canvas.cover();
    }
    messages::draw_notices(canvas, body, &ui.notices, theme);
    if let Some(question) = question {
        messages::draw_question(canvas, place.body, question, theme);
    }
    if !live {
        footer::draw(canvas, last_row(area), ui, theme);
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
    let theme = show.theme;
    let tab = show.ui.shown.tab;
    canvas.shows(tab);
    let header = Header {
        show: *show,
        tab,
        age_ms,
    };
    header.draw(canvas, Rect { height: 1, ..area });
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
        Tab::System => system::draw,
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
