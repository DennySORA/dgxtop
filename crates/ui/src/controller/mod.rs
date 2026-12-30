//! What the owner's keys, clicks and wheel do.
//!
//! An event is answered from the screen it was meant for: it changes the
//! [`UiState`] and shows with the next frame. What only the Manager can do
//! leaves as a command that nothing waits for, and what cannot be undone is
//! asked first. A process or a GPU is chosen by its identity, never by its
//! row. A key without a meaning only draws the same screen again.

mod runs;
mod steps;
mod system;

use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use dgxtop_core::action::Signal;
use dgxtop_core::bars::{BarSize, Stretch};
use dgxtop_core::commands::{About, Command, CommandResult, Setting};
use dgxtop_core::event::timeline::Timeline;
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::view::{
    Alert, ProcessHistoryView, ProcessesView, SessionState, Severity, TimeAxis, ViewModel,
};
use ratatui::layout::Rect;

use crate::modules::folds::{fold_at, fold_of};
use crate::modules::history::history_gpus;
use crate::modules::settings::{Entry, Field};
use crate::num::beside;
use crate::scene::{Hit, Scene};
use crate::state::{BarsBy, FilterText, Mode, Question, RunSet, UiState};
use crate::views::{Look, Tab};
use crate::widgets::with_shift;
use steps::Step;

/// Said where `←`/`→` have nothing to switch.
const NOTHING_BESIDE: &str =
    "nothing beside this one: Shift+←/→ picks the time, [ and ] go earlier and later";

/// What was on the screen when an event came, and where commands go.
#[derive(Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub model: Option<&'a ViewModel>,
    pub scene: &'a Scene,
    pub now: Duration,
    /// Hands a command to the Manager; `false` while it takes none.
    pub send: &'a dyn Fn(Command) -> bool,
}

impl<'a> Seen<'a> {
    fn processes(&self) -> Option<&'a ProcessesView> {
        self.model?.modules.processes.as_deref()
    }

    fn runs(&self) -> Option<&'a ProcessHistoryView> {
        self.model?.modules.process_history.as_deref()
    }

    fn alerts(&self) -> &'a [Alert] {
        self.model.map_or(&[], |model| &model.alerts)
    }
}

/// The state of the interface and everything that changes it.
#[derive(Debug, Default)]
pub(crate) struct Controller {
    pub(crate) ui: UiState,
    pub(crate) timeline: Option<Arc<dyn Timeline>>,
    /// What the Manager was asked to read last.
    sent: SessionState,
    /// The filter whose ended runs are all marked, listed or not (D-128).
    every: Option<String>,
    /// The runs being deleted: their marks stay until they are gone
    /// (D-108).
    deleting: Option<RunSet>,
    /// A text to copy with the next frame (D-76).
    clipboard: Option<String>,
    /// The terminal has none to copy it to.
    pub(crate) lacks_clipboard: bool,
    quit: bool,
    version: u64,
}

impl Controller {
    pub(crate) const fn quit_requested(&self) -> bool {
        self.quit
    }

    /// Goes up whenever the screen has to be drawn anew.
    pub(crate) const fn version(&self) -> u64 {
        self.version
    }

    /// Something on the screen goes by itself: a message, which
    /// [`tick`](Self::tick) takes away in time.
    pub(crate) const fn is_timed(&self) -> bool {
        self.ui.messages.is_timed()
    }

    pub(crate) fn tick(&mut self, now: Duration) {
        let changed = self.poll_timeline(now);
        if self.ui.messages.expire(now) || changed {
            self.version += 1;
        }
    }

    /// The text to copy with the next frame, once.
    pub(crate) const fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// `y`: copies `text`, which is a `what`, and says so.
    fn copy(&mut self, text: Option<String>, what: &str, seen: &Seen<'_>) {
        let (severity, said) = if text.is_none() {
            (Severity::Warning, format!("no {what} to copy"))
        } else if self.lacks_clipboard {
            (Severity::Warning, "this terminal has no clipboard".into())
        } else {
            (Severity::Info, format!("{what} copied to the clipboard"))
        };
        self.clipboard = text.filter(|_| !self.lacks_clipboard);
        self.say(severity, said, seen);
    }

    /// Asks the Manager for what the screen shows now, unless it was asked.
    /// While it takes no command the next call asks again.
    pub(crate) fn ask(&mut self, send: &dyn Fn(Command) -> bool) {
        let session = self.ui.session();
        if session != self.sent && send(Command::Show(session.clone())) {
            self.sent = session;
        }
    }

    /// New readings came.
    pub(crate) fn on_model(&mut self, model: &ViewModel, now: Duration) {
        self.ui.settings.follow(&model.settings, now);
        self.ui.messages.follow(&model.finished, now);
        self.ui.arrive(model.session.view);
        self.settle_run(model);
        self.fit_the_bars(model);
    }

    /// What became of a command, in the Manager's words.
    pub(crate) fn on_result(&mut self, result: &CommandResult, now: Duration) {
        match result.about {
            About::Deletion => self.runs_left(result.severity == Severity::Info),
            About::Setting => self.ui.settings.answered(),
            About::Export(ref file) => self.exported(file.as_ref()),
            About::Stop(_) => {}
        }
        let text = result.text.as_str();
        self.ui.messages.answer(result.severity, text, now);
        self.version += 1;
    }

    /// Does what `event` asks for; the key pressed, on the keyboard or by a
    /// click on its name.
    pub(crate) fn handle(&mut self, event: &Event, seen: &Seen<'_>) -> Option<KeyCode> {
        let pressed = match event {
            Event::Key(event) if event.kind != KeyEventKind::Release => self.key(event, seen),
            Event::Mouse(mouse) => self.mouse(*mouse, seen),
            Event::Paste(text) if self.ui.mode == Mode::Filter => {
                self.edit(|filter| filter.paste(text));
                None
            }
            _ => return None,
        };
        self.version += 1;
        pressed
    }

    fn key(&mut self, event: &KeyEvent, seen: &Seen<'_>) -> Option<KeyCode> {
        if is_interrupt(event) {
            self.quit = true;
            return None;
        }
        if self.ui.mode == Mode::Filter && self.edit(|filter| filter.key(event)) {
            return None;
        }
        let key = meaning(event)?;
        self.press(key, seen);
        Some(key)
    }

    fn press(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match self.ui.mode {
            Mode::Normal => self.key_everywhere(key, seen),
            Mode::Filter => self.key_while_typing(key, seen),
            Mode::Asking(_) => self.key_on_question(key, seen),
        }
    }

    fn key_everywhere(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let Look { tab, live } = self.ui.asked;
        match key {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('0') => self.look_at(Look { tab, live: !live }, seen),
            KeyCode::Char('+' | '=') => self.change_interval(true, seen),
            KeyCode::Char('-') => self.change_interval(false, seen),
            KeyCode::Tab => self.show(tab.beside(true), seen),
            KeyCode::BackTab => self.show(tab.beside(false), seen),
            KeyCode::F(2) => self.show(Tab::Settings, seen),
            KeyCode::Char('f') => self.open_told_run(seen),
            KeyCode::Esc => self.dismiss(seen),
            _ if let Some(tab) = Tab::of_key(key) => self.show(tab, seen),
            // The live view covers what the others would act on, and so
            // does a screen too small for the tab.
            _ if live || seen.scene.tab.is_none() => {}
            _ => self.key_on_tab(key, seen),
        }
    }

    /// What a key does is the same on every tab (D-183, D-190): `←`/`→` lead
    /// to the one beside what is shown, a GPU, a page or a value; `↑`/`↓` go
    /// along it; `Shift` with `←`/`→`, or `z`/`Z`, picks how long a time is
    /// shown, and `[`/`]` go through it.
    fn key_on_tab(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match self.ui.asked.tab {
            Tab::Overview => self.key_on_overview(key, seen),
            Tab::ProcessHistory => self.key_on_runs(key, seen),
            Tab::Settings => self.key_on_settings(key, seen),
            Tab::System => self.key_on_system(key, seen),
            Tab::Gpu | Tab::GpuHistory if let Some(forward) = sideways(key) => {
                self.pick_gpu(forward, seen);
            }
            Tab::OverviewHistory | Tab::GpuHistory => self.key_on_charts(key, seen),
            Tab::Gpu => self.step_or_fold(key, seen),
        }
    }

    /// The keys that change what time recorded charts show.
    fn key_on_charts(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Char('[' | ']') => self.look_beside(key == KeyCode::Char(']'), seen),
            _ if let Some(is_longer) = longer(key) => {
                let bar = self.stretch_mut().bar;
                let bar = if self.ui.asked.tab == Tab::ProcessHistory {
                    bar.step(is_longer)
                } else {
                    bar.step_of_the_machine(is_longer)
                };
                self.take_bar(bar, seen);
            }
            _ if sideways(key).is_some() => self.say(Severity::Info, NOTHING_BESIDE, seen),
            _ => self.step_or_fold(key, seen),
        }
    }

    fn key_on_overview(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let processes = &mut self.ui.processes;
        match key {
            KeyCode::Char('z') => self.ui.zoomed = !self.ui.zoomed,
            KeyCode::Char('c') => {
                self.ui.zoomed = false;
                self.ui.cpu_open = !self.ui.cpu_open;
            }
            _ if let Some(forward) = sideways(key) => {
                let step = if forward { Step::Down } else { Step::Up };
                self.scroll_memory(step, seen);
            }
            KeyCode::Char('s') => processes.sort = processes.sort.next(),
            KeyCode::Char('r') => processes.ascending = !processes.ascending,
            KeyCode::Char('g') => {
                if let Some(view) = seen.processes() {
                    processes.next_gpu(view);
                }
            }
            KeyCode::Char('/') => self.start_typing(),
            KeyCode::Char('K') => self.ask_signal(Signal::Sigterm, seen),
            KeyCode::F(9) => self.ask_signal(Signal::Sigkill, seen),
            KeyCode::Enter => self.open_selected_process(seen),
            _ => self.step_or_fold(key, seen),
        }
    }

    /// The keys that fold a panel away, then those that move along the tab.
    fn step_or_fold(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let tab = self.ui.asked.tab;
        match key {
            KeyCode::Char(letter) if let Some(fold) = fold_at(tab, letter) => {
                self.toggle_fold(fold.panel, seen);
            }
            KeyCode::Char('o') => self.unfold_all(tab, seen),
            _ => self.go(key, seen),
        }
    }

    /// Moves along what the tab shows if `key` does: a list by its rows, the
    /// rest by its pages.
    fn go(&mut self, key: KeyCode, seen: &Seen<'_>) {
        if let Some(step) = Step::of(key) {
            self.step(step, seen);
        }
    }

    fn step(&mut self, step: Step, seen: &Seen<'_>) {
        match self.ui.asked.tab {
            Tab::Overview => self.step_to_process(step, seen),
            Tab::ProcessHistory if self.ui.history.opened_from.is_none() => {
                self.step_to_run(step, seen);
            }
            Tab::System if self.steps_on_events(step, seen) => self.step_to_event(step, seen),
            Tab::Settings => {
                let count = Entry::all().count();
                let row = step.row(Some(self.ui.setting), count, count);
                self.ui.setting = row.unwrap_or_default();
            }
            tab => {
                let page = &mut self.ui.pages[tab as usize];
                *page = step.page(*page, seen.scene.pages);
            }
        }
    }

    fn step_to_process(&mut self, step: Step, seen: &Seen<'_>) {
        let Some(view) = seen.processes() else {
            return;
        };
        let rows = self.ui.processes.rows(view);
        let selected = self.ui.processes.selected.as_ref();
        let at = selected.and_then(|key| rows.iter().position(|row| row.key == *key));
        let shown = seen.scene.processes().count();
        if let Some(row) = step.row(at, rows.len(), shown) {
            self.ui.processes.selected = Some(rows[row].key.clone());
        }
    }

    fn key_while_typing(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Enter => self.ui.mode = Mode::Normal,
            KeyCode::Esc => {
                self.clear_filter();
                self.ui.mode = Mode::Normal;
            }
            // The letters were typed.
            _ => self.go(key, seen),
        }
    }

    fn key_on_question(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Char('y') | KeyCode::Enter => self.confirm(seen),
            KeyCode::Char('n') | KeyCode::Esc => self.ui.mode = Mode::Normal,
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    /// Does what was asked. A question whose command was not taken stays
    /// open, to be answered again.
    fn confirm(&mut self, seen: &Seen<'_>) {
        let Mode::Asking(question) = &self.ui.mode else {
            return;
        };
        let (command, what) = question.command();
        if self.send(command, what, seen)
            && let Mode::Asking(Question::DeleteRuns { runs, .. }) =
                std::mem::take(&mut self.ui.mode)
        {
            self.runs_leave(runs);
        }
    }

    fn mouse(&mut self, mouse: MouseEvent, seen: &Seen<'_>) -> Option<KeyCode> {
        // A click counts for the screen it was made on: none on a question
        // that is answered already, or behind one that just opened.
        if matches!(self.ui.mode, Mode::Asking(_)) != seen.scene.covered {
            return None;
        }
        let hit = seen.scene.hit(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                return self.click(hit?, mouse.column, seen);
            }
            MouseEventKind::ScrollLeft => self.look_beside(false, seen),
            MouseEventKind::ScrollRight => self.look_beside(true, seen),
            MouseEventKind::ScrollUp => self.wheel(Step::Up, hit, seen),
            MouseEventKind::ScrollDown => self.wheel(Step::Down, hit, seen),
            _ => {}
        }
        None
    }

    fn wheel(&mut self, step: Step, over: Option<&Hit>, seen: &Seen<'_>) {
        if seen.scene.covered || seen.scene.tab.is_none() {
            return;
        }
        // Beside the list of troubles turns what is told of one.
        let is_beside = matches!(over, Some(Hit::Details | Hit::Occurrence(_)));
        match step {
            _ if over == Some(&Hit::MemoryProcesses) => self.scroll_memory(step, seen),
            Step::Up if is_beside => self.step(Step::PageUp, seen),
            Step::Down if is_beside => self.step(Step::PageDown, seen),
            _ => self.step(step, seen),
        }
    }

    fn click(&mut self, hit: &Hit, column: u16, seen: &Seen<'_>) -> Option<KeyCode> {
        if self.ui.mode == Mode::Filter && !matches!(hit, Hit::Key(KeyCode::Enter | KeyCode::Esc)) {
            self.ui.mode = Mode::Normal;
        }
        match hit {
            Hit::Key(key) => {
                self.press(*key, seen);
                return Some(*key);
            }
            Hit::Tab(tab) => self.show(*tab, seen),
            Hit::Process(key) if self.ui.processes.selected.as_ref() == Some(key) => {
                self.open_selected_process(seen);
            }
            Hit::Process(key) => self.ui.processes.selected = Some(key.clone()),
            Hit::Gpu(gpu) => {
                self.ui.pick_gpu(Some(gpu.clone()));
                if self.ui.asked.tab == Tab::Overview {
                    self.show(Tab::Gpu, seen);
                }
            }
            Hit::EveryGpu => self.ui.pick_gpu(None),
            Hit::Bar(size) => self.take_bar(*size, seen),
            Hit::Chart(plot) => self.look_closer(*plot, column, seen),
            Hit::Timeline(plot) => self.zoom_timeline(*plot, column),
            Hit::Span(span) => self.show_span(*span),
            Hit::Moment(at_ms) => self.ui.replay.look_at(*at_ms),
            Hit::Power(index) => self.pick_power(*index, seen),
            Hit::Run(key) => self.click_run(key, seen),
            Hit::SystemPage(page) => self.show_system(*page),
            Hit::Event(number) => self.click_event(*number, seen),
            Hit::Occurrence(number) => self.show_occurrence(*number),
            Hit::LastSeconds => self.show_last_seconds(),
            Hit::Cpu => self.ui.cpu_open = !self.ui.cpu_open,
            Hit::MemoryProcesses | Hit::Details => {}
            Hit::Unfold(panel) => self.toggle_fold(panel, seen),
            Hit::Setting(row) if self.ui.setting == *row => self.press(KeyCode::Enter, seen),
            Hit::Setting(row) => self.ui.setting = *row,
            Hit::Set(setting) => self.set(setting, seen),
            Hit::Export => self.export(seen),
        }
        None
    }

    fn show(&mut self, tab: Tab, seen: &Seen<'_>) {
        self.look_at(Look { tab, live: false }, seen);
    }

    /// Goes to `look`, which shows at once where its readings are there.
    fn look_at(&mut self, look: Look, seen: &Seen<'_>) {
        self.ui.asked = look;
        self.unfit_the_bars();
        // The processes alone are for a moment on the Overview (D-121).
        self.ui.zoomed &= look.tab == Tab::Overview;
        if let Some(model) = seen.model {
            self.ui.arrive(model.session.view);
        }
    }

    /// `Esc`: a message that would stay goes, or the marks do; without any,
    /// what was opened last closes.
    fn dismiss(&mut self, seen: &Seen<'_>) {
        let mut gone = self.ui.messages.hide(seen.alerts());
        let Look { tab, live } = self.ui.asked;
        if live {
            // What lies under the live view stays as it is.
            if !gone {
                self.show(tab, seen);
            }
            return;
        }
        gone = gone || self.forget_marks();
        match tab {
            _ if gone => {}
            _ if self.look_at_the_present(seen) => {}
            Tab::ProcessHistory if self.ui.history.opened_from.is_some() => self.close_run(seen),
            Tab::System if self.ui.power.is_some() => self.leave_power(),
            Tab::System if self.ui.system.is_timeline() => self.leave_timeline(),
            Tab::System if self.ui.system.is_open => self.close_event(),
            Tab::System if self.ui.shows_recorded_power() => self.show_last_seconds(),
            Tab::Overview if self.ui.zoomed => self.ui.zoomed = false,
            Tab::Overview | Tab::ProcessHistory => self.clear_filter(),
            _ => {}
        }
    }

    fn start_typing(&mut self) {
        self.ui.filter_mut().go_to_end();
        self.ui.mode = Mode::Filter;
    }

    /// Lets `change` edit the filter of the list shown. The run list then
    /// begins at the first run the new one keeps.
    fn edit<T>(&mut self, change: impl FnOnce(&mut FilterText) -> T) -> T {
        let filter = self.ui.filter_mut();
        let before = filter.text().len();
        let answer = change(filter);
        let changed = filter.text().len() != before;
        if changed && self.ui.asked.tab == Tab::ProcessHistory {
            self.ui.history.stand_on(0, &[]);
            self.every = None;
        }
        answer
    }

    fn clear_filter(&mut self) {
        self.edit(|filter| *filter = FilterText::default());
    }

    fn scroll_memory(&mut self, step: Step, seen: &Seen<'_>) {
        self.ui.zoomed = false;
        let first = &mut self.ui.memory_scroll;
        *first = step.page(*first, seen.scene.pages);
    }

    /// Goes to the GPU beside the one picked, which is the first until
    /// another is. On the GPU History all of several GPUs come before the
    /// first.
    fn pick_gpu(&mut self, forward: bool, seen: &Seen<'_>) {
        let Some(modules) = seen.model.map(|model| &model.modules) else {
            return;
        };
        let of_history = self.ui.asked.tab == Tab::GpuHistory;
        let mut choices: Vec<Option<EntityId>> = if of_history {
            let history = modules.history.as_deref();
            let gpus = history.map_or_else(Vec::new, history_gpus).into_iter();
            gpus.map(|gpu| Some(gpu.entity_id)).collect()
        } else {
            let cards = modules.gpu.iter().flat_map(|gpu| &gpu.cards);
            cards.map(|card| Some(card.entity_id.clone())).collect()
        };
        let picked = choices.iter().position(|gpu| *gpu == self.ui.gpu);
        let mut picked = picked.unwrap_or(0);
        if of_history && choices.len() > 1 {
            choices.insert(0, None);
            picked = if self.ui.history.one_gpu {
                picked + 1
            } else {
                0
            };
        }
        let next = beside(picked, choices.len(), forward);
        if let Some(gpu) = choices.into_iter().nth(next) {
            self.ui.pick_gpu(gpu);
        }
    }

    /// The time that the recorded charts of the tab show: the chart pages
    /// share one, those of the System view too, the runs have their own
    /// (D-80, D-191).
    const fn stretch_mut(&mut self) -> &mut Stretch {
        match self.ui.asked.tab {
            Tab::ProcessHistory => &mut self.ui.history.run_charts,
            _ => &mut self.ui.history.charts,
        }
    }

    /// The same, which the owner now picks. On the chart pages it holds on the
    /// Power page too, and leads away from a poll of its last seconds; those
    /// that a stop kept are of another time.
    fn picked_mut(&mut self) -> &mut Stretch {
        if self.ui.asked.tab != Tab::ProcessHistory {
            self.ui.history.is_picked = true;
            self.ui.power.take_if(|power| power.event.is_none());
        }
        self.stretch_mut()
    }

    /// The same with the bars that the owner picks.
    fn bars_mut(&mut self) -> &mut Stretch {
        if self.ui.asked.tab != Tab::ProcessHistory {
            self.ui.history.bars_by = BarsBy::Owner;
        }
        self.picked_mut()
    }

    /// The axis of those charts; `None` on a tab without any.
    fn axis<'a>(&self, seen: &Seen<'a>) -> Option<&'a TimeAxis> {
        let modules = &seen.model?.modules;
        let history = &self.ui.history;
        match self.ui.asked.tab {
            Tab::OverviewHistory | Tab::GpuHistory => Some(&modules.history.as_deref()?.axis),
            Tab::System if self.ui.shows_recorded() && self.ui.power.is_none() => {
                Some(&modules.history.as_deref()?.axis)
            }
            Tab::ProcessHistory if history.opened_from.is_some() => {
                let opened = modules.process_history.as_deref()?.opened.as_ref();
                let opened = opened.filter(|run| Some(&run.info.key) == history.run.as_ref());
                opened.map(|run| &run.axis)
            }
            _ => None,
        }
    }

    /// How much one bar covers (D-77, D-78); the time in the middle stays.
    /// From the last seconds it leads to what was recorded until now.
    fn take_bar(&mut self, bar: BarSize, seen: &Seen<'_>) {
        let axis = self.axis(seen);
        let shown = self.bars_mut();
        *shown = axis.map_or(Stretch { bar, until_s: None }, |axis| {
            axis.in_bars_of(*shown, bar)
        });
    }

    /// `[`/`]` and the wheel sideways: half of what shows back, or on, where
    /// there is something.
    fn look_beside(&mut self, later: bool, seen: &Seen<'_>) {
        if self.timeline_due().is_some() && !self.ui.replay.inspecting() {
            self.ui.replay.pan(later);
            return;
        }
        let shown = *self.stretch_mut();
        let axis = self.axis(seen);
        let axis = axis.filter(|axis| later || axis.has_earlier());
        let beside = axis.map(|axis| axis.beside(shown, later));
        if let Some(beside) = beside.filter(|beside| *beside != shown) {
            *self.picked_mut() = beside;
        }
    }

    /// A click in `column` of a `plot`: finer bars around the time there.
    fn look_closer(&mut self, plot: Rect, column: u16, seen: &Seen<'_>) {
        if let Some(axis) = self.axis(seen) {
            // From the middle of the column, which holds two bars.
            let bars = i64::from(plot.right().saturating_sub(column)) * 2 - 1;
            let time_s = axis.end_s() - bars * axis.window.step_s;
            *self.bars_mut() = axis.around(axis.bar.finer(), time_s);
        }
    }

    /// Whether the charts of the tab showed an earlier time until now.
    fn look_at_the_present(&mut self, seen: &Seen<'_>) -> bool {
        self.axis(seen).is_some() && self.stretch_mut().until_s.take().is_some()
    }

    /// Folds `panel` away, or unfolds it (D-114).
    fn toggle_fold(&mut self, panel: &'static str, seen: &Seen<'_>) {
        let mut folded = self.ui.settings.folded.clone();
        if self.ui.settings.folds(panel) {
            folded.retain(|other| *other != panel);
        } else {
            folded.push(panel);
        }
        self.fold(folded, seen);
    }

    fn unfold_all(&mut self, tab: Tab, seen: &Seen<'_>) {
        let mut folded = self.ui.settings.folded.clone();
        folded.retain(|panel| fold_of(panel).is_none_or(|fold| fold.place != tab));
        if folded.len() != self.ui.settings.folded.len() {
            self.fold(folded, seen);
        }
    }

    fn fold(&mut self, folded: Vec<&'static str>, seen: &Seen<'_>) {
        self.ui.zoomed = false;
        self.set(&Setting::Folded(folded), seen);
    }

    /// `+`/`-`: how often readings are taken.
    fn change_interval(&mut self, faster: bool, seen: &Seen<'_>) {
        if let Some(interval) = Field::Interval.beside(&self.ui.settings, !faster) {
            self.set(&interval, seen);
        } else {
            let end = if faster { "often" } else { "seldom" };
            let text = format!("everything is already read as {end} as it can be");
            self.say(Severity::Info, text, seen);
        }
    }

    /// The setting under the cursor: `←`/`→` for the value beside the one it
    /// has, `Space` for the next, the first after the last.
    fn key_on_settings(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let settings = &self.ui.settings;
        let is_chosen = matches!(key, KeyCode::Char(' ') | KeyCode::Enter);
        let field = match Entry::all().nth(self.ui.setting) {
            Some(Entry::Export) if is_chosen => return self.export(seen),
            Some(Entry::Field(field)) => Some(field),
            _ => None,
        };
        let change = match sideways(key) {
            Some(forward) => field.and_then(|field| field.beside(settings, forward)),
            None if is_chosen => field.and_then(|field| field.next(settings)),
            None => return self.go(key, seen),
        };
        if let Some(setting) = change {
            self.set(&setting, seen);
        }
    }

    /// Has everything about the machine's errors written into one package
    /// (D-184).
    fn export(&mut self, seen: &Seen<'_>) {
        if self.ui.export.is_running {
            self.say(Severity::Info, "the report is still being written", seen);
        } else if self.send(Command::Export, "the export", seen) {
            self.ui.export.is_running = true;
            self.say(Severity::Info, "writing the report…", seen);
        }
    }

    /// The package was written to `file`, whose name is copied; or it was
    /// not.
    fn exported(&mut self, file: Option<&String>) {
        self.ui.export.is_running = false;
        if let Some(file) = file {
            self.clipboard = (!self.lacks_clipboard).then(|| file.clone());
            self.ui.export.last = Some(file.clone());
        }
    }

    /// Shows `setting` with the next frame and hands it to the Manager,
    /// which keeps it. Before the first readings nobody knows what is set.
    fn set(&mut self, setting: &Setting, seen: &Seen<'_>) {
        if seen.model.is_some() && self.send(Command::Set(setting.clone()), "the setting", seen) {
            self.ui.settings.change(setting, seen.now);
        }
    }

    /// The process selected, if its row is in sight.
    fn selected_process(&self, seen: &Seen<'_>) -> Option<&ProcessKey> {
        let selected = self.ui.processes.selected.as_ref();
        selected.filter(|key| seen.scene.processes().any(|drawn| drawn == *key))
    }

    /// `K` (SIGTERM) and `F9` (SIGKILL, D-70): asks to end the selected
    /// process.
    fn ask_signal(&mut self, signal: Signal, seen: &Seen<'_>) {
        if let Some(refusal) = self.ui.settings.stopping.refusal(signal) {
            self.say(Severity::Error, format!("not ended: {refusal}"), seen);
            return;
        }
        let selected = self.selected_process(seen);
        let row = selected.and_then(|key| {
            let mut rows = seen.processes()?.rows.iter();
            rows.find(|row| row.key == *key)
        });
        let Some(row) = row else {
            let text = "no visible selected process: select one in the process table first";
            self.say(Severity::Info, text, seen);
            return;
        };
        self.ui.mode = Mode::Asking(Question::Signal {
            target: row.key.clone(),
            name: row.name.clone(),
            signal,
        });
    }

    fn say(&mut self, severity: Severity, text: impl Into<String>, seen: &Seen<'_>) {
        self.ui.messages.answer(severity, text, seen.now);
    }

    /// Hands `command` over, or says that `what` was not sent.
    fn send(&mut self, command: Command, what: &str, seen: &Seen<'_>) -> bool {
        let sent = (seen.send)(command);
        if !sent {
            let text = format!("command queue busy: {what} was not sent; try again");
            self.say(Severity::Warning, text, seen);
        }
        sent
    }
}

/// `Ctrl-C` ends the program, whatever is typed or asked.
fn is_interrupt(event: &KeyEvent) -> bool {
    event.code == KeyCode::Char('c') && event.modifiers.contains(KeyModifiers::CONTROL)
}

/// The key an event stands for: `Ctrl-U` and `Ctrl-D` turn pages, a letter
/// with another modifier is none, and an arrow with `Shift` is a key of its
/// own.
fn meaning(event: &KeyEvent) -> Option<KeyCode> {
    let modified = KeyModifiers::CONTROL | KeyModifiers::ALT;
    match event.code {
        KeyCode::Char(_) if !event.modifiers.intersects(modified) => Some(event.code),
        KeyCode::Char('u') if event.modifiers == KeyModifiers::CONTROL => Some(KeyCode::PageUp),
        KeyCode::Char('d') if event.modifiers == KeyModifiers::CONTROL => Some(KeyCode::PageDown),
        KeyCode::Char(_) => None,
        key if event.modifiers.contains(KeyModifiers::SHIFT) => Some(with_shift(key)),
        key => Some(key),
    }
}

/// Whether `key` goes on to the right, or back to the left.
const fn sideways(key: KeyCode) -> Option<bool> {
    match key {
        KeyCode::Right | KeyCode::Char('l') => Some(true),
        KeyCode::Left | KeyCode::Char('h') => Some(false),
        _ => None,
    }
}

/// Whether `key` picks a longer time to show, or a shorter one: in the row
/// of them the one at the right, or at the left (D-190).
const fn longer(key: KeyCode) -> Option<bool> {
    match key {
        KeyCode::Char('L' | 'Z') => Some(true),
        KeyCode::Char('H' | 'z') => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
