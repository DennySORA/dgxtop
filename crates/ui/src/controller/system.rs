//! The System view's keys: its pages, the cursor in a list of events and the
//! event opened from it (D-177).

use std::time::Duration;

use crossterm::event::KeyCode;
use dgxtop_core::event::Logged;
use dgxtop_core::event::report::event_text;
use dgxtop_core::event::timeline::Window;
use dgxtop_core::view::Severity;
use ratatui::layout::Rect;

use super::steps::Step;
use super::{Controller, Seen, sideways};
use crate::modules::events::events_of;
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
                let logged = self.under_the_cursor(seen);
                self.open_timeline(logged);
            }
            KeyCode::Enter if state.is_open => state.is_open = false,
            KeyCode::Enter => self.open_event(seen),
            KeyCode::Char('y') if state.page != SystemPage::Machine => self.copy_event(seen),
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

    fn open_timeline(&mut self, logged: Option<&Logged>) {
        let back_page = self.ui.page();
        let back = if self.ui.system.is_timeline() {
            SystemState::default()
        } else {
            let mut back = self.ui.system.clone();
            if let Some(event) = logged {
                back.event = Some(event.number);
            }
            back
        };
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

    pub(super) fn step_to_event(&mut self, step: Step, seen: &Seen<'_>) {
        let events = self.listed(seen);
        let state = &mut self.ui.system;
        let shown = seen.scene.events();
        if let Some(row) = step.row(state.row_in(&events), events.len(), shown) {
            state.event = Some(events[row].number);
        }
    }

    /// The first click puts the cursor on an event, the second opens it.
    pub(super) fn click_event(&mut self, number: i64) {
        let state = &mut self.ui.system;
        if state.event == Some(number) {
            state.is_open = true;
            self.ui.pages[Tab::System as usize] = 0;
        }
        self.ui.system.event = Some(number);
    }

    fn open_event(&mut self, seen: &Seen<'_>) {
        if let Some(logged) = self.under_the_cursor(seen) {
            // It stays the one when a new one comes.
            self.ui.system.event = Some(logged.number);
            self.ui.system.is_open = true;
            self.ui.pages[Tab::System as usize] = 0;
        }
    }

    /// `y`: all that is known of the event goes to the clipboard, for a
    /// person or a program that looks for the cause.
    fn copy_event(&mut self, seen: &Seen<'_>) {
        let offset_s = seen.model.map_or(0, |model| model.utc_offset_s);
        let text = self.under_the_cursor(seen);
        self.clipboard = text.map(|logged| event_text(logged, offset_s));
        let (severity, text) = if self.clipboard.is_some() {
            (Severity::Info, "the event is copied to the clipboard")
        } else {
            (Severity::Warning, "no event to copy")
        };
        self.say(severity, text, seen);
    }

    fn listed<'a>(&self, seen: &Seen<'a>) -> Vec<&'a Logged> {
        let events = seen.model.map(|model| &*model.events);
        events.map_or_default(|events| events_of(events, self.ui.system.page))
    }

    fn under_the_cursor<'a>(&self, seen: &Seen<'a>) -> Option<&'a Logged> {
        let events = self.listed(seen);
        let row = self.ui.system.row_in(&events)?;
        events.get(row).copied()
    }
}
