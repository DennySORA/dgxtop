//! Controller: input → typed intents, never side effects.
//!
//! Five parts: the `InputBackend` ([`crate::terminal::InputSource`]), the
//! [`keymap`], the context router (this module: mode/view/HitMap routing),
//! the command builder ([`session`] drafts + typed `CommandBody` values) and
//! the confirmation input ([`confirmation`]). The Controller validates only
//! syntax, length and key context; the Manager re-validates everything.
//! Selection is always sent as `ProcessKey`/entity identity with the frame
//! revision of the frame the user saw, never as a row index.

mod confirmation;
mod deletion;
mod filter;
mod folds;
mod history;
pub mod keymap;
mod navigation;
mod notices;
mod paging;
mod requests;
mod session;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use dgxtop_core::action::Signal;
use dgxtop_core::commands::{
    CommandBody, CommandEnvelope, CommandRejection, CommandResult, CommandStatus, ViewKind,
};
use dgxtop_core::errors::ErrorCode;
use dgxtop_core::identity::{EntityId, ModuleId, ProcessKey, SessionId};
use dgxtop_core::ports::SessionPort;
use dgxtop_core::view::{BannerLevel, ViewModel};

use crate::num::saturate_u16;

pub use confirmation::{ConfirmationInput, MAX_CONFIRMATION_TTL};
pub use filter::{FilterEdit, FilterEditError};
pub use keymap::{KeyAction, ModeKind};
pub use navigation::{INTERVAL_STEPS_MS, Movement};
pub use notices::MAX_NOTICES;
pub use session::SessionFields;

use confirmation::PrepareOutcome;
use notices::Notices;
use paging::PageStep;
use requests::{PendingRequests, RequestKind};
use session::SessionDrafts;

use crate::modules::folds::{FoldPlace, fold_at, fold_of};
use crate::modules::{
    CPU_MODULE_ID, GPU_MODULE_ID, HISTORY_MODULE_ID, MEMORY_MODULE_ID, PROCESSES_MODULE_ID,
};
use crate::registry::controls;
pub use crate::viewer::UiState;
use crate::viewer::{HiddenBanners, HitMap, ModeView};
use crate::views;

/// Lines a module's scrollable part may be scrolled past its start.
const MAX_MODULE_SCROLL: u16 = 64;
/// Page size for list views without a measured table.
const DEFAULT_PAGE: u32 = 10;
/// A seek toward an off-window target gives up after this long without
/// progress (each re-centred projection that advances it refreshes it).
const SEEK_TTL: Duration = Duration::from_secs(5);
/// Upper bound of automatic seek steps (one per projection).
const MAX_SEEK_STEPS: u16 = 512;

/// Where commands go: the Manager's session queue (non-blocking).
pub trait CommandSink {
    fn session_id(&self) -> &SessionId;
    /// `Ok` means accepted (never "completed"); a full queue is `Busy`.
    ///
    /// # Errors
    ///
    /// Returns a `CommandRejection` when the command is refused before it is
    /// queued; its code says why.
    fn submit(&self, command: CommandEnvelope) -> Result<(), CommandRejection>;
}

impl<T: SessionPort + ?Sized> CommandSink for T {
    fn session_id(&self) -> &SessionId {
        SessionPort::session_id(self)
    }

    fn submit(&self, command: CommandEnvelope) -> Result<(), CommandRejection> {
        SessionPort::submit(self, command)
    }
}

/// Facts the router needs about what is on screen.
#[derive(Debug, Clone, Copy)]
pub struct ControllerContext<'a> {
    /// The projection drawn in the last frame (what the user sees).
    pub model: Option<&'a ViewModel>,
    /// `HitMap` of the last rendered frame.
    pub hit_map: &'a HitMap,
    /// Revision of the last rendered projection (sent with session updates).
    pub frame_revision: u64,
    /// Loop clock.
    pub now: Duration,
    /// When the active projection was received (loop clock).
    pub projection_received_at: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InputMode {
    Normal,
    Filter(FilterEdit),
    /// Asking to delete these ended runs from the Process History (D-108),
    /// or every one the filter keeps (D-128); `running` runs stay.
    ConfirmDelete {
        runs: deletion::RunSet,
        running: usize,
    },
}

/// A selection move whose target lies outside the projected window.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessSeek {
    requested: ProcessKey,
    requested_index: u32,
    goal: Option<u32>,
    steps: u16,
    view: ViewKind,
    started_at: Duration,
}

/// The Controller.
#[derive(Debug)]
pub struct Controller {
    mode: InputMode,
    confirmation: ConfirmationInput,
    drafts: SessionDrafts,
    seek: Option<ProcessSeek>,
    requests: PendingRequests,
    notices: Notices,
    quit: bool,
    version: u64,
    busy_notified: bool,
    /// The tab the live view was opened from, while it covers the screen
    /// (D-161).
    live: Option<views::Tab>,
    /// Collapsible modules the user expanded (presentation only).
    expanded: BTreeSet<ModuleId>,
    /// How far the user scrolled each module's scrollable part (D-70).
    scroll: BTreeMap<ModuleId, u16>,
    /// Each module's inner tab (D-72).
    tabs: BTreeMap<ModuleId, u8>,
    /// How far each module's page is scrolled down (D-107).
    offsets: BTreeMap<ModuleId, u16>,
    /// The runs marked in the Process History (D-108).
    marked: BTreeSet<ProcessKey>,
    /// The filter under which `a` marked every ended run, listed or not
    /// (D-128); `None` once the marks change one by one.
    marked_every: Option<String>,
    /// The entity picked in each module: the GPU History's GPU (D-107).
    picks: BTreeMap<ModuleId, EntityId>,
    /// The deletion of Process History runs being sent (D-108).
    deletion: Option<deletion::RunDeletion>,
    /// The panels folded away and their saving (D-114).
    folds: folds::Folds,
    /// A command line to copy with the next frame (D-76).
    clipboard: Option<String>,
    /// The banners hidden with `Esc` once known (D-147).
    hidden_banners: HiddenBanners,
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

fn current_view(context: &ControllerContext<'_>) -> ViewKind {
    context
        .model
        .map_or(ViewKind::Overview, |model| model.session.view)
}

fn rejection_text(what: &str, rejection: &CommandRejection) -> (BannerLevel, String) {
    if rejection.code == ErrorCode::Busy {
        (
            BannerLevel::Warning,
            format!("command queue busy: {what} was not sent; try again"),
        )
    } else {
        (
            BannerLevel::Error,
            format!(
                "{what} rejected: {} {}",
                rejection.code.as_str(),
                crate::format::clean(&rejection.message)
            ),
        )
    }
}

impl Controller {
    #[must_use]
    pub fn new() -> Self {
        Self {
            mode: InputMode::Normal,
            confirmation: ConfirmationInput::default(),
            drafts: SessionDrafts::default(),
            seek: None,
            requests: PendingRequests::default(),
            notices: Notices::default(),
            quit: false,
            version: 0,
            busy_notified: false,
            live: None,
            expanded: BTreeSet::new(),
            scroll: BTreeMap::new(),
            clipboard: None,
            tabs: BTreeMap::new(),
            offsets: BTreeMap::new(),
            marked: BTreeSet::new(),
            marked_every: None,
            picks: BTreeMap::new(),
            deletion: None,
            folds: folds::Folds::default(),
            hidden_banners: HiddenBanners::default(),
        }
    }

    /// The user asked to quit (`q` / `Ctrl-C`).
    #[must_use]
    pub const fn quit_requested(&self) -> bool {
        self.quit
    }

    /// Increments whenever something the Viewer shows changed.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Whether something on the screen ends or counts down by itself.
    #[must_use]
    pub fn is_timed(&self) -> bool {
        !self.notices.is_empty() || !self.confirmation.is_idle()
    }

    const fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// Adds a notice (also used by the runner for output problems).
    pub fn notify(&mut self, level: BannerLevel, text: impl Into<String>, now: Duration) {
        self.notices.push(level, text, now);
        self.bump();
    }

    /// Current input mode. A signal waiting for its token already takes
    /// its answer (D-109).
    #[must_use]
    pub const fn mode(&self) -> ModeKind {
        if self.confirmation.is_active() || self.confirmation.is_awaiting() {
            return ModeKind::Confirm;
        }
        match self.mode {
            InputMode::Normal => ModeKind::Normal,
            InputMode::Filter(_) => ModeKind::Filter,
            InputMode::ConfirmDelete { .. } => ModeKind::Confirm,
        }
    }

    /// Redacted state for the Viewer (never contains the token).
    #[must_use]
    pub fn ui_state(&self, now: Duration) -> UiState {
        let mode = match (self.confirmation.summary(now), &self.mode) {
            (Some(summary), _) => ModeView::Confirm {
                target: summary.target,
                signal: summary.signal,
                remaining_ms: Some(
                    u64::try_from(summary.remaining.as_millis()).unwrap_or(u64::MAX),
                ),
            },
            (None, InputMode::Filter(edit)) => ModeView::Filter {
                buffer: edit.text().to_owned(),
                cursor: edit.cursor(),
            },
            (None, InputMode::ConfirmDelete { runs, running }) => ModeView::ConfirmDelete {
                runs: runs.len(),
                running: *running,
                every: matches!(runs, deletion::RunSet::Every { .. }),
            },
            (None, InputMode::Normal) => ModeView::Normal,
        };
        UiState {
            mode,
            notices: self.notices.visible(),
            awaiting_confirmation: self.confirmation.is_awaiting(),
            early_answer: self.confirmation.early_answer(),
            live: self.live.is_some(),
            expanded: self.expanded.clone(),
            scroll: self.scroll.clone(),
            tabs: self.tabs.clone(),
            offsets: self.offsets.clone(),
            marked: std::sync::Arc::new(self.marked.clone()),
            picks: self.picks.clone(),
            folded: std::sync::Arc::new(self.folds.shown().clone()),
            hidden_banners: std::sync::Arc::new(self.hidden_banners.clone()),
        }
    }

    /// Routes one input event.
    pub fn handle_event<S: CommandSink + ?Sized>(
        &mut self,
        event: &Event,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        match event {
            Event::Key(key) => self.handle_key(key, context, sink),
            Event::Mouse(mouse) => self.handle_mouse(*mouse, context),
            Event::Paste(text) => self.paste(text, context.now),
            Event::FocusGained | Event::FocusLost | Event::Resize(..) => {}
        }
    }

    /// End of an input batch: submits the coalesced session update and the
    /// folds still to save (D-114).
    pub fn finish_input_batch<S: CommandSink + ?Sized>(
        &mut self,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        self.flush_staged(context, sink);
        self.save_folds(context, sink);
    }

    /// Housekeeping on the loop clock (notices, token and request expiry).
    pub fn tick(&mut self, now: Duration) {
        if self.notices.expire(now) {
            self.bump();
        }
        let was_active = self.confirmation.is_active();
        let was_awaiting = self.confirmation.is_awaiting();
        if self.confirmation.expire(now) {
            self.notify(
                BannerLevel::Warning,
                "confirmation expired; nothing was sent",
                now,
            );
        } else if was_awaiting && self.confirmation.is_idle() {
            self.notify(
                BannerLevel::Warning,
                "no answer to the terminate request; nothing was sent",
                now,
            );
        } else if was_active && !self.confirmation.is_active() {
            self.bump();
        }
        self.requests.expire(now);
        self.expire_deletion(now);
    }

    fn handle_key<S: CommandSink + ?Sized>(
        &mut self,
        key: &KeyEvent,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        let mode = self.mode();
        match keymap::resolve(key, mode, current_view(context)) {
            Some(action) => self.apply(action, context, sink),
            None if mode == ModeKind::Filter => self.edit_filter(key, context.now),
            None => {}
        }
    }

    fn apply<S: CommandSink + ?Sized>(
        &mut self,
        action: KeyAction,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        let view = current_view(context);
        if self.live.is_some() && !works_on_the_live_view(action) {
            return;
        }
        self.show_panels_for(action, view);
        match action {
            KeyAction::Quit => {
                self.quit = true;
                self.bump();
            }
            KeyAction::DismissNotices => self.dismiss(context),
            KeyAction::ToggleLive => self.toggle_live(view, context),
            KeyAction::ZoomProcesses => self.toggle_expanded_named(PROCESSES_MODULE_ID),
            KeyAction::MoveDown
            | KeyAction::MoveUp
            | KeyAction::PageDown
            | KeyAction::PageUp
            | KeyAction::First
            | KeyAction::Last => {
                self.navigate(movement_for(action, context), context);
            }
            KeyAction::ShowTab(target) => self.show_tab(target, context),
            KeyAction::NextView | KeyAction::PreviousView => {
                self.cycle_tab(action == KeyAction::NextView, view, context);
            }
            KeyAction::NextGpu | KeyAction::PreviousGpu => {
                self.navigate_gpu(one_row(action == KeyAction::NextGpu), context);
            }
            KeyAction::CycleGpuFilter => self.cycle_gpu_filter(context),
            KeyAction::StartFilter => self.start_filter(context),
            KeyAction::CycleSort => {
                self.reorder(context, |fields| fields.sort = fields.sort.next());
            }
            KeyAction::ToggleOrder => {
                self.reorder(context, |fields| fields.ascending = !fields.ascending);
            }
            KeyAction::FasterInterval => self.change_interval(true, context, sink),
            KeyAction::SlowerInterval => self.change_interval(false, context, sink),
            KeyAction::Terminate => self.prepare_signal(Signal::Sigterm, context, sink),
            KeyAction::Kill => self.prepare_signal(Signal::Sigkill, context, sink),
            KeyAction::Confirm => self.answer(true, context, sink),
            KeyAction::Cancel => self.answer(false, context, sink),
            KeyAction::NextHistoryBarSize => self.cycle_history_bar_size(true, context),
            KeyAction::PreviousHistoryBarSize => self.cycle_history_bar_size(false, context),
            KeyAction::ToggleModule => self.toggle_module(context, sink),
            KeyAction::ToggleCpuDetail => self.toggle_expanded_named(CPU_MODULE_ID),
            KeyAction::ScrollMemoryUp | KeyAction::ScrollMemoryDown => {
                if let Ok(memory) = ModuleId::new(MEMORY_MODULE_ID) {
                    self.scroll_module(memory, action == KeyAction::ScrollMemoryDown);
                }
            }
            // The GPU History: ↑/↓ pick the GPU (D-107, D-148).
            KeyAction::HistoryDown | KeyAction::HistoryUp
                if self.history_page() == views::GPU_HISTORY_PAGE =>
            {
                self.navigate_history_gpu(one_row(action == KeyAction::HistoryDown), context);
            }
            // Every page but the list scrolls: the Overview History has no
            // GPU to pick, so ↑/↓ scroll its panels as PgUp/PgDn do
            // (D-148), and g/G go to the first and the last panels of both
            // chart pages (D-107); an opened run's ↑/↓ and g/G turn its
            // charts' pages and never switch to another run (D-116).
            KeyAction::HistoryDown
            | KeyAction::HistoryUp
            | KeyAction::HistoryFirst
            | KeyAction::HistoryLast
                if self.history_page() != views::PROCESS_LIST_PAGE =>
            {
                if let Some(step) = PageStep::of_history_key(action) {
                    self.scroll_page(HISTORY_MODULE_ID, step, context);
                }
            }
            KeyAction::HistoryDown
            | KeyAction::HistoryUp
            | KeyAction::HistoryFirst
            | KeyAction::HistoryLast
            | KeyAction::HistoryOpen => {
                self.navigate_history(action, context);
            }
            KeyAction::HistoryMark => self.toggle_mark(context),
            KeyAction::HistoryMarkAll => self.toggle_mark_all(context),
            KeyAction::HistoryDelete => self.ask_delete(context),
            KeyAction::HistoryExpandCommand if self.history_page() == views::RUN_PAGE => {
                self.toggle_expanded_named(HISTORY_MODULE_ID);
            }
            KeyAction::HistoryExpandCommand => {}
            KeyAction::HistoryCopyCommand => self.copy_command(context),
            KeyAction::Fold(key) => self.toggle_fold(key, context, sink),
            KeyAction::UnfoldAll => self.unfold_all(context, sink),
            KeyAction::FilterApply => self.finish_filter(true, context),
            KeyAction::FilterClear => self.finish_filter(false, context),
        }
    }

    /// A key of one of the Overview's other panels shows them again first,
    /// so it never acts on a panel out of sight (D-121).
    fn show_panels_for(&mut self, action: KeyAction, view: ViewKind) {
        let acts_on_a_panel = matches!(
            action,
            KeyAction::ToggleCpuDetail
                | KeyAction::ScrollMemoryUp
                | KeyAction::ScrollMemoryDown
                | KeyAction::Fold(_)
                | KeyAction::UnfoldAll
        );
        if view == ViewKind::Overview && acts_on_a_panel && self.unzoom_processes() {
            self.bump();
        }
    }

    /// `Esc`: the notices, the banners and the marks go; with nothing else
    /// to dismiss, the Overview's panels come back (D-121).
    fn dismiss(&mut self, context: &ControllerContext<'_>) {
        let dismissed = self.notices.clear();
        if let Some(tab) = self.live {
            // The banners and marks of the views under it stay.
            if dismissed {
                self.bump();
            } else {
                self.show_tab(tab, context);
            }
            return;
        }
        let hidden = context
            .model
            .is_some_and(|model| self.hidden_banners.hide_all(&model.banners));
        let unmarked = self.clear_marks();
        if dismissed || hidden || unmarked || self.unzoom_processes() {
            self.bump();
        }
    }

    /// Covers the screen with the live view, which stands on the
    /// Overview's readings, or shows the tab it was opened from again.
    fn toggle_live(&mut self, view: ViewKind, context: &ControllerContext<'_>) {
        if let Some(tab) = self.live {
            self.show_tab(tab, context);
        } else {
            let from = self.requested_tab(view, context);
            self.show_tab(views::Tab::Overview, context);
            self.live = Some(from.unwrap_or(views::Tab::Overview));
        }
    }

    /// The tab of the view already requested, so bursts of keys advance.
    fn requested_tab(
        &mut self,
        view: ViewKind,
        context: &ControllerContext<'_>,
    ) -> Option<views::Tab> {
        let base = self
            .drafts
            .current(context.model, context.now)
            .map_or(view, |fields| fields.view);
        views::Tab::of(base, self.history_page())
    }

    fn cycle_tab(&mut self, forward: bool, view: ViewKind, context: &ControllerContext<'_>) {
        let current = self.requested_tab(view, context);
        let target = if forward {
            views::next_tab(current)
        } else {
            views::previous_tab(current)
        };
        self.show_tab(target, context);
    }

    /// Expands the module named `module_id`, or folds it back.
    fn toggle_expanded_named(&mut self, module_id: &str) {
        if let Ok(module) = ModuleId::new(module_id) {
            self.toggle_expanded(module);
        }
    }

    fn set_mode(&mut self, mode: InputMode) {
        if self.mode != mode {
            self.mode = mode;
            self.bump();
        }
    }

    /// Applies a change to the current session fields and stages it.
    fn update_fields(
        &mut self,
        context: &ControllerContext<'_>,
        change: impl FnOnce(&mut SessionFields),
    ) -> bool {
        let Some(mut fields) = self.drafts.current(context.model, context.now) else {
            return false;
        };
        let before = fields.clone();
        change(&mut fields);
        if fields == before {
            return false;
        }
        self.drafts.stage(fields);
        true
    }

    /// Sort/filter changes reorder the list: any seek toward an index stops.
    fn reorder(
        &mut self,
        context: &ControllerContext<'_>,
        change: impl FnOnce(&mut SessionFields),
    ) {
        if self.update_fields(context, change) {
            self.seek = None;
        }
    }

    /// Shows `tab`: its view and, for a history tab, its page (D-75); the
    /// process history keeps an open process open.
    fn show_tab(&mut self, tab: views::Tab, context: &ControllerContext<'_>) {
        self.live = None;
        // The processes shown alone are for a moment on the Overview (D-121).
        if tab.view() != ViewKind::Overview {
            self.unzoom_processes();
        }
        let page = self.history_page();
        match tab {
            views::Tab::OverviewHistory => self.set_history_page(views::OVERVIEW_HISTORY_PAGE),
            views::Tab::GpuHistory => self.set_history_page(views::GPU_HISTORY_PAGE),
            views::Tab::ProcessHistory if views::is_chart_page(page) => {
                self.set_history_page(views::PROCESS_LIST_PAGE);
            }
            _ => {}
        }
        self.bump();
        self.show_view(tab.view(), context);
    }

    /// Shows the history module's `page`; another page starts at its top
    /// (the module's offset scrolls the Overview History and the GPU
    /// History and turns a run's pages, D-107, D-112).
    fn set_history_page(&mut self, page: u8) {
        let Ok(history) = ModuleId::new(HISTORY_MODULE_ID) else {
            return;
        };
        if self.tabs.insert(history.clone(), page) != Some(page) {
            self.offsets.remove(&history);
        }
        self.bump();
    }

    /// An opened run shows from its first page.
    fn reset_run_page(&mut self) {
        if let Ok(history) = ModuleId::new(HISTORY_MODULE_ID)
            && self.offsets.remove(&history).is_some()
        {
            self.bump();
        }
    }

    /// The history module's page (`views::OVERVIEW_HISTORY_PAGE` until a
    /// tab or a key shows another).
    fn history_page(&self) -> u8 {
        ModuleId::new(HISTORY_MODULE_ID)
            .ok()
            .and_then(|history| self.tabs.get(&history).copied())
            .unwrap_or(0)
    }

    fn show_view(&mut self, view: ViewKind, context: &ControllerContext<'_>) {
        let Some(current) = self.drafts.current(context.model, context.now) else {
            return;
        };
        if current.view == view {
            return;
        }
        let fields = self.drafts.switch_view(&current, view);
        self.drafts.stage(fields);
        self.seek = None;
    }

    fn navigate(&mut self, movement: Movement, context: &ControllerContext<'_>) {
        match current_view(context) {
            ViewKind::Overview => self.navigate_processes(movement, context),
            // Pages of the GPU's sections; `←`/`→` pick the GPU (D-110).
            ViewKind::GpuDetail => {
                self.scroll_page(GPU_MODULE_ID, PageStep::of(movement), context);
            }
            ViewKind::Settings => self.navigate_modules(movement, context),
            // PgUp/PgDn scroll the bands of the Overview History and the
            // GPU History (D-107) and turn an opened run's pages (D-112,
            // D-116).
            ViewKind::History if self.history_page() != views::PROCESS_LIST_PAGE => {
                self.scroll_page(HISTORY_MODULE_ID, PageStep::of(movement), context);
            }
            // The retired views are never shown (D-91).
            ViewKind::History | ViewKind::Processes | ViewKind::Sources | ViewKind::Actions => {}
        }
    }

    fn navigate_processes(&mut self, movement: Movement, context: &ControllerContext<'_>) {
        let Some(processes) = context
            .model
            .and_then(|model| model.modules.processes.as_deref())
        else {
            return;
        };
        let view = current_view(context);
        let base = self
            .seek
            .as_ref()
            .filter(|seek| {
                seek.view == view && context.now.saturating_sub(seek.started_at) <= SEEK_TTL
            })
            .map(|seek| seek.goal.unwrap_or(seek.requested_index));
        let Some(step) = navigation::process_target(processes, base, movement) else {
            return;
        };
        let key = step.key.clone();
        self.update_fields(context, |fields| fields.selected_process = Some(key));
        self.seek = Some(ProcessSeek {
            requested: step.key,
            requested_index: step.index,
            goal: step.goal,
            steps: 0,
            view,
            started_at: context.now,
        });
    }

    fn select_entity(&mut self, context: &ControllerContext<'_>, entity: EntityId) {
        self.update_fields(context, |fields| fields.selected_entity_id = Some(entity));
    }

    fn navigate_gpu(&mut self, movement: Movement, context: &ControllerContext<'_>) {
        let Some(gpu) = context.model.and_then(|model| model.modules.gpu.as_deref()) else {
            return;
        };
        let ids: Vec<EntityId> = gpu
            .cards
            .iter()
            .map(|card| card.entity_id.clone())
            .collect();
        // Without a selection the detail view shows the first card.
        let current = self
            .drafts
            .current(context.model, context.now)
            .and_then(|fields| fields.selected_entity_id)
            .filter(|id| ids.contains(id))
            .or_else(|| gpu.selected.clone())
            .or_else(|| ids.first().cloned());
        if let Some(next) = navigation::step_list(&ids, current.as_ref(), movement) {
            self.select_entity(context, next);
        }
    }

    fn navigate_modules(&mut self, movement: Movement, context: &ControllerContext<'_>) {
        let Some(settings) = context
            .model
            .and_then(|model| model.modules.settings.as_deref())
        else {
            return;
        };
        let ids: Vec<EntityId> = settings
            .modules
            .iter()
            .filter_map(|(module_id, _)| EntityId::new(module_id.as_str()).ok())
            .collect();
        let current = self
            .drafts
            .current(context.model, context.now)
            .and_then(|fields| fields.selected_entity_id)
            .filter(|id| ids.contains(id));
        if let Some(next) = navigation::step_list(&ids, current.as_ref(), movement) {
            self.select_entity(context, next);
        }
    }

    fn cycle_gpu_filter(&mut self, context: &ControllerContext<'_>) {
        let Some(processes) = context
            .model
            .and_then(|model| model.modules.processes.as_deref())
        else {
            return;
        };
        let choices = processes.gpu_choices.clone();
        self.reorder(context, |fields| {
            fields.selected_entity_id =
                navigation::cycle_gpu_filter(&choices, fields.selected_entity_id.as_ref());
        });
    }

    /// `w`/`W` on the history view: the Overview History's bar size, or on
    /// an opened run the Process History's (D-77, D-78), each its own
    /// session field (D-80).
    fn cycle_history_bar_size(&mut self, forward: bool, context: &ControllerContext<'_>) {
        let on_run = self.history_page() == views::RUN_PAGE;
        self.update_fields(context, |fields| {
            if on_run {
                fields.process_bar = fields.process_bar.step(forward);
            } else {
                fields.overview_bar = fields.overview_bar.step_overview(forward);
            }
        });
    }

    /// `/`: a filter of the Overview's processes, or of the Process
    /// History's runs (D-113), which an opened run leaves for the list.
    fn start_filter(&mut self, context: &ControllerContext<'_>) {
        match current_view(context) {
            ViewKind::Overview => {}
            ViewKind::History if !views::is_chart_page(self.history_page()) => {
                self.set_history_page(views::PROCESS_LIST_PAGE);
            }
            _ => return,
        }
        let initial = self
            .drafts
            .current(context.model, context.now)
            .map_or_default(|fields| fields.filter);
        self.set_mode(InputMode::Filter(FilterEdit::new(&initial)));
    }

    fn finish_filter(&mut self, apply: bool, context: &ControllerContext<'_>) {
        let InputMode::Filter(edit) = std::mem::replace(&mut self.mode, InputMode::Normal) else {
            return;
        };
        self.bump();
        let text = if apply {
            edit.text().to_owned()
        } else {
            String::new()
        };
        let runs = current_view(context) == ViewKind::History;
        self.reorder(context, |fields| {
            fields.filter = text;
            // The run list starts at its first match.
            if runs {
                fields.selected_process = None;
            }
        });
        if runs && let Ok(history) = ModuleId::new(HISTORY_MODULE_ID) {
            self.scroll.insert(history, 0);
            // `a` marked every run another filter kept.
            self.marked_every = None;
        }
    }

    fn edit_filter(&mut self, key: &KeyEvent, now: Duration) {
        let InputMode::Filter(edit) = &mut self.mode else {
            return;
        };
        let control = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        // Readline's Ctrl keys stand in for the arrows, Home and End on a
        // keyboard without them.
        let code = match key.code {
            KeyCode::Char('b') if control => KeyCode::Left,
            KeyCode::Char('f') if control => KeyCode::Right,
            KeyCode::Char('a') if control => KeyCode::Home,
            KeyCode::Char('e') if control => KeyCode::End,
            code => code,
        };
        let outcome = match code {
            KeyCode::Char(character) if !control => edit.insert(character).map(|()| true),
            KeyCode::Backspace => {
                edit.backspace();
                Ok(true)
            }
            KeyCode::Delete => {
                edit.delete();
                Ok(true)
            }
            KeyCode::Left => {
                edit.left();
                Ok(true)
            }
            KeyCode::Right => {
                edit.right();
                Ok(true)
            }
            KeyCode::Home => {
                edit.home();
                Ok(true)
            }
            KeyCode::End => {
                edit.end();
                Ok(true)
            }
            _ => Ok(false),
        };
        match outcome {
            Ok(true) => self.bump(),
            Ok(false) => {}
            Err(error) => self.notify(BannerLevel::Warning, error.to_string(), now),
        }
    }

    fn paste(&mut self, text: &str, now: Duration) {
        let InputMode::Filter(edit) = &mut self.mode else {
            return;
        };
        let mut failure = None;
        for character in text.chars().filter(|character| !character.is_control()) {
            if let Err(error) = edit.insert(character) {
                failure = Some(error);
                break;
            }
        }
        self.bump();
        if let Some(error) = failure {
            self.notify(BannerLevel::Warning, error.to_string(), now);
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, context: &ControllerContext<'_>) {
        match self.mode() {
            ModeKind::Normal => {}
            // Confirmation and text entry ignore the mouse: a click must
            // never confirm or retarget anything.
            ModeKind::Confirm | ModeKind::Filter => return,
        }
        // The wheel over a module's scrollable part scrolls it; anywhere
        // else it moves the process selection.
        let scrollable = context
            .hit_map
            .hit(mouse.column, mouse.row)
            .filter(|target| target.control_id == controls::MODULE_SCROLL)
            .map(|target| target.module_id.clone());
        match (mouse.kind, scrollable) {
            (MouseEventKind::Down(MouseButton::Left), _) => {
                self.click(mouse.column, mouse.row, context);
            }
            (MouseEventKind::ScrollDown, Some(module)) => self.scroll_module(module, true),
            (MouseEventKind::ScrollUp, Some(module)) => self.scroll_module(module, false),
            (MouseEventKind::ScrollDown, None) => self.navigate(Movement::Down(1), context),
            (MouseEventKind::ScrollUp, None) => self.navigate(Movement::Up(1), context),
            _ => {}
        }
    }

    /// The process history (D-72, D-75, D-76): on the list `j`/`k` move the
    /// cursor over the runs and `g`/`G` to the top and the end (D-108);
    /// Enter opens or closes the run under it. The run under the cursor is
    /// the session's selection, so the Manager details it. An opened run's
    /// `j`/`k` and `g`/`G` turn its pages instead (D-116).
    fn navigate_history(&mut self, action: KeyAction, context: &ControllerContext<'_>) {
        let Ok(history) = ModuleId::new(HISTORY_MODULE_ID) else {
            return;
        };
        let tab = self.history_page();
        if views::is_chart_page(tab) {
            return;
        }
        let Some(runs) = context
            .model
            .and_then(|model| model.modules.process_history.as_deref())
        else {
            return;
        };
        let last = saturate_u16(runs.runs.len().saturating_sub(1));
        // The selection the session has or is about to have: a run that
        // starts later moves it down the list.
        let selected = self
            .drafts
            .current(context.model, context.now)
            .and_then(|fields| fields.selected_process);
        let scroll = self.scroll.get(&history).copied().unwrap_or(0);
        let cursor = selected
            .and_then(|key| runs.runs.iter().position(|run| run.key == key))
            .map_or_else(|| scroll.min(last), saturate_u16);
        let moved = match action {
            KeyAction::HistoryOpen => {
                self.set_history_page(if tab == views::PROCESS_LIST_PAGE {
                    views::RUN_PAGE
                } else {
                    views::PROCESS_LIST_PAGE
                });
                cursor
            }
            KeyAction::HistoryDown => cursor.saturating_add(1).min(last),
            KeyAction::HistoryUp => cursor.saturating_sub(1),
            KeyAction::HistoryFirst => 0,
            KeyAction::HistoryLast => last,
            _ => return,
        };
        if moved != cursor {
            self.reset_run_page();
        }
        self.scroll.insert(history, moved);
        self.bump();
        if let Some(run) = runs.runs.get(usize::from(moved)) {
            let key = run.key.clone();
            self.update_fields(context, |fields| fields.selected_process = Some(key));
        }
    }

    /// Queues the opened run's command line for the clipboard (D-76).
    fn copy_command(&mut self, context: &ControllerContext<'_>) {
        if self.history_page() != views::RUN_PAGE {
            return;
        }
        let command = context
            .model
            .and_then(|model| model.modules.process_history.as_deref())
            .and_then(|runs| runs.opened.as_ref())
            .map(|opened| opened.info.command.clone())
            .filter(|command| !command.is_empty());
        let (level, text) = match &command {
            Some(_) => (BannerLevel::Info, "command line copied to the clipboard"),
            None => (BannerLevel::Warning, "no command line to copy"),
        };
        self.notices.push(level, text, context.now);
        self.clipboard = command;
        self.bump();
    }

    /// The text to copy with the next frame, once.
    pub const fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// Scrolls a module's scrollable part one line (presentation only; the
    /// module clamps the offset to what it has).
    fn scroll_module(&mut self, module_id: ModuleId, down: bool) {
        let offset = self.scroll.entry(module_id).or_insert(0);
        *offset = if down {
            offset.saturating_add(1).min(MAX_MODULE_SCROLL)
        } else {
            offset.saturating_sub(1)
        };
        self.bump();
    }

    /// Resolves a click through the `HitMap` of the frame the user saw. The
    /// target carries the full identity drawn there, and the update is sent
    /// with that frame's revision, so a stale map can never be retargeted to
    /// whatever row occupies the position now; the Manager rejects it as
    /// `StaleView` if the frame is too old.
    fn click(&mut self, column: u16, row: u16, context: &ControllerContext<'_>) {
        let Some(target) = context.hit_map.hit(column, row).cloned() else {
            return;
        };
        if let Some(tab) = views::Tab::for_control(target.control_id) {
            self.show_tab(tab, context);
            return;
        }
        match target.control_id {
            controls::MODULE_TOGGLE => self.toggle_expanded(target.module_id),
            controls::PROCESS_ROW | controls::PROCESS_ROW_SELECTED => {
                if let Some(key) = target.process_key {
                    self.update_fields(context, |fields| fields.selected_process = Some(key));
                    self.seek = None;
                }
            }
            controls::GPU_CARD => {
                let Some(entity) = target.entity_id else {
                    return;
                };
                if current_view(context) == ViewKind::GpuDetail {
                    self.select_entity(context, entity);
                } else if let Some(current) = self.drafts.current(context.model, context.now) {
                    let mut fields = self.drafts.switch_view(&current, ViewKind::GpuDetail);
                    fields.selected_entity_id = Some(entity);
                    self.drafts.stage(fields);
                    self.seek = None;
                }
            }
            controls::SETTINGS_MODULE => {
                if let Some(entity) = target.entity_id {
                    self.select_entity(context, entity);
                }
            }
            controls::HISTORY_GPU => {
                if let Some(gpu) = target.entity_id {
                    self.pick_history_gpu(gpu);
                }
            }
            // A folded panel's row unfolds it; the input batch saves it.
            controls::PANEL_FOLD => {
                if let Some(panel) = target.entity_id.as_ref().and_then(|entity| {
                    dgxtop_core::view::FOLDABLE_PANELS
                        .iter()
                        .find(|panel| **panel == entity.as_str())
                }) {
                    self.folds.toggle(panel);
                    self.bump();
                }
            }
            _ => {}
        }
    }

    /// Brings the Overview's other panels back; whether the processes were
    /// shown alone (D-121).
    fn unzoom_processes(&mut self) -> bool {
        ModuleId::new(PROCESSES_MODULE_ID).is_ok_and(|processes| self.expanded.remove(&processes))
    }

    /// Expands a collapsed module or collapses an expanded one. A pure
    /// presentation toggle: nothing is sent to the Manager.
    fn toggle_expanded(&mut self, module_id: ModuleId) {
        if !self.expanded.remove(&module_id) {
            self.expanded.insert(module_id);
        }
        self.bump();
    }

    /// Submits a non-navigation command right away (never coalesced), after
    /// any staged navigation so causal order is kept.
    fn submit<S: CommandSink + ?Sized>(
        &mut self,
        body: CommandBody,
        kind: RequestKind,
        context: &ControllerContext<'_>,
        sink: &S,
    ) -> Option<u128> {
        self.flush_staged(context, sink);
        let name = body.name();
        let envelope = CommandEnvelope::new(sink.session_id().clone(), body);
        if let Err(error) = envelope.validate_syntax() {
            self.notify(
                BannerLevel::Error,
                format!("{name} not sent: {error}"),
                context.now,
            );
            return None;
        }
        let request_id = envelope.request_id.as_u128();
        match sink.submit(envelope) {
            Ok(()) => {
                self.requests.track(request_id, kind, context.now);
                Some(request_id)
            }
            Err(rejection) => {
                let (level, text) = rejection_text(name, &rejection);
                self.notify(level, text, context.now);
                None
            }
        }
    }

    fn flush_staged<S: CommandSink + ?Sized>(&mut self, context: &ControllerContext<'_>, sink: &S) {
        let Some(fields) = self.drafts.take_staged() else {
            return;
        };
        let envelope = CommandEnvelope::new(
            sink.session_id().clone(),
            fields.clone().into_command(context.frame_revision),
        );
        if let Err(error) = envelope.validate_syntax() {
            self.notify(
                BannerLevel::Error,
                format!("view change not sent: {error}"),
                context.now,
            );
            return;
        }
        let request_id = envelope.request_id.as_u128();
        match sink.submit(envelope) {
            Ok(()) => {
                self.drafts.mark_sent(fields, request_id, context.now);
                self.requests
                    .track(request_id, RequestKind::ViewSession, context.now);
                self.busy_notified = false;
            }
            Err(rejection) if rejection.code == ErrorCode::Busy => {
                // Pure navigation is latest-wins: keep it staged and retry
                // on the next batch instead of dropping it.
                self.drafts.restage(fields);
                if !self.busy_notified {
                    self.busy_notified = true;
                    self.notify(
                        BannerLevel::Warning,
                        "command queue busy; the view change will be retried",
                        context.now,
                    );
                }
            }
            Err(rejection) => {
                let (level, text) = rejection_text("view change", &rejection);
                self.notify(level, text, context.now);
            }
        }
    }

    fn change_interval<S: CommandSink + ?Sized>(
        &mut self,
        faster: bool,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        let Some(model) = context.model else { return };
        let Some(revision) = model
            .modules
            .settings
            .as_deref()
            .map(|settings| settings.revision)
            .filter(|revision| *revision >= 1)
        else {
            self.notify(
                BannerLevel::Warning,
                "settings revision unknown: open Settings (F2) first; the interval was not changed",
                context.now,
            );
            return;
        };
        if self.requests.has_pending_interval() {
            self.notify(
                BannerLevel::Info,
                "an interval change is still pending",
                context.now,
            );
            return;
        }
        let configured = model.header.configured_interval_ms;
        let Some(interval_ms) = navigation::next_interval(configured, faster) else {
            let edge = if faster { "fastest" } else { "slowest" };
            self.notify(
                BannerLevel::Info,
                format!("sampling interval is already the {edge} step"),
                context.now,
            );
            return;
        };
        self.submit(
            CommandBody::SetSamplingInterval {
                interval_ms,
                expected_config_revision: revision,
            },
            RequestKind::Interval { interval_ms },
            context,
            sink,
        );
    }

    fn toggle_module<S: CommandSink + ?Sized>(
        &mut self,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        let Some(settings) = context
            .model
            .and_then(|model| model.modules.settings.as_deref())
        else {
            return;
        };
        let selected = self
            .drafts
            .current(context.model, context.now)
            .and_then(|fields| fields.selected_entity_id);
        let Some((module_id, enabled)) = selected.and_then(|selected| {
            settings
                .modules
                .iter()
                .find(|(module_id, _)| module_id.as_str() == selected.as_str())
                .cloned()
        }) else {
            self.notify(
                BannerLevel::Info,
                "select a module with j/k first",
                context.now,
            );
            return;
        };
        if settings.revision < 1 {
            self.notify(
                BannerLevel::Warning,
                "settings revision unknown; the module was not changed",
                context.now,
            );
            return;
        }
        self.submit(
            CommandBody::SetModuleEnabled {
                module_id: module_id.clone(),
                enabled: !enabled,
                expected_config_revision: settings.revision,
            },
            RequestKind::ModuleToggle {
                module_id,
                enabled: !enabled,
            },
            context,
            sink,
        );
    }

    /// `K` (SIGTERM) and `F9` (SIGKILL, D-70): `PrepareSignal` for the
    /// selected process exactly as drawn in the visible process table, with
    /// its full `ProcessKey`; the same confirmation follows either, and the
    /// Manager's policy decides whether SIGKILL may be sent.
    fn prepare_signal<S: CommandSink + ?Sized>(
        &mut self,
        signal: Signal,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        if !self.confirmation.is_idle() {
            self.notify(
                BannerLevel::Info,
                "a terminate request is already pending",
                context.now,
            );
            return;
        }
        let Some(target) = self.signal_target(context) else {
            self.notify(
                BannerLevel::Info,
                "no visible selected process: select one in the process table first",
                context.now,
            );
            return;
        };
        let body = CommandBody::PrepareSignal {
            target: target.clone(),
            signal,
        };
        if let Some(request_id) = self.submit(
            body,
            RequestKind::Prepare {
                target: target.clone(),
            },
            context,
            sink,
        ) {
            self.confirmation
                .begin(request_id, target, signal, context.now);
            self.bump();
        }
    }

    /// Where the panels a key folds show now (D-148): the Overview, the
    /// Overview History or the GPU History; nowhere else.
    fn fold_place(&self, context: &ControllerContext<'_>) -> Option<FoldPlace> {
        match (current_view(context), self.history_page()) {
            (ViewKind::Overview, _) => Some(FoldPlace::Overview),
            (ViewKind::History, views::OVERVIEW_HISTORY_PAGE) => Some(FoldPlace::OverviewHistory),
            (ViewKind::History, views::GPU_HISTORY_PAGE) => Some(FoldPlace::GpuHistory),
            _ => None,
        }
    }

    /// Folds or unfolds the panel `key` names in the place shown (D-114,
    /// D-148): never a panel of another page.
    fn toggle_fold<S: CommandSink + ?Sized>(
        &mut self,
        key: char,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        let Some(fold) = self
            .fold_place(context)
            .and_then(|place| fold_at(place, key))
        else {
            return;
        };
        self.folds.toggle(fold.panel);
        self.bump();
        self.save_folds(context, sink);
    }

    /// `o`: unfolds every panel of the place shown (D-114, D-148).
    fn unfold_all<S: CommandSink + ?Sized>(&mut self, context: &ControllerContext<'_>, sink: &S) {
        let Some(place) = self.fold_place(context) else {
            return;
        };
        if self
            .folds
            .unfold(|panel| fold_of(panel).is_some_and(|fold| fold.place == place))
        {
            self.bump();
            self.save_folds(context, sink);
        }
    }

    /// Saves the folds when they differ from what the Manager saved, one
    /// command at a time.
    fn save_folds<S: CommandSink + ?Sized>(&mut self, context: &ControllerContext<'_>, sink: &S) {
        let Some(panels) = self.folds.due(context.now) else {
            return;
        };
        let body = CommandBody::SetFolded {
            panels: panels.clone(),
        };
        match self.submit(body, RequestKind::Folds, context, sink) {
            Some(request_id) => self.folds.sent(request_id, panels),
            None => self.folds.refused(context.now),
        }
    }

    /// y/Enter (`confirmed`) or n/Esc: a signal's confirmation first, the
    /// one the banner shows (D-108), kept for its token when that is still
    /// on its way (D-109); else the deletion prompt.
    fn answer<S: CommandSink + ?Sized>(
        &mut self,
        confirmed: bool,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        if self.confirmation.is_awaiting() {
            self.confirmation.answer_early(confirmed);
            self.bump();
            return;
        }
        if !self.confirmation.is_active()
            && let InputMode::ConfirmDelete { runs, .. } =
                std::mem::replace(&mut self.mode, InputMode::Normal)
        {
            if confirmed {
                self.confirm_delete(&runs, context, sink);
            } else {
                self.bump();
            }
            return;
        }
        if confirmed {
            self.confirm(context, sink);
        } else {
            self.cancel(context, sink);
        }
    }

    /// The process K and F9 act on: the one the user selected last when
    /// the frame drew its row, though the highlight follows a step later
    /// (D-109); else the row drawn selected. Never a row not drawn.
    fn signal_target(&mut self, context: &ControllerContext<'_>) -> Option<ProcessKey> {
        self.drafts
            .current(context.model, context.now)
            .and_then(|fields| fields.selected_process)
            .filter(|key| context.hit_map.draws_process(key))
            .or_else(|| context.hit_map.visible_selected_process().cloned())
    }

    fn confirm<S: CommandSink + ?Sized>(&mut self, context: &ControllerContext<'_>, sink: &S) {
        let Some((token, target)) = self.confirmation.token() else {
            return;
        };
        let body = CommandBody::ConfirmSignal {
            confirmation_token: token,
        };
        if self
            .submit(body, RequestKind::Confirm { target }, context, sink)
            .is_some()
        {
            self.confirmation.finish();
            self.bump();
        }
    }

    fn cancel<S: CommandSink + ?Sized>(&mut self, context: &ControllerContext<'_>, sink: &S) {
        let Some((token, _)) = self.confirmation.token() else {
            return;
        };
        let body = CommandBody::CancelSignal {
            confirmation_token: token,
        };
        if self
            .submit(body, RequestKind::Cancel, context, sink)
            .is_some()
        {
            self.confirmation.finish();
            self.bump();
        }
    }

    /// Local deadline of a token from the result's boot-clock expiry, mapped
    /// through the projection's generation time; bounded by the max TTL.
    fn confirmation_deadline(result: &CommandResult, context: &ControllerContext<'_>) -> Duration {
        let fallback = context.now.saturating_add(MAX_CONFIRMATION_TTL);
        match (
            result.expires_boot_ns,
            context.model,
            context.projection_received_at,
        ) {
            (Some(expires), Some(model), Some(received)) => {
                let remaining =
                    Duration::from_nanos(expires.saturating_sub(model.generated_boot_ns));
                received.saturating_add(remaining).min(fallback)
            }
            _ => fallback,
        }
    }

    /// Routes one command result (results are never coalesced away).
    pub fn on_result<S: CommandSink + ?Sized>(
        &mut self,
        result: &CommandResult,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        let request_id = result.request_id.as_u128();
        let terminal = requests::is_terminal(result.status);
        let kind = self.requests.resolve(request_id, terminal);
        match &kind {
            Some(RequestKind::ViewSession) if terminal => {
                let accepted = result.status == CommandStatus::Completed;
                self.drafts.on_result(request_id, accepted);
            }
            Some(RequestKind::Prepare { .. }) => self.on_prepare_result(result, context, sink),
            Some(RequestKind::DeleteRuns) if terminal => {
                self.on_deletion_result(request_id, result, context, sink);
            }
            Some(RequestKind::Folds) if terminal => {
                if let folds::SaveAnswer::Failed(text) =
                    self.folds.answered(request_id, result, context.now)
                {
                    self.notify(BannerLevel::Warning, text, context.now);
                }
                self.save_folds(context, sink);
            }
            _ => {}
        }
        if let Some((level, text)) = requests::notice_for(kind.as_ref(), result) {
            self.notify(level, text, context.now);
        }
    }

    fn on_prepare_result<S: CommandSink + ?Sized>(
        &mut self,
        result: &CommandResult,
        context: &ControllerContext<'_>,
        sink: &S,
    ) {
        let may_activate = self.mode == InputMode::Normal;
        let deadline = Self::confirmation_deadline(result, context);
        match self
            .confirmation
            .on_prepare_result(result, may_activate, deadline)
        {
            PrepareOutcome::MustCancel(token) => {
                let body = CommandBody::CancelSignal {
                    confirmation_token: token,
                };
                self.submit(body, RequestKind::Cancel, context, sink);
                self.notify(
                    BannerLevel::Warning,
                    "confirmation cancelled because another input was open; press K again",
                    context.now,
                );
            }
            PrepareOutcome::Answered(true) => self.confirm(context, sink),
            PrepareOutcome::Answered(false) => self.cancel(context, sink),
            PrepareOutcome::Activated | PrepareOutcome::Failed => self.bump(),
            PrepareOutcome::Waiting | PrepareOutcome::Unrelated => {}
        }
    }

    /// A new projection became active: reconcile drafts and continue a seek
    /// toward an off-window target with the best known row.
    pub fn on_projection(&mut self, model: &ViewModel, context: &ControllerContext<'_>) {
        self.drafts.on_projection(model);
        // However the view changed, the processes shown alone were the
        // Overview's moment (D-121).
        if model.session.view != ViewKind::Overview && self.unzoom_processes() {
            self.bump();
        }
        let shown = self.folds.shown().clone();
        self.folds.adopt(&model.folded);
        if *self.folds.shown() != shown {
            self.bump();
        }
        let Some(seek) = self.seek.clone() else {
            return;
        };
        let expired = context.now.saturating_sub(seek.started_at) > SEEK_TTL;
        let Some(processes) = model.modules.processes.as_deref() else {
            self.seek = None;
            return;
        };
        if expired || model.session.view != seek.view {
            self.seek = None;
            return;
        }
        let applied = processes.selected.as_ref() == Some(&seek.requested);
        let Some(goal) = seek.goal else {
            if applied {
                self.seek = None;
            }
            return;
        };
        if processes.selected_index == Some(goal) {
            self.seek = None;
            return;
        }
        if !applied {
            return;
        }
        let Some(step) = navigation::process_toward(processes, goal) else {
            self.seek = None;
            return;
        };
        if step.key == seek.requested || seek.steps >= MAX_SEEK_STEPS {
            self.seek = None;
            return;
        }
        let key = step.key.clone();
        self.update_fields(context, |fields| fields.selected_process = Some(key));
        self.seek = Some(ProcessSeek {
            requested: step.key,
            requested_index: step.index,
            goal: step.goal,
            steps: seek.steps + 1,
            view: seek.view,
            started_at: context.now,
        });
    }
}

/// Whether a key does something while the live view covers the panels it
/// would act on.
const fn works_on_the_live_view(action: KeyAction) -> bool {
    matches!(
        action,
        KeyAction::Quit
            | KeyAction::DismissNotices
            | KeyAction::ToggleLive
            | KeyAction::ShowTab(_)
            | KeyAction::NextView
            | KeyAction::PreviousView
            | KeyAction::FasterInterval
            | KeyAction::SlowerInterval
    )
}

/// Where a movement key goes in the process list: a page is the rows in
/// sight but one.
fn movement_for(action: KeyAction, context: &ControllerContext<'_>) -> Movement {
    let page = match context.hit_map.visible_process_rows() {
        0 => DEFAULT_PAGE,
        rows => crate::num::saturate_u32(rows.saturating_sub(1).max(1)),
    };
    match action {
        KeyAction::MoveUp => Movement::Up(1),
        KeyAction::PageDown => Movement::Down(page),
        KeyAction::PageUp => Movement::Up(page),
        KeyAction::First => Movement::First,
        KeyAction::Last => Movement::Last,
        _ => Movement::Down(1),
    }
}

/// One row down, or one up.
const fn one_row(down: bool) -> Movement {
    if down {
        Movement::Down(1)
    } else {
        Movement::Up(1)
    }
}

#[cfg(test)]
mod tests;
