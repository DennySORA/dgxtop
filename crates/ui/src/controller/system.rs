//! The System view's keys: its pages, the cursor in a list of troubles and
//! the one opened from it (D-177, D-182).

use std::time::Duration;

use crossterm::event::KeyCode;
use dgxtop_core::event::Logged;
use dgxtop_core::event::problems::Problem;
use dgxtop_core::event::report::event_text;
use dgxtop_core::event::timeline::Window;
use ratatui::layout::Rect;

use super::steps::Step;
use super::{Controller, Seen, sideways};
use crate::modules::events::listed;
use crate::state::{Replay, SystemPage, SystemState};
use crate::views::Tab;

impl Controller {
    pub(super) fn key_on_system(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let state = &mut self.ui.system;
        match key {
            _ if let Some(forward) = sideways(key) => {
                let page = state.page.beside(forward);
                self.show_system(page);
            }
            _ if state.is_timeline() => self.timeline_key(key, seen),
            KeyCode::Char('t') => {
                let found = self.under_the_cursor(seen);
                self.open_timeline(found);
            }
            KeyCode::Enter if state.is_open => self.close_event(),
            KeyCode::Enter => self.open_event(seen),
            KeyCode::Char('y') => self.copy_event(seen),
            KeyCode::Char('e') => self.export(seen),
            _ => self.step_or_fold(key, seen),
        }
    }

    pub(super) fn show_system(&mut self, page: SystemPage) {
        if page == SystemPage::Timeline {
            self.open_timeline(None);
            return;
        }
        self.ui.system = SystemState {
            page,
            ..SystemState::default()
        };
        self.ui.replay = Replay::default();
        self.ui.pages[Tab::System as usize] = 0;
    }

    fn open_timeline(&mut self, found: Option<(&Problem, &Logged)>) {
        let back_page = self.ui.page();
        let back = if self.ui.system.is_timeline() {
            SystemState::default()
        } else {
            let mut back = self.ui.system.clone();
            if let Some((problem, _)) = found {
                back.event = Some(problem.number);
            }
            back
        };
        let logged = found.map(|(_, logged)| logged);
        self.ui.replay.start(logged, back, back_page);
        if let Some(reader) = &self.timeline {
            self.ui.replay.now_ms = reader.now_ms();
        }
        self.ui.system = SystemState {
            page: SystemPage::Timeline,
            ..SystemState::default()
        };
        self.ui.pages[Tab::System as usize] = 0;
    }

    pub(super) fn leave_timeline(&mut self) {
        let replay = &mut self.ui.replay;
        if replay.inspecting() {
            replay.inspect();
            self.ui.pages[Tab::System as usize] = 0;
            return;
        }
        let replay = std::mem::take(replay);
        self.ui.system = replay.back;
        self.ui.pages[Tab::System as usize] = replay.back_page;
    }

    fn timeline_key(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let replay = &mut self.ui.replay;
        match key {
            KeyCode::Char('t') => return self.leave_timeline(),
            KeyCode::Char('r') => replay.reset(),
            KeyCode::Char('a') if !replay.inspecting() => replay.fit(),
            KeyCode::Enter => replay.inspect(),
            KeyCode::Char('[' | ']') if !replay.inspecting() => {
                replay.pan(key == KeyCode::Char(']'));
            }
            KeyCode::Char('z' | 'Z') if !replay.inspecting() => {
                replay.zoom(key == KeyCode::Char('z'), replay.cursor());
            }
            KeyCode::Char(',' | '.') if !replay.inspecting() => {
                replay.step(key == KeyCode::Char('.'));
                return;
            }
            _ => return self.go(key, seen),
        }
        self.ui.pages[Tab::System as usize] = 0;
    }

    pub(super) fn zoom_timeline(&mut self, plot: Rect, column: u16) {
        let replay = &mut self.ui.replay;
        let Some(playback) = &replay.loaded else {
            return;
        };
        let Window { from_ms, to_ms } = playback.window;
        let x = i64::from(column.saturating_sub(plot.x));
        let across = i64::from(plot.width.saturating_sub(1).max(1));
        let at_ms = from_ms + to_ms.saturating_sub(from_ms).saturating_mul(x) / across;
        replay.zoom(true, at_ms);
    }

    pub(crate) fn timeline_due(&self) -> Option<Duration> {
        let look = self.ui.asked;
        (look.tab == Tab::System
            && !look.live
            && self.ui.system.is_timeline()
            && !self.ui.replay.unavailable)
            .then_some(self.ui.replay.due)
    }

    pub(super) fn poll_timeline(&mut self, now: Duration) -> bool {
        if self.timeline_due().is_none_or(|due| due > now) {
            return false;
        }
        let Some(reader) = &self.timeline else {
            self.ui.replay.unavailable = true;
            return true;
        };
        self.ui.replay.poll(&**reader, now)
    }

    /// Whether `step` goes along the troubles listed. On the first page
    /// `PgUp`/`PgDn` turn what stands under them.
    pub(super) fn steps_on_events(&self, step: Step, seen: &Seen<'_>) -> bool {
        let state = &self.ui.system;
        let is_of_the_list = match state.page {
            SystemPage::Timeline => false,
            SystemPage::Machine => !matches!(step, Step::PageUp | Step::PageDown),
            SystemPage::Class(_) => true,
        };
        is_of_the_list && !state.is_open && !self.listed(seen).is_empty()
    }

    pub(super) fn step_to_event(&mut self, step: Step, seen: &Seen<'_>) {
        let problems = self.listed(seen);
        let state = &mut self.ui.system;
        let shown = seen.scene.events();
        if let Some(row) = step.row(state.row_in(&problems), problems.len(), shown) {
            state.event = Some(problems[row].number);
        }
    }

    /// The first click puts the cursor on a trouble, the second opens it.
    pub(super) fn click_event(&mut self, number: i64, seen: &Seen<'_>) {
        let under = self.under_the_cursor(seen);
        let is_under = under.is_some_and(|(problem, _)| problem.number == number);
        self.ui.system.event = Some(number);
        if is_under {
            self.open_event(seen);
        }
    }

    fn open_event(&mut self, seen: &Seen<'_>) {
        if let Some((problem, _)) = self.under_the_cursor(seen) {
            // It stays the one when a new one comes.
            self.ui.system.event = Some(problem.number);
            self.ui.system.is_open = true;
            self.ui.pages[Tab::System as usize] = 0;
        }
    }

    pub(super) const fn close_event(&mut self) {
        self.ui.system.is_open = false;
        self.ui.pages[Tab::System as usize] = 0;
    }

    /// `y`: all that is known of the event goes to the clipboard, for a
    /// person or a program that looks for the cause.
    fn copy_event(&mut self, seen: &Seen<'_>) {
        let offset_s = seen.model.map_or(0, |model| model.utc_offset_s);
        let found = self.under_the_cursor(seen);
        let text = found.map(|(_, logged)| event_text(logged, offset_s));
        self.copy(text, "event", seen);
    }

    fn listed<'a>(&self, seen: &Seen<'a>) -> Vec<&'a Problem> {
        let model = seen.model;
        model.map_or_default(|model| listed(model, self.ui.system.page))
    }

    /// The trouble under the cursor and its latest event.
    fn under_the_cursor<'a>(&self, seen: &Seen<'a>) -> Option<(&'a Problem, &'a Logged)> {
        let problems = self.listed(seen);
        let problem = *problems.get(self.ui.system.row_in(&problems)?)?;
        Some((problem, seen.model?.events.latest(problem)?))
    }
}
