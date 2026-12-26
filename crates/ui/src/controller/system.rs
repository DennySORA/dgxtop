//! The System view's keys: its pages, the cursor in a list of events and the
//! event opened from it (D-177).

use crossterm::event::KeyCode;
use dgxtop_core::event::Logged;
use dgxtop_core::event::report::event_text;
use dgxtop_core::view::Severity;

use super::steps::Step;
use super::{Controller, Seen, sideways};
use crate::modules::events::events_of;
use crate::state::SystemPage;
use crate::views::Tab;

impl Controller {
    pub(super) fn key_on_system(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let state = &mut self.ui.system;
        match key {
            _ if let Some(forward) = sideways(key) => {
                let page = state.page.beside(forward);
                self.show_system(page);
            }
            KeyCode::Enter if state.is_open => state.is_open = false,
            KeyCode::Enter => self.open_event(seen),
            KeyCode::Char('y') if state.page != SystemPage::Machine => self.copy_event(seen),
            _ => self.step_or_fold(key, seen),
        }
    }

    pub(super) const fn show_system(&mut self, page: SystemPage) {
        let state = &mut self.ui.system;
        state.page = page;
        state.event = None;
        state.is_open = false;
        self.ui.pages[Tab::System as usize] = 0;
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
