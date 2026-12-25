//! What the owner's keys, clicks and wheel do.
//!
//! An event is answered from the screen it was meant for: it changes the
//! [`UiState`] and shows with the next frame. What only the Manager can do
//! leaves as a command that nothing waits for, and what cannot be undone is
//! asked first. A process or a GPU is chosen by its identity, never by its
//! row.

mod runs;
mod steps;

use std::time::Duration;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use dgxtop_core::action::Signal;
use dgxtop_core::commands::{About, Command, CommandResult, Setting, ViewKind};
use dgxtop_core::identity::EntityId;
use dgxtop_core::tiers::BarSize;
use dgxtop_core::view::{BannerLevel, ProcessHistoryView, ProcessesView, SessionState, ViewModel};

use crate::modules::folds::{fold_at, fold_of};
use crate::modules::history::history_gpus;
use crate::modules::settings::Field;
use crate::scene::{Hit, Scene};
use crate::state::{FilterText, Live, Mode, Question, RunSet, UiState};
use crate::views::{HistoryPage, Tab};
use steps::Step;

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
}

/// The state of the interface and everything that changes it.
#[derive(Debug, Default)]
pub(crate) struct Controller {
    pub(crate) ui: UiState,
    /// What the Manager was asked to read last.
    asked: SessionState,
    /// The filter whose ended runs are all marked, listed or not (D-128).
    every: Option<String>,
    /// The runs being deleted: their marks stay until they are gone
    /// (D-108).
    deleting: Option<RunSet>,
    /// A command line to copy with the next frame (D-76).
    clipboard: Option<String>,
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
    pub(crate) fn is_timed(&self) -> bool {
        !self.ui.notices.is_empty()
    }

    pub(crate) fn tick(&mut self, now: Duration) {
        if self.ui.notices.expire(now) {
            self.version += 1;
        }
    }

    /// The text to copy with the next frame, once.
    pub(crate) const fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// Asks the Manager for what the screen shows now, unless it was asked.
    /// While it takes no command the next call asks again.
    pub(crate) fn ask(&mut self, send: &dyn Fn(Command) -> bool) {
        let session = self.ui.session();
        if session != self.asked && send(Command::Show(session.clone())) {
            self.asked = session;
        }
    }

    /// New readings came.
    pub(crate) fn on_projection(&mut self, model: &ViewModel, now: Duration) {
        self.ui.settings.follow(&model.settings, now);
        if self.ui.live == Live::Leaving && model.session.view == self.ui.view {
            self.ui.live = Live::Off;
        }
        self.settle_run(model);
    }

    /// What became of a command, in the Manager's words.
    pub(crate) fn on_result(&mut self, result: &CommandResult, now: Duration) {
        match result.about {
            About::Deletion => self.runs_left(result.level == BannerLevel::Info),
            About::Setting => self.ui.settings.answered(),
            About::Stop(_) => {}
        }
        self.ui.notices.tell(result, now);
        self.version += 1;
    }

    /// Does what `event` asks for; the key pressed, on the keyboard or by a
    /// click on its name.
    pub(crate) fn handle(&mut self, event: &Event, seen: &Seen<'_>) -> Option<KeyCode> {
        match event {
            Event::Key(event) if event.kind != KeyEventKind::Release => {
                if is_interrupt(event) {
                    self.quit = true;
                } else if self.ui.mode == Mode::Filter && self.edit(|filter| filter.key(event)) {
                    // It was text.
                } else if let Some(key) = meaning(event) {
                    self.press(key, seen);
                    return Some(key);
                }
                None
            }
            Event::Mouse(mouse) => self.mouse(*mouse, seen),
            Event::Paste(text) if self.ui.mode == Mode::Filter => {
                self.edit(|filter| {
                    filter.paste(text);
                    true
                });
                None
            }
            _ => None,
        }
    }

    fn press(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let known = match self.ui.mode {
            Mode::Normal => self.key_everywhere(key, seen) || self.key_on_tab(key, seen),
            Mode::Filter => self.key_while_typing(key, seen),
            Mode::Asking(_) => self.key_on_question(key, seen),
        };
        if known {
            self.version += 1;
        }
    }

    fn key_everywhere(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        match key {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('0') if self.ui.live == Live::On => self.leave_live(),
            KeyCode::Char('0') => self.ui.live = Live::On,
            KeyCode::Char('+' | '=') => self.change_interval(true, seen),
            KeyCode::Char('-') => self.change_interval(false, seen),
            KeyCode::Tab => self.show(self.ui.tab().beside(true)),
            KeyCode::BackTab => self.show(self.ui.tab().beside(false)),
            KeyCode::F(2) => self.show(Tab::Settings),
            KeyCode::Esc => return self.dismiss(seen),
            _ => {
                let Some(tab) = Tab::of_key(key) else {
                    return false;
                };
                self.show(tab);
            }
        }
        true
    }

    /// The live view covers what these would act on, and so does a screen
    /// too small for the tab.
    fn key_on_tab(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        if self.ui.live == Live::On || seen.scene.tab.is_none() {
            return false;
        }
        match self.ui.tab() {
            Tab::Overview => self.key_on_overview(key, seen),
            Tab::Gpu => match sideways(key) {
                Some(forward) => self.pick_gpu(forward, seen),
                None => self.step_or_fold(key, seen),
            },
            Tab::OverviewHistory | Tab::GpuHistory => self.key_on_charts(key, seen),
            Tab::ProcessHistory => self.key_on_runs(key, seen),
            Tab::Settings => self.key_on_settings(key, seen),
        }
    }

    fn key_on_overview(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        let processes = &mut self.ui.processes;
        match key {
            KeyCode::Char('z') => self.ui.zoomed = !self.ui.zoomed,
            KeyCode::Char('c') => {
                self.ui.zoomed = false;
                self.ui.cpu_open = !self.ui.cpu_open;
            }
            KeyCode::Char('[') => self.scroll_memory(Step::Up, seen),
            KeyCode::Char(']') => self.scroll_memory(Step::Down, seen),
            KeyCode::Char('s') => processes.sort = processes.sort.next(),
            KeyCode::Char('r') => processes.ascending = !processes.ascending,
            KeyCode::Char('g') => match seen.processes() {
                Some(view) => processes.next_gpu(view),
                None => return false,
            },
            KeyCode::Char('/') => self.start_typing(),
            KeyCode::Char('K') => self.ask_signal(Signal::Sigterm, seen),
            KeyCode::F(9) => self.ask_signal(Signal::Sigkill, seen),
            KeyCode::Enter => return self.open_selected_process(seen),
            _ => return self.step_or_fold(key, seen),
        }
        true
    }

    /// The bar size, on the GPU History the GPU, then what every tab knows.
    fn key_on_charts(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        let picks_gpu = self.ui.tab() == Tab::GpuHistory;
        match Step::of(key) {
            Some(step @ (Step::Up | Step::Down)) if picks_gpu => {
                self.pick_history_gpu(step == Step::Down, seen)
            }
            _ => self.change_bar(key) || self.step_or_fold(key, seen),
        }
    }

    /// The keys that fold a panel away, then those that move along the tab.
    fn step_or_fold(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        let tab = self.ui.tab();
        if let KeyCode::Char(letter) = key {
            if let Some(fold) = fold_at(tab, letter) {
                self.toggle_fold(fold.panel, seen);
                return true;
            }
            if letter == 'o' {
                return self.unfold_all(tab, seen);
            }
        }
        Step::of(key).is_some_and(|step| self.go(step, seen))
    }

    /// Moves along what the tab shows: a list by its rows, the rest by its
    /// pages.
    fn go(&mut self, step: Step, seen: &Seen<'_>) -> bool {
        let pages = seen.scene.pages;
        let page = match (self.ui.tab(), self.ui.history.page) {
            (Tab::Overview, _) => return self.go_to_process(step, seen),
            (Tab::ProcessHistory, HistoryPage::Runs) => return self.go_to_run(step, seen),
            (Tab::Settings, _) => return self.go_to_setting(step),
            (Tab::Gpu, _) => &mut self.ui.gpu_page,
            _ => &mut self.ui.history.first,
        };
        *page = step.page(*page, pages);
        true
    }

    fn go_to_process(&mut self, step: Step, seen: &Seen<'_>) -> bool {
        let Some(view) = seen.processes() else {
            return false;
        };
        let rows = self.ui.processes.rows(view);
        let selected = self.ui.processes.selected.as_ref();
        let at = selected.and_then(|key| rows.iter().position(|row| row.key == *key));
        let shown = seen.scene.processes().count();
        let row = step.row(at, rows.len(), shown);
        let Some(row) = row.and_then(|row| rows.get(row)) else {
            return false;
        };
        self.ui.processes.selected = Some(row.key.clone());
        true
    }

    fn go_to_setting(&mut self, step: Step) -> bool {
        let count = Field::all().count();
        let row = step.row(Some(self.ui.setting), count, count);
        self.ui.setting = row.unwrap_or(0);
        row.is_some()
    }

    fn key_while_typing(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        match key {
            KeyCode::Enter => self.ui.mode = Mode::Normal,
            KeyCode::Esc => {
                self.clear_filter();
                self.ui.mode = Mode::Normal;
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                return Step::of(key).is_some_and(|step| self.go(step, seen));
            }
            _ => return false,
        }
        true
    }

    fn key_on_question(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        match key {
            KeyCode::Char('y') | KeyCode::Enter => self.confirm(seen),
            KeyCode::Char('n') | KeyCode::Esc => self.ui.mode = Mode::Normal,
            KeyCode::Char('q') => self.quit = true,
            _ => return false,
        }
        true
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
            MouseEventKind::Down(MouseButton::Left) => return self.click(hit?, seen),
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
        if over == Some(&Hit::MemoryProcesses) {
            self.scroll_memory(step, seen);
        } else {
            self.go(step, seen);
        }
        self.version += 1;
    }

    fn click(&mut self, hit: &Hit, seen: &Seen<'_>) -> Option<KeyCode> {
        if self.ui.mode == Mode::Filter && !matches!(hit, Hit::Key(KeyCode::Enter | KeyCode::Esc)) {
            self.ui.mode = Mode::Normal;
        }
        match hit {
            Hit::Key(key) => {
                self.press(*key, seen);
                return Some(*key);
            }
            Hit::Tab(tab) => self.show(*tab),
            Hit::Process(key) if self.ui.processes.selected.as_ref() == Some(key) => {
                self.open_selected_process(seen);
            }
            Hit::Process(key) => self.ui.processes.selected = Some(key.clone()),
            Hit::Gpu(gpu) => {
                self.ui.gpu = Some(gpu.clone());
                self.show(Tab::Gpu);
            }
            Hit::HistoryGpu(gpu) => self.ui.history.gpu = Some(gpu.clone()),
            Hit::Bar(size) => *self.bar_mut() = *size,
            Hit::Run(key) => self.click_run(key, seen),
            Hit::Cpu => self.ui.cpu_open = !self.ui.cpu_open,
            Hit::MemoryProcesses => return None,
            Hit::Unfold(panel) => self.toggle_fold(panel, seen),
            Hit::Setting(row) if self.ui.setting == *row => {
                self.press(KeyCode::Enter, seen);
            }
            Hit::Setting(row) => self.ui.setting = *row,
            Hit::Set(setting) => {
                self.set(setting, seen);
            }
            Hit::Notice(id) => self.ui.notices.dismiss(*id),
        }
        self.version += 1;
        None
    }

    /// Shows `tab`; the Process History keeps an opened run open.
    fn show(&mut self, tab: Tab) {
        let page = tab.history_page(self.ui.history.page);
        self.ui.history.turn_to(page);
        self.ui.view = tab.view();
        // The processes alone are for a moment on the Overview (D-121).
        self.ui.zoomed &= tab == Tab::Overview;
        self.leave_live();
    }

    const fn leave_live(&mut self) {
        self.ui.live = match (self.ui.live, self.ui.view) {
            (Live::Off, _) | (_, ViewKind::Overview) => Live::Off,
            _ => Live::Leaving,
        };
    }

    /// `Esc`: the messages, the banners that may be hidden and the marks
    /// go; without any, what was opened last closes.
    fn dismiss(&mut self, seen: &Seen<'_>) -> bool {
        let mut gone = self.ui.notices.clear();
        if self.ui.live == Live::On {
            // What lies under the live view stays as it is.
            if !gone {
                self.leave_live();
            }
            return true;
        }
        let banners = seen.model.map_or(&[][..], |model| &model.banners);
        gone |= self.ui.hidden_banners.hide_all(banners);
        gone |= self.forget_marks();
        if gone {
            return true;
        }
        if self.ui.tab() == Tab::ProcessHistory && self.ui.history.page == HistoryPage::Run {
            self.close_run();
        } else if self.ui.zoomed {
            self.ui.zoomed = false;
        } else if self.has_filter() && !self.ui.filter().is_empty() {
            self.clear_filter();
        } else {
            return false;
        }
        true
    }

    /// Whether the tab shows a list that a filter narrows.
    const fn has_filter(&self) -> bool {
        matches!(self.ui.tab(), Tab::Overview | Tab::ProcessHistory)
    }

    fn start_typing(&mut self) {
        self.ui.filter_mut().go_to_end();
        self.ui.mode = Mode::Filter;
    }

    /// Lets `change` edit the filter of the list shown; whether it did.
    fn edit(&mut self, change: impl FnOnce(&mut FilterText) -> bool) -> bool {
        let filter = self.ui.filter_mut();
        let before = filter.text().len();
        let known = change(filter);
        let changed = filter.text().len() != before;
        if changed {
            self.filter_changed();
        }
        if known {
            self.version += 1;
        }
        known
    }

    fn clear_filter(&mut self) {
        *self.ui.filter_mut() = FilterText::default();
        self.filter_changed();
    }

    /// The run list begins at the first run the new filter keeps.
    fn filter_changed(&mut self) {
        if self.ui.tab() == Tab::ProcessHistory {
            self.ui.history.stand_on(0, &[]);
            self.every = None;
        }
    }

    fn scroll_memory(&mut self, step: Step, seen: &Seen<'_>) {
        self.ui.zoomed = false;
        let first = &mut self.ui.memory_scroll;
        *first = step.page(*first, seen.scene.pages);
    }

    fn pick_gpu(&mut self, forward: bool, seen: &Seen<'_>) -> bool {
        let cards = seen.model.and_then(|model| model.modules.gpu.as_deref());
        let gpus = cards.map_or(&[][..], |gpu| &gpu.cards);
        let gpus: Vec<&EntityId> = gpus.iter().map(|card| &card.entity_id).collect();
        pick(&mut self.ui.gpu, &gpus, forward)
    }

    fn pick_history_gpu(&mut self, forward: bool, seen: &Seen<'_>) -> bool {
        let history = seen
            .model
            .and_then(|model| model.modules.history.as_deref());
        let gpus = history.map_or_else(Vec::new, history_gpus);
        let gpus: Vec<&EntityId> = gpus.iter().map(|gpu| &gpu.entity_id).collect();
        pick(&mut self.ui.history.gpu, &gpus, forward)
    }

    /// `→`/`l`/`w` and `←`/`h`/`W`: how much one bar of the page covers
    /// (D-77, D-78).
    fn change_bar(&mut self, key: KeyCode) -> bool {
        let forward = match key {
            KeyCode::Char('w') => true,
            KeyCode::Char('W') => false,
            _ => match sideways(key) {
                Some(forward) => forward,
                None => return false,
            },
        };
        let charts = self.ui.history.page.is_charts();
        let bar = self.bar_mut();
        *bar = if charts {
            bar.step_overview(forward)
        } else {
            bar.step(forward)
        };
        true
    }

    /// The bar size of the page shown: the chart pages share one, the runs
    /// have their own (D-80).
    const fn bar_mut(&mut self) -> &mut BarSize {
        let history = &mut self.ui.history;
        if history.page.is_charts() {
            &mut history.charts_bar
        } else {
            &mut history.run_bar
        }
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

    /// Unfolds every panel of `tab`; whether any was folded.
    fn unfold_all(&mut self, tab: Tab, seen: &Seen<'_>) -> bool {
        let mut folded = self.ui.settings.folded.clone();
        folded.retain(|panel| fold_of(panel).is_none_or(|fold| fold.place != tab));
        let unfolds = folded.len() != self.ui.settings.folded.len();
        if unfolds {
            self.fold(folded, seen);
        }
        unfolds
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
            self.say(BannerLevel::Info, text, seen);
        }
    }

    /// The setting under the cursor: `←`/`→` for the value beside the one it
    /// has, `Space` for the next, the first after the last.
    fn key_on_settings(&mut self, key: KeyCode, seen: &Seen<'_>) -> bool {
        let field = Field::all().nth(self.ui.setting);
        let settings = &self.ui.settings;
        let change = match (key, sideways(key)) {
            (_, Some(forward)) => field.and_then(|field| field.beside(settings, forward)),
            (KeyCode::Char(' ') | KeyCode::Enter, _) => {
                field.and_then(|field| field.next(settings))
            }
            _ => return Step::of(key).is_some_and(|step| self.go(step, seen)),
        };
        change.is_some_and(|setting| self.set(&setting, seen))
    }

    /// Shows `setting` with the next frame and hands it to the Manager,
    /// which keeps it. Before the first readings nobody knows what is set.
    fn set(&mut self, setting: &Setting, seen: &Seen<'_>) -> bool {
        let sent =
            seen.model.is_some() && self.send(Command::Set(setting.clone()), "the setting", seen);
        if sent {
            self.ui.settings.change(setting, seen.now);
        }
        sent
    }

    /// `K` (SIGTERM) and `F9` (SIGKILL, D-70): asks to end the selected
    /// process, if its row is in sight.
    fn ask_signal(&mut self, signal: Signal, seen: &Seen<'_>) {
        if let Some(refusal) = self.ui.settings.stopping.refusal(signal) {
            self.say(BannerLevel::Error, format!("not ended: {refusal}"), seen);
            return;
        }
        let selected = self.ui.processes.selected.as_ref();
        let drawn = selected.filter(|key| seen.scene.processes().any(|drawn| drawn == *key));
        let row = drawn.and_then(|key| seen.processes()?.rows.iter().find(|row| row.key == *key));
        let Some(row) = row else {
            let text = "no visible selected process: select one in the process table first";
            self.say(BannerLevel::Info, text, seen);
            return;
        };
        self.ui.mode = Mode::Asking(Question::Signal {
            target: row.key.clone(),
            name: row.name.clone(),
            signal,
        });
    }

    fn say(&mut self, level: BannerLevel, text: impl Into<String>, seen: &Seen<'_>) {
        self.ui.notices.push(level, text, seen.now);
    }

    /// Hands `command` over, or says that `what` was not sent.
    fn send(&mut self, command: Command, what: &str, seen: &Seen<'_>) -> bool {
        let sent = (seen.send)(command);
        if !sent {
            let text = format!("command queue busy: {what} was not sent; try again");
            self.say(BannerLevel::Warning, text, seen);
        }
        sent
    }
}

/// Moves `picked` to the GPU beside it, the first beside the last; the
/// first is picked until another is. Whether there is another.
fn pick(picked: &mut Option<EntityId>, gpus: &[&EntityId], forward: bool) -> bool {
    let at = gpus.iter().position(|gpu| Some(*gpu) == picked.as_ref());
    let step = if forward { 1 } else { gpus.len().max(1) - 1 };
    let next = (at.unwrap_or(0) + step) % gpus.len().max(1);
    let next = gpus.get(next).filter(|_| gpus.len() > 1);
    if let Some(gpu) = next {
        *picked = Some((*gpu).clone());
    }
    next.is_some()
}

/// `Ctrl-C` ends the program, whatever is typed or asked.
fn is_interrupt(event: &KeyEvent) -> bool {
    event.code == KeyCode::Char('c') && event.modifiers.contains(KeyModifiers::CONTROL)
}

/// The key an event stands for: `Ctrl-U` and `Ctrl-D` turn pages, a letter
/// with another modifier is none.
fn meaning(event: &KeyEvent) -> Option<KeyCode> {
    let modified = KeyModifiers::CONTROL | KeyModifiers::ALT;
    match event.code {
        KeyCode::Char(_) if !event.modifiers.intersects(modified) => Some(event.code),
        KeyCode::Char('u') if event.modifiers == KeyModifiers::CONTROL => Some(KeyCode::PageUp),
        KeyCode::Char('d') if event.modifiers == KeyModifiers::CONTROL => Some(KeyCode::PageDown),
        KeyCode::Char(_) => None,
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

#[cfg(test)]
mod tests;
