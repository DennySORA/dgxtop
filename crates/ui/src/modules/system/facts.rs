//! What the System page says in words (D-187): panels of `key  value` rows
//! at the right of its charts, one row a line or, where rows are short, two
//! beside each other.

use ratatui::layout::Rect;
use ratatui::text::Span;

use super::strips::{BORDERS, split_rows};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{BlockRow, draw_titled_panel, parts_width, write_cut};

/// Between a key and its value, and between two rows beside each other.
const KEY_GAP: u16 = 2;
const BESIDE_GAP: u16 = 2;
/// The narrowest a row beside another one is.
const LEAST_BESIDE: u16 = 20;

/// One thing and what there is to say of it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Fact {
    key: Span<'static>,
    value: Vec<Span<'static>>,
}

impl From<BlockRow> for Fact {
    fn from(row: BlockRow) -> Self {
        Self {
            key: row.key,
            value: row.cells.into_iter().next().unwrap_or_default(),
        }
    }
}

impl Fact {
    pub(super) fn new(key: impl Into<Span<'static>>, value: Vec<Span<'static>>) -> Self {
        Self {
            key: key.into(),
            value,
        }
    }

    /// It goes on with what the one above it tells of.
    fn goes_on(&self) -> bool {
        self.key.content.is_empty()
    }

    fn key_width(&self) -> u16 {
        saturate_u16(self.key.width())
    }

    fn value_width(&self) -> u16 {
        parts_width(&self.value)
    }
}

/// What is said of one subject.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Facts {
    title: Vec<Span<'static>>,
    /// Those that act on what it tells, the fullest first.
    keys: &'static [&'static str],
    told: Vec<Fact>,
}

/// Its rows: how many facts stand beside each other in each.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rows(Vec<usize>);

impl Facts {
    /// The panel of what there is to say, unless that is nothing.
    pub(super) fn of<T: Into<Fact>>(
        (title, subject): (&'static str, Subject),
        facts: impl IntoIterator<Item = Option<T>>,
        theme: &ThemePalette,
    ) -> Option<Self> {
        let facts: Vec<Fact> = facts.into_iter().flatten().map(T::into).collect();
        (!facts.is_empty()).then(|| Self {
            title: vec![Span::styled(title, theme.subject_title(subject))],
            keys: &[],
            told: facts,
        })
    }

    pub(super) const fn keys(mut self, keys: &'static [&'static str]) -> Self {
        self.keys = keys;
        self
    }

    /// ` · note` after the title.
    pub(super) fn noted(mut self, note: Option<Span<'static>>, theme: &ThemePalette) -> Self {
        if let Some(note) = note {
            self.title.extend([theme.aside(" · "), note]);
        }
        self
    }

    /// What of it fills `rows` rows in `width` columns, and the rest of it.
    pub(super) fn split(mut self, rows: u16, width: u16) -> (Self, Option<Self>) {
        let inside = width.saturating_sub(BORDERS);
        let mut dense = self.rows(inside, true).0;
        let rest = split_rows(&mut dense, rows);
        let mut kept: usize = dense.iter().sum();
        while kept > 1 && self.told.get(kept).is_some_and(Fact::goes_on) {
            kept -= 1;
        }
        let rest = rest.map(|_| self.told.split_off(kept));
        let rest = rest.map(|told| Self {
            told,
            title: self.title.clone(),
            ..self
        });
        (self, rest)
    }

    /// One fact a row, or in `width` columns two that are short enough. What
    /// goes on with one always stands under it.
    fn rows(&self, width: u16, is_dense: bool) -> Rows {
        let half = width.saturating_sub(BESIDE_GAP) / 2;
        let key = self.told.iter().map(Fact::key_width).max().unwrap_or(0);
        let is_short = |fact: &Fact| !fact.goes_on() && key + KEY_GAP + fact.value_width() <= half;
        let mut rows = Vec::new();
        let mut left = self.told.as_slice();
        while let Some((first, rest)) = left.split_first() {
            let beside = rest.first().filter(|_| is_dense && half >= LEAST_BESIDE);
            let beside = beside.filter(|_| !rest.get(1).is_some_and(Fact::goes_on));
            let both = is_short(first) && beside.is_some_and(is_short);
            rows.push(if both { 2 } else { 1 });
            left = if both { &rest[1..] } else { rest };
        }
        Rows(rows)
    }

    /// The rows it needs at least in `width` columns with its borders.
    pub(super) fn least(&self, width: u16) -> u16 {
        let inside = width.saturating_sub(BORDERS);
        saturate_u16(self.rows(inside, true).0.len()) + BORDERS
    }

    /// Those with a row for every fact.
    pub(super) fn loose(&self) -> u16 {
        saturate_u16(self.told.len()) + BORDERS
    }

    /// Those with a blank row above each new thing too.
    pub(super) fn airy(&self) -> u16 {
        let things = self.told.iter().skip(1).filter(|fact| !fact.goes_on());
        self.loose().saturating_add(saturate_u16(things.count()))
    }

    /// Draws it into `area`, a row for every fact where there are enough,
    /// and one above each new thing if it `is_airy`.
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        is_airy: bool,
        theme: &ThemePalette,
    ) {
        let inner = draw_titled_panel(canvas, area, &self.title, self.keys, theme);
        let key = self.told.iter().map(Fact::key_width).max().unwrap_or(0) + KEY_GAP;
        let half = inner.width.saturating_sub(BESIDE_GAP) / 2;
        let is_dense = self.loose() > area.height;
        let mut facts = self.told.iter().peekable();
        let mut y = inner.y;
        for count in self.rows(inner.width, is_dense).0 {
            let is_new = facts.peek().is_some_and(|fact| !fact.goes_on());
            y += u16::from(is_airy && is_new && y > inner.y);
            for (at, fact) in (0..).zip(facts.by_ref().take(count)) {
                let x = inner.x + at * (half + BESIDE_GAP);
                let width = if count > 1 { half } else { inner.width };
                let row = Rect::new(x, y, width, 1).intersection(inner);
                draw_fact(canvas, row, fact, key, theme);
            }
            y += 1;
        }
    }
}

/// `key` at the left end of `row`, the value `key_width` columns after it.
fn draw_fact(
    canvas: &mut Canvas<'_>,
    row: Rect,
    fact: &Fact,
    key_width: u16,
    theme: &ThemePalette,
) {
    let style = theme.label_style().patch(fact.key.style);
    canvas.write(row, &fact.key.content, style);
    let left = Rect {
        x: (row.x + key_width).min(row.right()),
        width: row.width.saturating_sub(key_width),
        ..row
    };
    // Whole parts only, but the first of them is there in any case.
    let mut whole = fact.value.len();
    while whole > 1 && parts_width(&fact.value[..whole]) > left.width {
        whole -= 1;
    }
    let is_between = |part: &Span<'_>| part.content.trim() == "·";
    let shown = &fact.value[..whole];
    let shown = match shown.split_last() {
        Some((last, before)) if whole < fact.value.len() && is_between(last) => before,
        _ => shown,
    };
    write_cut(canvas, left, shown);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;

    fn panel(facts: &[(&'static str, &'static str)]) -> Facts {
        let theme = ThemePalette::dark();
        let facts = facts.iter();
        let facts = facts.map(|(key, value)| Some(Fact::new(*key, vec![Span::raw(*value)])));
        Facts::of(("Kernel", Subject::Kernel), facts, theme).unwrap()
    }

    fn drawn(panel: &Facts, rows: u16) -> Vec<String> {
        let area = Rect::new(0, 0, 50, rows);
        let screen = at_rest(area, |canvas| {
            panel.draw(canvas, area, panel.airy() <= rows, ThemePalette::dark());
        });
        (0..rows).map(|row| screen.row(row)).collect()
    }

    const KERNEL: [(&str, &str); 4] = [
        ("tasks", "3438"),
        ("running", "16"),
        ("blocked", "4"),
        ("interrupts", "11113/s"),
    ];

    #[test]
    fn facts_stand_in_one_column_while_there_are_rows_for_it() {
        let kernel = panel(&KERNEL);
        assert_eq!((kernel.least(50), kernel.loose()), (4, 6));
        let roomy = drawn(&kernel, 6);
        assert!(roomy[1].contains("tasks       3438"), "{roomy:?}");
        assert!(roomy[2].contains("running     16"), "{roomy:?}");
        let short = drawn(&kernel, 4);
        assert!(short[1].contains("tasks       3438"), "{short:?}");
        assert!(short[1].contains("running     16"), "{short:?}");
        assert!(short[2].contains("interrupts  11113/s"), "{short:?}");
        // Where there is room for all of them they stand apart.
        assert_eq!(kernel.airy(), 9);
        let airy = drawn(&kernel, 9);
        for (row, text) in [(1, "tasks"), (3, "running"), (5, "blocked")] {
            assert!(airy[row].contains(text), "{airy:?}");
            let after = airy[row + 1].trim_matches('│').trim();
            assert_eq!(after, "", "{airy:?}");
        }
        assert!(drawn(&kernel, 8)[2].contains("running"));
    }

    /// What is too long for half of the width keeps a row for itself.
    #[test]
    fn a_long_fact_is_not_cut_to_save_a_row() {
        let mut facts = KERNEL.to_vec();
        facts.insert(1, ("product", "ASUS ROG STRIX Z790-A GAMING"));
        let machine = panel(&facts);
        assert_eq!(machine.least(50), 6);
        let rows = drawn(&machine, 6);
        assert!(rows[2].contains("ASUS ROG STRIX Z790-A GAMING"), "{rows:?}");
        assert!(rows[3].contains("running") && rows[3].contains("blocked"));
    }

    /// What a drive does stands under what it is, however short both are,
    /// and is not parted from it.
    #[test]
    fn what_goes_on_with_a_fact_stands_under_it() {
        let drive = |name| [(name, "ASM246X"), ("", "r 0 B/s")];
        let drives = panel(&[drive("sda"), drive("sdb"), drive("sdc")].concat());
        assert_eq!((drives.least(50), drives.loose()), (8, 8));
        let (start, rest) = drives.split(5, 50);
        assert_eq!((start.loose(), rest.unwrap().loose()), (4, 6));
        let drives = panel(&[&[("sda", "ASM246X")], &drive("sdb")[..]].concat());
        assert_eq!(drives.least(50), 5, "whose it is stays clear");
        // Nor is it where all things stand apart.
        assert_eq!(drives.airy(), 6);
        let airy = drawn(&drives, 6);
        assert!(
            airy[1].contains("sda") && airy[3].contains("sdb"),
            "{airy:?}"
        );
        assert!(airy[4].contains("r 0 B/s"), "{airy:?}");
    }

    #[test]
    fn a_panel_without_facts_is_none_and_a_tall_one_is_cut() {
        let nothing: [Option<Fact>; 1] = [None];
        let title = ("Kernel", Subject::Kernel);
        assert_eq!(Facts::of(title, nothing, ThemePalette::dark()), None);
        // Too narrow for two beside each other.
        let (start, rest) = panel(&KERNEL).split(4, 30);
        assert_eq!((start.loose(), rest.unwrap().loose()), (4, 4));
        // No row stands alone on the next page.
        let (start, rest) = panel(&KERNEL).split(5, 30);
        assert_eq!((start.loose(), rest.unwrap().loose()), (4, 4));
        assert_eq!(panel(&KERNEL).split(6, 30).1, None);
        // Two beside each other need half of the rows.
        assert_eq!(panel(&KERNEL).split(4, 50).1, None);
        let facts = [KERNEL, KERNEL].concat();
        let (start, rest) = panel(&facts).split(4, 50);
        assert_eq!((start.loose(), rest.unwrap().loose()), (6, 6));
    }
}
