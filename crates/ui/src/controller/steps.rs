//! Where a key or the wheel leads: along a list, or from page to page.

use crossterm::event::KeyCode;

use crate::num::saturate_u16;
use crate::scene::Pages;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

impl Step {
    pub(super) const fn of(key: KeyCode) -> Option<Self> {
        Some(match key {
            KeyCode::Up | KeyCode::Char('k') => Self::Up,
            KeyCode::Down | KeyCode::Char('j') => Self::Down,
            KeyCode::PageUp => Self::PageUp,
            KeyCode::PageDown => Self::PageDown,
            KeyCode::Home | KeyCode::Char('g' | '<') => Self::First,
            KeyCode::End | KeyCode::Char('G' | '>') => Self::Last,
            _ => return None,
        })
    }

    /// The row it leads to from row `at` of a list of `count`, of which
    /// `shown` are in sight.
    pub(super) fn row(self, at: Option<usize>, count: usize, shown: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        // One row stays in sight.
        let page = shown.saturating_sub(1).max(1);
        let row = match (self, at) {
            (Self::Last, _) => last,
            (Self::First, _) | (_, None) => 0,
            (Self::Up, Some(at)) => at.saturating_sub(1),
            (Self::Down, Some(at)) => at + 1,
            (Self::PageUp, Some(at)) => at.saturating_sub(page),
            (Self::PageDown, Some(at)) => at + page,
        };
        Some(row.min(last))
    }

    /// The page it leads to from the `first` asked for, where `pages` lie
    /// around the one shown.
    pub(super) fn page(self, first: u16, pages: Pages) -> u16 {
        let last = pages.above + pages.below;
        let at = usize::from(first).min(last);
        self.row(Some(at), last + 1, 1).map_or(0, saturate_u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_stay_in_the_list() {
        for (step, from, to) in [
            (Step::Down, Some(1), 2),
            (Step::Down, Some(9), 9),
            (Step::Up, Some(0), 0),
            (Step::PageDown, Some(2), 5),
            (Step::PageDown, Some(8), 9),
            (Step::PageUp, Some(2), 0),
            (Step::First, Some(7), 0),
            (Step::Last, None, 9),
            (Step::Up, None, 0),
        ] {
            assert_eq!(step.row(from, 10, 4), Some(to), "{step:?} from {from:?}");
        }
        assert_eq!(Step::Down.row(None, 0, 4), None);
        assert_eq!(Step::PageDown.row(Some(0), 3, 0), Some(1));
    }

    /// Pages count from what was drawn: a page that is no longer there
    /// leaves no key without an effect.
    #[test]
    fn pages_count_from_the_ones_there_are() {
        let pages = |above, below| Pages { above, below };
        assert_eq!(Step::Down.page(0, pages(0, 2)), 1);
        assert_eq!(Step::Down.page(1, pages(0, 2)), 2, "two keys, one drawing");
        assert_eq!(Step::Up.page(9, pages(2, 0)), 1);
        assert_eq!(Step::Last.page(0, pages(0, 4)), 4);
        assert_eq!(Step::Down.page(0, pages(0, 0)), 0);
    }
}
