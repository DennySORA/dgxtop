//! The Process History's keys: the cursor in the list of runs, the run
//! opened from it, and the marks for a deletion (D-108), which is asked
//! before it is sent.

use crossterm::event::KeyCode;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::view::{RunRowView, Severity, ViewModel};

use super::steps::Step;
use super::{Controller, Seen};
use crate::state::{FilterText, Mode, Question, RunSet};
use crate::views::Tab;

impl Controller {
    pub(super) fn key_on_runs(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let history = &mut self.ui.history;
        let opened = history.opened_from.is_some();
        match key {
            KeyCode::Enter if opened => self.close_run(seen),
            KeyCode::Enter if history.run.is_some() => self.open_run(seen),
            KeyCode::Char('/') => {
                history.opened_from = None;
                self.start_typing();
            }
            KeyCode::Char('d') | KeyCode::Delete => self.ask_deletion(seen),
            KeyCode::Char('e') if opened => history.whole_command = !history.whole_command,
            KeyCode::Char('y') if opened => self.copy_command(seen),
            KeyCode::Char(' ') if !opened => self.mark_and_go_on(seen),
            KeyCode::Char('a') if !opened => self.mark_all(seen),
            _ if opened => self.key_on_charts(key, seen),
            _ => self.go(key, seen),
        }
    }

    pub(super) fn step_to_run(&mut self, step: Step, seen: &Seen<'_>) {
        let runs = seen.runs().map_or(&[][..], |view| &view.runs);
        let history = &mut self.ui.history;
        let shown = seen.scene.runs().count();
        if let Some(row) = step.row(history.row_in(runs), runs.len(), shown) {
            history.stand_on(row, runs);
        }
    }

    /// The first click puts the cursor on a run, the second opens it.
    pub(super) fn click_run(&mut self, key: &ProcessKey, seen: &Seen<'_>) {
        let history = &mut self.ui.history;
        if history.run.as_ref() == Some(key) {
            self.open_run(seen);
        } else if let Some(view) = seen.runs()
            && let Some(row) = view.runs.iter().position(|run| run.key == *key)
        {
            history.stand_on(row, &view.runs);
        }
    }

    /// Opens the whole history of the process selected in the Overview's
    /// table; selects the first one while none is in sight.
    pub(super) fn open_selected_process(&mut self, seen: &Seen<'_>) {
        match self.selected_process(seen).cloned() {
            Some(key) => self.open(key, seen),
            None => self.step(Step::Down, seen),
        }
    }

    /// `f`: opens the history of the run that the message is about, which is
    /// seen then.
    pub(super) fn open_told_run(&mut self, seen: &Seen<'_>) {
        let alerts = seen.alerts();
        let message = self.ui.messages.now(alerts);
        if let Some(run) = message.and_then(|(message, _)| message.run().cloned()) {
            self.ui.messages.hide(alerts);
            self.open(run, seen);
        }
    }

    /// Opens the history of `run`, which was chosen on no list of runs.
    fn open(&mut self, run: ProcessKey, seen: &Seen<'_>) {
        self.ui.history.run = Some(run);
        // A filter could keep it out of the list.
        self.ui.history.filter = FilterText::default();
        self.every = None;
        self.open_run(seen);
    }

    /// Opens the run under the cursor, the whole of it and from its top;
    /// closing it leads back.
    fn open_run(&mut self, seen: &Seen<'_>) {
        self.ui.history.opened_from = Some(self.ui.asked);
        self.ui.history.run_charts.until_s = None;
        self.ui.pages[Tab::ProcessHistory as usize] = 0;
        self.show(Tab::ProcessHistory, seen);
    }

    pub(super) fn close_run(&mut self, seen: &Seen<'_>) {
        if let Some(back) = self.ui.history.opened_from.take() {
            self.look_at(back, seen);
        }
    }

    /// Puts the cursor on a run that is there, so its record is read before
    /// it is opened. The next one takes the place of one that went.
    pub(super) fn settle_run(&mut self, model: &ViewModel) {
        let history = &mut self.ui.history;
        if let Some(view) = model.modules.process_history.as_deref()
            && self.ui.asked.tab == Tab::ProcessHistory
            && history.opened_from.is_none()
            && history.filter.text() == model.session.filter
            && let Some(row) = history.row_in(&view.runs)
        {
            history.stand_on(row, &view.runs);
        }
    }

    /// `Space`: marks the run under the cursor, or takes its mark away, and
    /// goes on to the next.
    fn mark_and_go_on(&mut self, seen: &Seen<'_>) {
        let Some(run) = self.ui.history.run.clone() else {
            return;
        };
        self.every = None;
        let marked = &mut self.ui.history.marked;
        if !marked.remove(&run) {
            marked.insert(run);
        }
        self.step_to_run(Step::Down, seen);
    }

    /// `a`: marks every ended run the filter keeps, listed or not (D-128),
    /// or takes all marks away when the listed ones have theirs.
    fn mark_all(&mut self, seen: &Seen<'_>) {
        let runs = seen.runs().map_or(&[][..], |view| &view.runs);
        let ended: Vec<&ProcessKey> = runs
            .iter()
            .filter(|run| has_ended(run))
            .map(|run| &run.key)
            .collect();
        let history = &mut self.ui.history;
        if ended.iter().all(|key| history.marked.contains(*key)) {
            self.forget_marks();
        } else {
            history.marked.extend(ended.into_iter().cloned());
            self.every = Some(history.filter.text().to_owned());
        }
    }

    /// Whether there were any.
    pub(super) fn forget_marks(&mut self) -> bool {
        self.every = None;
        !std::mem::take(&mut self.ui.history.marked).is_empty()
    }

    /// `d`: asks to delete the marked runs, else the one under the cursor or
    /// opened. A running one stays, as the next reading would record it
    /// again.
    fn ask_deletion(&mut self, seen: &Seen<'_>) {
        let Some(view) = seen.runs() else { return };
        let history = &self.ui.history;
        let listed = history.opened_from.is_none();
        let every = self.every.clone().filter(|_| listed);
        let marked = |run: &&RunRowView| match &history.run {
            _ if every.is_some() => true,
            _ if listed && !history.marked.is_empty() => history.marked.contains(&run.key),
            current => current.as_ref() == Some(&run.key),
        };
        let (ended, running): (Vec<&RunRowView>, Vec<&RunRowView>) = view
            .runs
            .iter()
            .filter(marked)
            .partition(|run| has_ended(run));
        let runs = every.map_or_else(
            || RunSet::Listed(ended.iter().map(|run| run.key.clone()).collect()),
            // The runs beyond the list have all ended: running ones come
            // first.
            |filter| RunSet::Every {
                filter,
                count: ended.len() + view.more_runs,
            },
        );
        if runs.len() == 0 {
            let text = "nothing to delete: a running run stays until it ends";
            self.say(Severity::Info, text, seen);
            return;
        }
        self.ui.mode = Mode::Asking(Question::DeleteRuns {
            runs,
            running: running.len(),
        });
    }

    /// The deletion of `runs` was sent; an opened run closes.
    pub(super) fn runs_leave(&mut self, runs: RunSet) {
        self.deleting = Some(runs);
        self.ui.history.opened_from = None;
    }

    /// The deletion was answered: the marks of runs that are `gone` go with
    /// them, those of a refused deletion stay.
    pub(super) fn runs_left(&mut self, gone: bool) {
        match self.deleting.take().filter(|_| gone) {
            Some(RunSet::Listed(runs)) => {
                self.ui.history.marked.retain(|key| !runs.contains(key));
            }
            Some(RunSet::Every { .. }) => {
                self.forget_marks();
            }
            None => {}
        }
    }

    /// `y`: the opened run's command line goes to the clipboard (D-76).
    fn copy_command(&mut self, seen: &Seen<'_>) {
        let opened = seen.runs().and_then(|view| view.opened.as_ref());
        let command = opened.map(|run| run.info.command.clone());
        self.clipboard = command.filter(|command| !command.is_empty());
        let (severity, text) = if self.clipboard.is_some() {
            (Severity::Info, "command line copied to the clipboard")
        } else {
            (Severity::Warning, "no command line to copy")
        };
        self.say(severity, text, seen);
    }
}

const fn has_ended(run: &RunRowView) -> bool {
    run.end.is_some()
}
