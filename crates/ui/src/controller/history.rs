//! The history views' keys beyond the run cursor: on the GPU History the
//! GPU its panels show (D-107, D-148; its bands and the Overview History's
//! scroll with [`super::paging`]); on the Process History the marks and the
//! deletion of runs (D-108), which asks to confirm before anything is sent.
//! `a` marks every ended run the filter keeps, the ones beyond the projected
//! rows too (D-128), until a mark changes one by one.

use dgxtop_core::commands::Command;
use dgxtop_core::identity::{EntityId, ModuleId, ProcessKey};
use dgxtop_core::view::{BannerLevel, ProcessHistoryView, RunRowView};

use super::keymap::KeyAction;
use super::navigation::{self, Movement};
use super::{Asked, Controller, ControllerContext, InputMode};
use crate::modules::{HISTORY_MODULE_ID, history_gpus};

/// The runs a deletion asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RunSet {
    /// The marked ones listed, or the one under the cursor.
    Listed(Vec<ProcessKey>),
    /// Every ended run `filter` keeps (D-128): `count` of them as far as
    /// the projection says, most beyond its rows.
    Every { filter: String, count: usize },
}

impl RunSet {
    pub(super) const fn len(&self) -> usize {
        match self {
            Self::Listed(runs) => runs.len(),
            Self::Every { count, .. } => *count,
        }
    }

    pub(super) fn command(&self) -> Command {
        match self {
            Self::Listed(runs) => Command::DeleteRuns(runs.clone()),
            Self::Every { filter, .. } => Command::DeleteAllRuns {
                filter: filter.clone(),
            },
        }
    }
}

impl Controller {
    /// `↑`/`↓` on the GPU History: the GPU its panels show; nothing on a
    /// host of one GPU. A choice of what the view already holds, so
    /// nothing is sent to the Manager.
    pub(super) fn navigate_history_gpu(
        &mut self,
        movement: Movement,
        context: &ControllerContext<'_>,
    ) {
        if self.history_page() != crate::views::GPU_HISTORY_PAGE {
            return;
        }
        let Some(history) = context
            .model
            .and_then(|model| model.modules.history.as_deref())
        else {
            return;
        };
        let ids: Vec<EntityId> = history_gpus(history)
            .into_iter()
            .map(|gpu| gpu.entity_id)
            .collect();
        if ids.len() < 2 {
            return;
        }
        let current = ModuleId::new(HISTORY_MODULE_ID)
            .ok()
            .and_then(|module| self.picks.get(&module))
            .filter(|id| ids.contains(id))
            .or_else(|| ids.first())
            .cloned();
        if let Some(next) = navigation::step_list(&ids, current.as_ref(), movement) {
            self.pick_history_gpu(next);
        }
    }

    /// Shows `gpu` in the GPU History's panels (a key or its picker's
    /// chip).
    pub(super) fn pick_history_gpu(&mut self, gpu: EntityId) {
        let Ok(history) = ModuleId::new(HISTORY_MODULE_ID) else {
            return;
        };
        if self.picks.get(&history) != Some(&gpu) {
            self.picks.insert(history, gpu);
            self.bump();
        }
    }

    /// `Space` on the list: marks or unmarks the run under the cursor, then
    /// the cursor goes to the next run, so a run of rows is marked key by
    /// key.
    pub(super) fn toggle_mark(&mut self, context: &ControllerContext<'_>) {
        if self.history_page() != crate::views::PROCESS_LIST_PAGE {
            return;
        }
        let Some(key) = self.history_cursor_run(context).map(|run| run.key.clone()) else {
            return;
        };
        self.marked_every = None;
        if !self.marked.remove(&key) {
            self.marked.insert(key);
        }
        self.bump();
        self.navigate_history(KeyAction::HistoryDown, context);
    }

    /// `a` on the list: marks every ended run the filter keeps, listed or
    /// not (D-128), or unmarks all when the listed ones all are.
    pub(super) fn toggle_mark_all(&mut self, context: &ControllerContext<'_>) {
        if self.history_page() != crate::views::PROCESS_LIST_PAGE {
            return;
        }
        let Some(runs) = process_history(context) else {
            return;
        };
        let ended: Vec<ProcessKey> = runs
            .runs
            .iter()
            .filter(|run| has_ended(run))
            .map(|run| run.key.clone())
            .collect();
        if ended.is_empty() {
            return;
        }
        if ended.iter().all(|key| self.marked.contains(key)) {
            self.marked.clear();
            self.marked_every = None;
        } else {
            self.marked.extend(ended);
            self.marked_every = Some(self.wanted.state().filter.clone());
        }
        self.bump();
    }

    /// Esc: forgets the marks; whether there were any.
    pub(super) fn clear_marks(&mut self) -> bool {
        let had = !self.marked.is_empty();
        self.marked.clear();
        self.marked_every = None;
        had
    }

    /// `d`: asks to delete the marked runs listed, else the run under the
    /// cursor; on an opened run that run. Running runs stay (the next table
    /// would follow them again); with no ended run among them nothing is
    /// asked.
    pub(super) fn ask_delete(&mut self, context: &ControllerContext<'_>) {
        let page = self.history_page();
        if crate::views::is_chart_page(page) {
            return;
        }
        let Some(runs) = process_history(context) else {
            return;
        };
        if page == crate::views::PROCESS_LIST_PAGE
            && let Some(filter) = self.marked_every.clone()
        {
            self.ask_delete_every(runs, filter, context);
            return;
        }
        let chosen: Vec<&RunRowView> =
            if self.marked.is_empty() || page != crate::views::PROCESS_LIST_PAGE {
                self.history_cursor_run(context).into_iter().collect()
            } else {
                runs.runs
                    .iter()
                    .filter(|run| self.marked.contains(&run.key))
                    .collect()
            };
        let (ended, running): (Vec<&RunRowView>, Vec<&RunRowView>) =
            chosen.into_iter().partition(|run| has_ended(run));
        if ended.is_empty() {
            self.notify(
                BannerLevel::Info,
                "nothing to delete: a running run stays until it ends",
                context.now,
            );
            return;
        }
        self.set_mode(InputMode::Asking(Asked::DeleteRuns {
            runs: RunSet::Listed(ended.into_iter().map(|run| run.key.clone()).collect()),
            running: running.len(),
        }));
    }

    /// Asks to delete every ended run `filter` keeps (D-128): the listed
    /// ones and the runs beyond the projected rows, which are all ended
    /// since running runs are listed first.
    fn ask_delete_every(
        &mut self,
        runs: &ProcessHistoryView,
        filter: String,
        context: &ControllerContext<'_>,
    ) {
        let (ended, running): (Vec<&RunRowView>, Vec<&RunRowView>) =
            runs.runs.iter().partition(|run| has_ended(run));
        let count = ended.len() + runs.more_runs;
        if count == 0 {
            self.notify(
                BannerLevel::Info,
                "nothing to delete: a running run stays until it ends",
                context.now,
            );
            return;
        }
        self.set_mode(InputMode::Asking(Asked::DeleteRuns {
            runs: RunSet::Every { filter, count },
            running: running.len(),
        }));
    }

    /// The deletion of `runs` was sent; an opened run among them closes.
    pub(super) fn runs_leave(&mut self, runs: RunSet) {
        self.deleting = Some(runs);
        if self.history_page() == crate::views::RUN_PAGE {
            self.set_history_page(crate::views::PROCESS_LIST_PAGE);
        }
    }

    /// The deletion was answered: the marks of the runs that are `gone` go
    /// with them; those of a refused deletion stay.
    pub(super) fn runs_left(&mut self, gone: bool) {
        match self.deleting.take().filter(|_| gone) {
            Some(RunSet::Listed(runs)) => self.marked.retain(|key| !runs.contains(key)),
            Some(RunSet::Every { .. }) => {
                self.marked.clear();
                self.marked_every = None;
            }
            None => {}
        }
    }

    /// The run under the Process History's cursor (see `navigate_history`).
    fn history_cursor_run<'a>(&self, context: &ControllerContext<'a>) -> Option<&'a RunRowView> {
        let runs = process_history(context)?;
        let history = ModuleId::new(HISTORY_MODULE_ID).ok()?;
        let last = runs.runs.len().checked_sub(1)?;
        let selected = self.wanted.state().selected_process.as_ref();
        let scroll = usize::from(self.scroll.get(&history).copied().unwrap_or(0));
        let cursor = selected
            .and_then(|key| runs.runs.iter().position(|run| run.key == *key))
            .unwrap_or_else(|| scroll.min(last));
        runs.runs.get(cursor)
    }
}

fn process_history<'a>(context: &ControllerContext<'a>) -> Option<&'a ProcessHistoryView> {
    context
        .model
        .and_then(|model| model.modules.process_history.as_deref())
}

/// A run that ended, which may be deleted (the history's own rule).
const fn has_ended(run: &RunRowView) -> bool {
    run.end.is_some()
}
