//! Viewer composition: `LayoutEngine`, module registry,
//! chrome, banners, summary strip, help overlay and the `HitMap` of the frame.
//!
//! `Viewer::render` is pure presentation: it reads one immutable projection
//! and the redacted controller state, never performs I/O, never blocks and
//! never queries anything.

mod footer;
mod header;
mod hidden_banners;
mod hitmap;
mod isolation;
pub mod layout;
mod live;
mod messages;
mod notes;
mod summary;
mod ui_state;

use dgxtop_core::commands::ViewKind;
use dgxtop_core::identity::ModuleId;
use dgxtop_core::view::{CellState, MetricCell, ViewModel};
use ratatui::layout::Rect;
use ratatui::widgets::Clear;

pub use hidden_banners::HiddenBanners;
pub use hitmap::HitMap;
pub use isolation::in_isolated_render;
pub use layout::{SizeTier, size_tier};
pub use ui_state::{ModeView, Notice, UiState};

use crate::modules::PROCESSES_MODULE_ID;
use crate::num::saturate_u16;
use crate::registry::{
    DisplayContext, DisplayModuleManifest, ModuleRegistry, OverviewCell, Slot, detail_module_id,
};
use crate::scene::Canvas;
use crate::stage::Place;
use crate::theme::ThemePalette;
use header::Header;
use layout::{Candidate, LayoutRequest, Placement};

/// Upper bound of accessibility labels per frame.
const MAX_FRAME_LABELS: usize = 512;

/// Inputs of one frame.
#[derive(Debug, Clone, Copy)]
pub struct RenderInput<'a> {
    /// The active projection (`None` before the first one arrives).
    pub model: Option<&'a ViewModel>,
    pub ui: &'a UiState,
    /// Time since the projection was received (advances age text).
    pub projection_age_ms: u64,
}

/// What a frame produced besides cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameReport {
    pub tier: SizeTier,
    place: Option<Place>,
    pub hit_map: HitMap,
    pub accessibility_labels: Vec<String>,
    pub rendered_modules: Vec<String>,
    pub hidden_modules: Vec<String>,
    pub module_errors: Vec<String>,
    pub dropped_banners: usize,
}

impl FrameReport {
    const fn new(tier: SizeTier, frame_revision: u64) -> Self {
        Self {
            tier,
            place: None,
            hit_map: HitMap::new(frame_revision),
            accessibility_labels: Vec::new(),
            rendered_modules: Vec::new(),
            hidden_modules: Vec::new(),
            module_errors: Vec::new(),
            dropped_banners: 0,
        }
    }
}

/// The Viewer: registry + composition.
#[derive(Debug)]
pub struct Viewer {
    registry: ModuleRegistry,
    /// Module id stamped on chrome hit targets (tabs).
    chrome_id: Option<ModuleId>,
}

impl Viewer {
    #[must_use]
    pub fn new(registry: ModuleRegistry) -> Self {
        Self {
            registry,
            chrome_id: ModuleId::new("viewer").ok(),
        }
    }

    /// Viewer over the built-in modules.
    #[must_use]
    pub fn builtin() -> Self {
        Self::new(ModuleRegistry::builtin())
    }

    #[cfg(test)]
    pub const fn registry_mut(&mut self) -> &mut ModuleRegistry {
        &mut self.registry
    }

    /// Draws the view of `input`; where the screen is and what can be
    /// clicked on it.
    pub(crate) fn render(
        &self,
        canvas: &mut Canvas<'_>,
        input: &RenderInput<'_>,
    ) -> (Option<Place>, HitMap) {
        let report = self.report(canvas, input);
        (report.place, report.hit_map)
    }

    /// Draws the view of `input` and tells everything about the frame.
    fn report(&self, canvas: &mut Canvas<'_>, input: &RenderInput<'_>) -> FrameReport {
        let area = canvas.area();
        let theme = input
            .model
            .map_or_else(ThemePalette::dark, ThemePalette::for_model);
        canvas
            .buffer_mut()
            .set_style(area, theme.text_style().bg(theme.ground.into()));
        let tier = size_tier(area.width, area.height);
        let mut report =
            FrameReport::new(tier, input.model.map_or(0, |model| model.frame_revision));
        if tier == SizeTier::TooSmall {
            notes::draw_too_small(canvas, area, input.ui, theme);
        } else if let Some(model) = input.model {
            self.render_model(canvas, model, input, theme, &mut report);
        } else {
            notes::draw_waiting(canvas, area, theme);
            let row = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            footer::draw(canvas, row, input.ui, ViewKind::Overview, None, theme);
        }
        report
    }

    fn render_model(
        &self,
        canvas: &mut Canvas<'_>,
        model: &ViewModel,
        input: &RenderInput<'_>,
        theme: &'static ThemePalette,
        report: &mut FrameReport,
    ) {
        let area = canvas.area();
        let view = model.session.view;
        if input.ui.live && view == ViewKind::Overview {
            report.place = Some(live::draw(canvas, model, theme));
            messages::draw_notices(canvas, area, &input.ui.notices, theme);
            return;
        }
        let warnings =
            messages::warnings(model, &input.ui.hidden_banners, self.registry.warnings());
        let heights: Vec<u16> = warnings
            .iter()
            .map(|warning| warning.height(area.width))
            .collect();
        let overview = self.overview_candidates(model, input.ui);
        let detail = self.detail_candidate(view);
        let preferred = |index: usize, width: u16| {
            let module = self.registry.module_at(index)?;
            if is_folded(input.ui, module.manifest()) {
                return Some(FOLDED_ROWS);
            }
            let collapsed = (!is_expanded(input.ui, module.manifest()))
                .then(|| module.collapsed_rows(model, width, Slot::Overview))
                .flatten();
            collapsed.or_else(|| module.preferred_rows(model, width, Slot::Overview))
        };
        let plan = layout::plan(&LayoutRequest {
            area,
            view,
            banner_heights: &heights,
            overview: &overview,
            detail,
            summary_lines: saturate_u16(summary::summary_lines(model, theme, area.width).len()),
            preferred_rows: &preferred,
        });
        let history_page = ModuleId::new(crate::modules::HISTORY_MODULE_ID)
            .ok()
            .and_then(|history| input.ui.tabs.get(&history).copied())
            .unwrap_or(0);
        let tab = crate::views::Tab::of(view, history_page);
        let header = Header {
            model,
            tab,
            projection_age_ms: input.projection_age_ms,
            chrome_id: self.chrome_id.as_ref(),
        };
        header.draw(canvas, plan.header, theme, &mut report.hit_map);
        for (rect, warning) in plan.banners.iter().zip(&warnings) {
            warning.draw(canvas, *rect, theme);
        }
        if let Some(summary_area) = plan.summary {
            summary::render(canvas, summary_area, model, theme);
        }
        for placement in &plan.placements {
            self.render_placement(canvas, placement, model, input, theme, report);
        }
        if let Some(note) = plan.body_note {
            notes::draw_note(
                canvas,
                note,
                &self.body_note_text(view),
                theme.muted_style(),
            );
        }
        let interval = header::interval_text(model);
        footer::draw(canvas, plan.footer, input.ui, view, Some(&interval), theme);
        let body = Rect::new(
            area.x,
            plan.header.bottom(),
            area.width,
            plan.footer.y - plan.header.bottom(),
        );
        messages::draw_notices(canvas, body, &input.ui.notices, theme);
        messages::draw_question(canvas, body, input.ui, model, theme);
        report.place = tab.map(|tab| Place {
            tab: tab.number(),
            body,
            ground: theme.ground,
        });
        report.hidden_modules = plan
            .hidden
            .iter()
            .filter_map(|index| self.registry.module_at(*index))
            .map(|module| module.manifest().module_id.to_string())
            .collect();
        report.dropped_banners = plan.dropped_banners;
    }

    fn render_placement(
        &self,
        canvas: &mut Canvas<'_>,
        placement: &Placement,
        model: &ViewModel,
        input: &RenderInput<'_>,
        theme: &'static ThemePalette,
        report: &mut FrameReport,
    ) {
        let Some(module) = self.registry.module_at(placement.index) else {
            return;
        };
        let module_id = module.manifest().module_id.to_string();
        let context = DisplayContext {
            theme,
            viewport: canvas.area(),
            compact: placement.compact,
            slot: placement.slot,
            projection_age_ms: input.projection_age_ms,
            expanded: is_expanded(input.ui, module.manifest()),
            scroll: input
                .ui
                .scroll
                .get(&module.manifest().module_id)
                .copied()
                .unwrap_or(0),
            tab: input
                .ui
                .tabs
                .get(&module.manifest().module_id)
                .copied()
                .unwrap_or(0),
            offset: input
                .ui
                .offsets
                .get(&module.manifest().module_id)
                .copied()
                .unwrap_or(0),
            marked: std::sync::Arc::clone(&input.ui.marked),
            picked: input.ui.picks.get(&module.manifest().module_id).cloned(),
            folded: std::sync::Arc::clone(&input.ui.folded),
        };
        let outcome =
            isolation::render_isolated(|| module.render(&context, model, placement.area, canvas));
        match outcome {
            Ok(output) => {
                for target in output.hit_targets {
                    report.hit_map.push_clipped(target, placement.area);
                }
                let room = MAX_FRAME_LABELS.saturating_sub(report.accessibility_labels.len());
                report
                    .accessibility_labels
                    .extend(output.accessibility_labels.into_iter().take(room));
                report.rendered_modules.push(module_id);
            }
            Err(message) => {
                canvas.render_widget(Clear, placement.area);
                let title = &module.manifest().title;
                notes::draw_module_error(canvas, placement.area, title, &message, theme);
                report.module_errors.push(format!("{module_id}: {message}"));
            }
        }
    }

    fn overview_candidates(&self, model: &ViewModel, ui: &UiState) -> Vec<Candidate> {
        // The process table expanded takes the whole Overview (`z`, D-121).
        let zoomed = self.registry.iter().any(|module| {
            module.manifest().module_id.as_str() == PROCESSES_MODULE_ID
                && module_enabled(model, module.manifest())
                && is_expanded(ui, module.manifest())
        });
        self.registry
            .iter()
            .enumerate()
            .filter(|(_, module)| module.manifest().has_slot(Slot::Overview))
            .filter(|(_, module)| module_enabled(model, module.manifest()))
            .filter(|(_, module)| {
                !zoomed || module.manifest().module_id.as_str() == PROCESSES_MODULE_ID
            })
            .map(|(index, module)| {
                // A folded module keeps one row and gives the others the
                // rest (D-114).
                let folded = is_folded(ui, module.manifest());
                let base = candidate(index, module.manifest(), module.overview_cell());
                Candidate {
                    expanded: is_expanded(ui, module.manifest()),
                    folded,
                    min_rows: if folded { FOLDED_ROWS } else { base.min_rows },
                    ..base
                }
            })
            .collect()
    }

    fn detail_candidate(&self, view: ViewKind) -> Option<Candidate> {
        let module_id = detail_module_id(view)?;
        self.registry
            .iter()
            .enumerate()
            .find(|(_, module)| {
                module.manifest().module_id.as_str() == module_id
                    && module.manifest().has_slot(Slot::Detail)
            })
            .map(|(index, module)| candidate(index, module.manifest(), None))
    }

    fn body_note_text(&self, view: ViewKind) -> String {
        self.registry.detail_module_for(view).map_or_else(
            || {
                format!(
                    "no display module is registered for the {} view",
                    view.title()
                )
            },
            |module| {
                let manifest = module.manifest();
                format!(
                    "enlarge the terminal to show {} (the panel needs at least {}x{})",
                    view.title(),
                    manifest.min_columns,
                    manifest.min_rows
                )
            },
        )
    }
}

const fn candidate(
    index: usize,
    manifest: &DisplayModuleManifest,
    cell: Option<OverviewCell>,
) -> Candidate {
    Candidate {
        index,
        min_columns: manifest.min_columns,
        min_rows: manifest.min_rows,
        priority: manifest.priority,
        cell,
        expanded: false,
        folded: false,
    }
}

/// Rows a folded module keeps (D-114).
const FOLDED_ROWS: u16 = 1;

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

fn is_folded(ui: &UiState, manifest: &DisplayModuleManifest) -> bool {
    ui.folded.contains(manifest.module_id.as_str())
}

fn is_expanded(ui: &UiState, manifest: &DisplayModuleManifest) -> bool {
    ui.expanded.contains(&manifest.module_id)
}

/// Enabled modules come from the effective configuration in the projection;
/// an empty list (not yet known) falls back to the manifest default.
fn module_enabled(model: &ViewModel, manifest: &DisplayModuleManifest) -> bool {
    if model.enabled_modules.is_empty() {
        manifest.enabled_by_default
    } else {
        model.enabled_modules.contains(&manifest.module_id)
    }
}

#[cfg(test)]
mod tests;
