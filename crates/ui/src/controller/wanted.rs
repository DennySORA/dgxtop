//! What the user last asked to see. Every key builds on it, whether or not a
//! projection shows it yet, and what a batch of keys made of it leaves as
//! one command.

use std::collections::BTreeMap;

use dgxtop_core::commands::{Command, ViewKind};
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::view::SessionState;

use super::CommandSink;

/// What a view selected and filtered when it was left: it shows the same
/// again.
#[derive(Debug, Default)]
struct Left {
    selected_entity_id: Option<EntityId>,
    selected_process: Option<ProcessKey>,
    filter: String,
}

#[derive(Debug, Default)]
pub(super) struct Wanted {
    state: SessionState,
    unsent: bool,
    left: BTreeMap<ViewKind, Left>,
}

impl Wanted {
    pub(super) const fn state(&self) -> &SessionState {
        &self.state
    }

    /// Whether `change` made it anything else.
    pub(super) fn change(&mut self, change: impl FnOnce(&mut SessionState)) -> bool {
        let before = self.state.clone();
        change(&mut self.state);
        let changed = self.state != before;
        self.unsent |= changed;
        changed
    }

    /// Whether `view` is another one than before.
    pub(super) fn switch_view(&mut self, view: ViewKind) -> bool {
        if self.state.view == view {
            return false;
        }
        let next = self.left.remove(&view).unwrap_or_default();
        let state = &mut self.state;
        let left = Left {
            selected_entity_id: std::mem::replace(
                &mut state.selected_entity_id,
                next.selected_entity_id,
            ),
            selected_process: std::mem::replace(&mut state.selected_process, next.selected_process),
            filter: std::mem::replace(&mut state.filter, next.filter),
        };
        self.left.insert(state.view, left);
        state.view = view;
        self.unsent = true;
        true
    }

    /// Hands it to the Manager if it is new; with a full queue the next
    /// batch does.
    pub(super) fn send<S: CommandSink + ?Sized>(&mut self, sink: &S) {
        if self.unsent && sink.submit(Command::Show(self.state.clone())).is_ok() {
            self.unsent = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::process_key;

    #[test]
    fn a_view_shows_again_what_it_showed_when_it_was_left() {
        let mut wanted = Wanted::default();
        assert!(!wanted.switch_view(ViewKind::Overview), "it shows already");
        wanted.change(|state| {
            state.selected_process = Some(process_key(7, 90_100));
            state.filter = "train".into();
            state.ascending = true;
        });
        let overview = wanted.state().clone();
        assert!(wanted.switch_view(ViewKind::History));
        let history = wanted.state().clone();
        assert_eq!(history.selected_process, None);
        assert_eq!(history.filter, "");
        assert!(history.ascending, "the order is every view's");
        assert!(wanted.switch_view(ViewKind::Overview));
        assert_eq!(*wanted.state(), overview);
    }
}
