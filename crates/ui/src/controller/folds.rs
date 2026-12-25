//! The panels folded away (D-114): a key folds or unfolds one on the next
//! frame. Until the user folds anything the saved set shows.

use std::collections::BTreeSet;

use dgxtop_core::view::FOLDABLE_PANELS;

#[derive(Debug, Default)]
pub(super) struct Folds {
    shown: BTreeSet<String>,
    /// The user folded or unfolded a panel since the start.
    touched: bool,
}

impl Folds {
    pub(super) const fn shown(&self) -> &BTreeSet<String> {
        &self.shown
    }

    /// A projection's saved set; whether it changed what shows.
    pub(super) fn adopt(&mut self, saved: &[String]) -> bool {
        let follow = !self.touched && !self.shown.iter().eq(saved.iter());
        if follow {
            self.shown = saved.iter().cloned().collect();
        }
        follow
    }

    /// Folds `panel`, or unfolds it when folded.
    pub(super) fn toggle(&mut self, panel: &str) {
        self.touched = true;
        if !self.shown.remove(panel) {
            self.shown.insert(panel.to_owned());
        }
    }

    /// Unfolds the folded panels `of` takes; whether any was.
    pub(super) fn unfold(&mut self, of: impl Fn(&str) -> bool) -> bool {
        let before = self.shown.len();
        self.shown.retain(|panel| !of(panel));
        let unfolded = self.shown.len() != before;
        self.touched |= unfolded;
        unfolded
    }

    /// The folded panels in their canonical order.
    pub(super) fn panels(&self) -> Vec<String> {
        FOLDABLE_PANELS
            .iter()
            .filter(|panel| self.shown.contains(**panel))
            .map(|panel| (*panel).to_owned())
            .collect()
    }
}
