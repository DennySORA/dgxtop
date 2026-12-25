//! The panels folded away (D-114): a key folds or unfolds one on the next
//! frame. Until the owner folds anything the saved set shows.

use std::collections::BTreeSet;

use dgxtop_core::view::FOLDABLE_PANELS;

#[derive(Debug, Clone, Default)]
pub(crate) struct Folds {
    folded: BTreeSet<&'static str>,
    /// The owner folded or unfolded a panel since the start.
    touched: bool,
}

impl Folds {
    pub(crate) fn contains(&self, panel: &str) -> bool {
        self.folded.contains(panel)
    }

    /// Takes the saved set over; whether it changed what shows.
    pub(crate) fn adopt(&mut self, saved: &[String]) -> bool {
        if self.touched {
            return false;
        }
        let saved: BTreeSet<&'static str> = FOLDABLE_PANELS
            .into_iter()
            .filter(|panel| saved.iter().any(|name| name == panel))
            .collect();
        let new = self.folded != saved;
        self.folded = saved;
        new
    }

    /// Folds `panel`, or unfolds it when folded.
    pub(crate) fn toggle(&mut self, panel: &'static str) {
        self.touched = true;
        if !self.folded.remove(panel) {
            self.folded.insert(panel);
        }
    }

    /// Unfolds the folded panels `of` takes; whether any was.
    pub(crate) fn unfold(&mut self, of: impl Fn(&str) -> bool) -> bool {
        let before = self.folded.len();
        self.folded.retain(|panel| !of(panel));
        let unfolded = self.folded.len() != before;
        self.touched |= unfolded;
        unfolded
    }

    /// The folded panels in the order they are saved in.
    pub(crate) fn panels(&self) -> Vec<String> {
        FOLDABLE_PANELS
            .into_iter()
            .filter(|panel| self.contains(panel))
            .map(str::to_owned)
            .collect()
    }
}
