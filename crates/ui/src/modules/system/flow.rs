//! The panels of a System page in their places (D-187): charts at the left,
//! words at the right, on a narrow screen all of them under each other. What
//! needs more rows than there are goes on in the next column, and after the
//! last one on the next page. A blank row always stands between two panels.
//! Rows that are left over make charts taller and facts looser, and the
//! columns of the last page end near each other, so no panel stands half
//! empty beside a crowded one.

use std::collections::VecDeque;

use dgxtop_core::view::system_side_columns;
use ratatui::layout::Rect;

use super::facts::Facts;
use super::sections::Section;
use super::strips::{BORDERS, Group, Heads, draw_group};
use crate::modules::Show;
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{ARROWS_TURN, Tail, page_tails, split_columns};

/// A panel of so many rows goes on in the next column when it begins at the
/// foot of one that still has so many; a shorter one stays in one piece.
const LONG: u16 = 12;
const WORTH_STARTING: u16 = 6;
/// On the last page, where there is room, only one of so many rows is cut.
const VERY_LONG: u16 = 24;
/// The blank rows between two panels: those that touch are hard to tell
/// apart.
pub(super) const GAP: u16 = 1;

/// One panel of a column.
#[derive(Debug, Clone)]
pub(super) enum Part {
    Charts(Group),
    Facts(Facts),
    Words(Section),
}

impl Part {
    /// The rows it needs at least in `width` columns.
    fn least(&self, width: u16) -> u16 {
        match self {
            Self::Charts(group) => group.least(),
            Self::Facts(facts) => facts.least(width),
            Self::Words(section) => section.least(),
        }
    }

    /// The rows it needs with a blank one between its entries; `None` for
    /// charts, which grow instead.
    fn airy(&self) -> Option<u16> {
        match self {
            Self::Charts(_) => None,
            Self::Facts(facts) => Some(facts.airy()),
            Self::Words(section) => Some(section.airy()),
        }
    }

    /// What of it fills `rows` rows in `width` columns, and the rest of it.
    fn split(self, rows: u16, width: u16) -> (Self, Option<Self>) {
        match self {
            Self::Charts(group) => {
                let (start, rest) = group.split(rows);
                (Self::Charts(start), rest.map(Self::Charts))
            }
            Self::Facts(facts) => {
                let (start, rest) = facts.split(rows, width);
                (Self::Facts(start), rest.map(Self::Facts))
            }
            Self::Words(section) => {
                let (start, rest) = section.split(rows);
                (Self::Words(start), rest.map(Self::Words))
            }
        }
    }

    fn draw(
        self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        is_airy: bool,
        heads: &Heads<'_>,
        theme: &ThemePalette,
    ) {
        match self {
            Self::Charts(group) => draw_group(canvas, area, group, heads, theme),
            Self::Facts(facts) => facts.draw(canvas, area, is_airy, theme),
            Self::Words(section) => section.draw(canvas, area, is_airy, theme),
        }
    }
}

/// Panels in columns of one size, some of them beside each other on a page.
#[derive(Debug)]
pub(super) struct Flow {
    columns: Vec<Vec<Part>>,
    beside: usize,
}

impl Flow {
    /// Lays out `parts` in columns as large as `column`, `beside` of them a
    /// page.
    pub(super) fn new(parts: Vec<Part>, column: Rect, beside: usize) -> Self {
        let beside = beside.max(1);
        let mut rest = VecDeque::from(parts);
        let mut columns = Vec::new();
        while !rest.is_empty() {
            let of_the_page = rest.clone();
            let mut page = page_of(&mut rest, column, beside, LONG);
            if rest.is_empty() && beside > 1 {
                page = balanced(&of_the_page, column, beside).unwrap_or(page);
            }
            columns.append(&mut page);
        }
        Self { columns, beside }
    }

    pub(super) const fn pages(&self) -> usize {
        self.columns.len().div_ceil(self.beside)
    }

    /// Whether the first page has something in all of its columns: what is
    /// less than that looks better in fewer and wider ones.
    pub(super) const fn fills_a_page(&self) -> bool {
        self.columns.len() >= self.beside
    }

    /// Draws the columns of `page`, or of the last one there is, into
    /// `areas`.
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        areas: &[Rect],
        page: usize,
        heads: &Heads<'_>,
        theme: &ThemePalette,
    ) {
        let page = page.min(self.pages().saturating_sub(1));
        let columns = self.columns.iter().skip(page * self.beside);
        for (area, parts) in areas.iter().zip(columns) {
            let spread = Spread::of(parts, *area);
            let mut y = area.y;
            for (part, height) in parts.iter().zip(spread.heights) {
                let height = height.min(area.bottom().saturating_sub(y));
                let place = Rect { y, height, ..*area };
                let part = part.clone();
                part.draw(canvas, place, spread.is_airy, heads, theme);
                y += height + GAP;
            }
        }
    }
}

/// Takes from `rest` what fills `beside` columns as large as `column`; a
/// panel of `long` rows may be cut to go on in the next one.
fn page_of(rest: &mut VecDeque<Part>, column: Rect, beside: usize, long: u16) -> Vec<Vec<Part>> {
    let mut columns: Vec<Vec<Part>> = Vec::new();
    let mut left = 0;
    while let Some(part) = rest.pop_front() {
        let least = part.least(column.width);
        let goes_on = least >= long && left >= WORTH_STARTING;
        if least > left && !goes_on {
            if columns.len() == beside {
                rest.push_front(part);
                break;
            }
            columns.push(Vec::new());
            left = column.height;
        }
        let (start, more) = part.split(left, column.width);
        left = left.saturating_sub(start.least(column.width) + GAP);
        if let Some(last) = columns.last_mut() {
            last.push(start);
        }
        if let Some(more) = more {
            left = 0;
            rest.push_front(more);
        }
    }
    columns
}

/// `parts` in `beside` columns that need as few rows as they can: what is
/// left for the last page would else stand in the first of them alone. One
/// that is not very long is cut only where they would not fit else.
fn balanced(parts: &VecDeque<Part>, column: Rect, beside: usize) -> Option<Vec<Vec<Part>>> {
    let needed = || parts.iter().map(|part| part.least(column.width));
    let even = needed().sum::<u16>().div_ceil(saturate_u16(beside));
    let fitting = needed().filter(|rows| *rows <= column.height);
    let least = fitting.fold(even.min(column.height), u16::max);
    let within = |long: u16| {
        (least..=column.height).find_map(|height| {
            let mut rest = parts.clone();
            let columns = page_of(&mut rest, Rect { height, ..column }, beside, long);
            rest.is_empty().then_some(columns)
        })
    };
    within(VERY_LONG).or_else(|| within(LONG))
}

/// Draws `charts` at the left and `words` at the right of `area`, or all of
/// them under each other where it is narrow; what to say of the other pages.
pub(super) fn draw_panes(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (charts, words): (Vec<Group>, Vec<Part>),
    heads: &Heads<'_>,
    show: &Show<'_>,
) -> Vec<Tail> {
    let side = system_side_columns(area.width);
    let charts = charts.into_iter().map(Part::Charts);
    let panes = if side == 0 {
        vec![(area, charts.chain(words).collect())]
    } else {
        let (left, right) = split_columns(area, area.width - side - 1);
        vec![(left, charts.collect()), (right, words)]
    };
    let flows = panes.into_iter();
    let flows = flows.map(|(area, parts)| (area, Flow::new(parts, area, 1)));
    let flows: Vec<(Rect, Flow)> = flows.collect();
    let counts = flows.iter().map(|(_, flow)| flow.pages());
    let count = counts.max().unwrap_or(0).max(1);
    let page = show.ui.page().min(count - 1);
    canvas.pages(page, count - 1 - page);
    // A side with fewer pages keeps its last one.
    for (area, flow) in flows {
        flow.draw(canvas, &[area], page, heads, show.theme);
    }
    page_tails((page, count), Vec::new(), "panel", ARROWS_TURN)
}

/// How the panels of a column stand in it: with the gaps between them they
/// have all of its rows.
#[derive(Debug, PartialEq, Eq)]
struct Spread {
    heights: Vec<u16>,
    /// A blank row stands between the entries of all panels, or of none.
    is_airy: bool,
}

impl Spread {
    fn of(parts: &[Part], area: Rect) -> Self {
        let least = parts.iter().map(|part| part.least(area.width));
        let mut heights: Vec<u16> = least.collect();
        let gaps = GAP * saturate_u16(parts.len().saturating_sub(1));
        let needed = heights.iter().sum::<u16>() + gaps;
        let mut left = area.height.saturating_sub(needed);
        loosen(parts, &mut heights, &mut left);
        raise(parts, &mut heights, &mut left, true);
        let is_airy = air(parts, &mut heights, &mut left);
        let is_whole = |part: &Part| matches!(part, Part::Charts(group) if group.stack.is_some());
        let whole = parts.iter().position(is_whole);
        if whole.is_none() {
            raise(parts, &mut heights, &mut left, false);
        }
        // One whole chart takes what is not enough for all strips of a
        // panel; without one the last panel reaches down to the end.
        let taker = whole.unwrap_or_else(|| parts.len().saturating_sub(1));
        if let Some(height) = heights.get_mut(taker) {
            *height += left;
        }
        Self { heights, is_airy }
    }
}

/// Gives facts a row each where `left` rows allow, those first that need the
/// fewest for it.
fn loosen(parts: &[Part], heights: &mut [u16], left: &mut u16) {
    let mut wanted: Vec<(u16, usize)> = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        if let Part::Facts(facts) = part {
            wanted.push((facts.loose().saturating_sub(heights[at]), at));
        }
    }
    wanted.sort_unstable();
    for (more, at) in wanted {
        if more <= *left {
            heights[at] += more;
            *left -= more;
        }
    }
}

/// Makes all strips of a panel one row taller while `left` rows are enough
/// for it, the panel first that is the farthest from as tall as it gets; if
/// it `ends` there, none gets taller than that.
fn raise(parts: &[Part], heights: &mut [u16], left: &mut u16, ends: bool) {
    let growing = |part: &Part| match part {
        Part::Charts(group) if group.stack.is_none() => {
            Some((saturate_u16(group.strips.len()), group.tallest))
        }
        _ => None,
    };
    loop {
        let growing = parts.iter().enumerate().filter_map(|(at, part)| {
            let (count, tallest) = growing(part)?;
            let each = (heights[at] - BORDERS).checked_div(count)?;
            let is_growing = count <= *left && (each < tallest || !ends);
            is_growing.then_some((each * 100 / tallest, at, count))
        });
        let Some((_, at, count)) = growing.min() else {
            break;
        };
        heights[at] += count;
        *left -= count;
    }
}

/// Puts a blank row between the entries of the panels where `left` rows are
/// enough for all of them, and says so: a crowded one beside an airy one
/// reads as if it were less.
fn air(parts: &[Part], heights: &mut [u16], left: &mut u16) -> bool {
    let wanted = parts.iter().map(Part::airy).zip(heights.iter());
    let more: Vec<u16> = wanted
        .map(|(airy, height)| airy.map_or(0, |airy| airy.saturating_sub(*height)))
        .collect();
    let all: u16 = more.iter().sum();
    let is_airy = all <= *left;
    if is_airy {
        for (height, more) in heights.iter_mut().zip(more) {
            *height += more;
        }
        *left -= all;
    }
    is_airy
}

#[cfg(test)]
mod tests {
    use ratatui::style::Color;
    use ratatui::text::Span;

    use super::super::facts::Fact;
    use super::super::strips::{Stack, Strip};
    use super::*;
    use crate::color::Rgb;
    use crate::stage::at_rest;
    use crate::theme::Subject;
    use crate::widgets::Chart;

    /// A panel of so many rows, all of them strips or the legend of a stack.
    fn charts(rows: usize, is_stacked: bool) -> Part {
        let title = ("charts", Subject::Board);
        let strips = vec![Strip::default(); rows];
        if !is_stacked {
            return Part::Charts(Group::of(title, strips).unwrap());
        }
        let chart = Chart::of_bars(&[Some(1.0)], None, Rgb::default());
        let legend = strips;
        Part::Charts(Group::stacked(title, Stack { chart, legend }, Vec::new()))
    }

    fn facts(count: usize) -> Part {
        let fact = |_| Some(Fact::new("tasks", vec![Span::raw("3438")]));
        let title = ("facts", Subject::Kernel);
        Part::Facts(Facts::of(title, (0..count).map(fact), ThemePalette::dark()).unwrap())
    }

    fn words(title: &'static str, rows: usize) -> Part {
        let mut section = Section::new(vec![Span::raw(title)], 40);
        for row in 1..=rows {
            section.row(vec![Span::raw(format!("{title} row {row}"))]);
        }
        Part::Words(section)
    }

    const fn column(rows: u16) -> Rect {
        Rect::new(0, 0, 50, rows)
    }

    fn heights(parts: &[Part], column: Rect) -> Vec<u16> {
        Spread::of(parts, column).heights
    }

    #[test]
    fn the_rows_left_over_make_all_strips_of_a_panel_taller() {
        let parts = [charts(6, true), charts(9, false), charts(2, false)];
        assert_eq!(heights(&parts, column(25)), [8, 11, 4]);
        // Two rows are enough for the two strips, the odd one is the
        // stack's.
        assert_eq!(heights(&parts, column(28)), [9, 11, 6]);
        // The lowest strips come first.
        assert_eq!(heights(&parts, column(38)), [8, 20, 8]);
        let whole = heights(&parts, column(82));
        assert_eq!(whole.iter().sum::<u16>(), 80, "no row stays blank");
    }

    /// Facts stand two in a row until there are rows for all of them, and
    /// the last panel goes down to the end.
    #[test]
    fn facts_get_looser_where_there_is_room() {
        let parts = [facts(6), facts(4)];
        assert_eq!(heights(&parts, column(10)), [5, 4]);
        assert_eq!(heights(&parts, column(12)), [5, 6]);
        assert_eq!(heights(&parts, column(15)), [8, 6]);
        assert_eq!(heights(&parts, column(20)), [8, 11]);
        assert_eq!(heights(&[], column(20)), [0; 0]);
    }

    /// A blank row stands between two panels, however little room there is:
    /// what needs it goes on in the next column.
    #[test]
    fn panels_never_touch() {
        let three = || vec![words("a", 4), words("b", 4), words("c", 4)];
        assert_eq!(laid_out(three(), 20), [[6, 6, 6]]);
        assert_eq!(laid_out(three(), 19), [[6, 6].as_slice(), &[6]]);
        let is_airy = |rows| {
            let Spread { heights, is_airy } = Spread::of(&three(), column(rows));
            let all = heights.iter().sum::<u16>() + 2 * GAP;
            assert_eq!(all, rows, "no row stays without use");
            is_airy
        };
        assert!(!is_airy(20) && !is_airy(28) && is_airy(29));
        let area = column(20);
        let flow = Flow::new(three(), area, 1);
        let (heads, theme) = (Heads::of_the_system(), ThemePalette::dark());
        let shown = at_rest(area, |canvas| flow.draw(canvas, &[area], 0, &heads, theme));
        for row in [6, 13] {
            assert_eq!(shown.row(row).trim(), "", "{}", shown.text());
            assert_eq!(shown[(0, row)].bg, Color::Reset, "{row}");
        }
    }

    /// The last panel reaches down to the end, but its entries stand as
    /// close as those of the others.
    #[test]
    fn what_is_left_over_loosens_no_single_panel() {
        let parts = vec![words("a", 9), words("b", 2)];
        let flow = Flow::new(parts, column(20), 1);
        let area = Rect::new(0, 0, 50, 20);
        let heads = Heads::of_the_system();
        let theme = ThemePalette::dark();
        let shown = at_rest(area, |canvas| flow.draw(canvas, &[area], 0, &heads, theme));
        let row = |text: &str| shown.row_of(text).unwrap();
        assert_eq!(row("b row 2"), row("b row 1") + 1, "{}", shown.text());
        assert_eq!(shown.row(11).trim(), "", "{}", shown.text());
    }

    /// Entries stand apart where there is room for that in all panels, not
    /// in one of them.
    #[test]
    fn a_blank_row_stands_between_all_entries_or_none() {
        let parts = [facts(4), words("a", 3)];
        assert_eq!(heights(&parts, column(13)), [6, 6]);
        assert_eq!(heights(&parts, column(16)), [6, 9]);
        assert_eq!(heights(&parts, column(17)), [9, 7]);
        assert_eq!(heights(&parts, column(20)), [9, 10]);
        // Charts grow first, and take what is left after that too.
        let parts = [charts(2, false), facts(4)];
        assert_eq!(heights(&parts, column(17)), [10, 6]);
        assert_eq!(heights(&parts, column(20)), [10, 9]);
        assert_eq!(heights(&parts, column(28)), [18, 9]);
    }

    /// What is left for the last page stands in all of its columns, not in
    /// the first one alone; a full page stays as it is.
    #[test]
    fn the_columns_of_the_last_page_end_near_each_other() {
        let rows = |parts: Vec<Part>| -> Vec<u16> {
            let flow = Flow::new(parts, column(20), 2);
            let columns = flow.columns.iter();
            let least = |parts: &Vec<Part>| parts.iter().map(|part| part.least(50)).sum();
            columns.map(least).collect()
        };
        let four = || (0..4).map(|_| words("a", 3)).collect::<Vec<_>>();
        assert_eq!(rows(four()), [10, 10]);
        assert_eq!(rows(vec![words("a", 9), words("b", 2)]), [11, 4]);
        assert_eq!(rows(vec![words("a", 9)]), [11]);
        let full = [vec![words("a", 18), words("b", 18)], four()].concat();
        assert_eq!(rows(full), [20, 20, 10, 10]);
        assert_eq!(rows(Vec::new()), [0; 0]);
        // A panel is not cut where all fit without that.
        let near = vec![words("a", 3), words("b", 12), words("c", 9), words("d", 1)];
        assert_eq!(rows(near), [19, 14]);
        let far = vec![words("a", 1), words("b", 17), words("c", 9)];
        assert_eq!(rows(far), [18, 17]);
        // Nor for columns of one length, unless it is a very long one.
        let columns = |parts: Vec<Part>, rows| -> Vec<Vec<u16>> {
            let flow = Flow::new(parts, column(rows), 2);
            let least = |part: &Part| part.least(50);
            let columns = flow.columns.iter();
            columns.map(|it| it.iter().map(least).collect()).collect()
        };
        let short = vec![words("a", 5), words("b", 14), words("c", 2), words("d", 1)];
        assert_eq!(columns(short, 43), [[7, 16], [4, 3]]);
        let long = vec![words("a", 6), words("b", 26), words("c", 2)];
        assert_eq!(columns(long, 40), [[8, 19], [11, 4]]);
    }

    /// The rows of each panel in each column.
    fn laid_out(parts: Vec<Part>, rows: u16) -> Vec<Vec<u16>> {
        let flow = Flow::new(parts, column(rows), 1);
        let columns = flow.columns.iter();
        let least = |parts: &Vec<Part>| parts.iter().map(|part| part.least(50)).collect();
        columns.map(least).collect()
    }

    #[test]
    fn a_column_holds_what_fits_and_a_long_panel_goes_on_in_the_next() {
        let three = || vec![charts(6, true), charts(9, false), charts(2, false)];
        assert_eq!(laid_out(three(), 25), [[8, 11, 4].as_slice()]);
        // A short one is not cut in two.
        assert_eq!(laid_out(three(), 20), [[8, 11].as_slice(), &[4]]);
        assert_eq!(laid_out(vec![words("a", 28)], 20), [[20], [12]]);
        let both = vec![words("a", 8), words("b", 14)];
        assert_eq!(laid_out(both, 20), [[10, 9].as_slice(), &[9]]);
        assert_eq!(laid_out(Vec::new(), 20), [[0; 0]; 0]);
        // One chart beside its legend is never cut.
        assert_eq!(laid_out(vec![charts(28, true)], 20), [[30]]);
    }

    /// What tells the most gets the most rows.
    #[test]
    fn the_strips_that_may_be_taller_grow_first() {
        let mut volts = charts(7, false);
        let mut watts = charts(2, false);
        for (part, most) in [(&mut watts, 8), (&mut volts, 2)] {
            if let Part::Charts(group) = part {
                group.tallest = most;
            }
        }
        assert_eq!(heights(&[watts, volts], column(35)), [18, 16]);
    }

    #[test]
    fn what_does_not_fit_goes_on_in_the_next_column_and_page() {
        let screens = |beside: u16| -> Vec<String> {
            let parts = vec![words("a", 3), words("b", 2), words("c", 10)];
            let flow = Flow::new(parts, Rect::new(0, 0, 40, 10), usize::from(beside));
            let pages = (0..flow.pages()).map(|page| {
                let screen = at_rest(Rect::new(0, 0, 40 * beside, 10), |canvas| {
                    let areas = (0..beside).map(|column| Rect::new(40 * column, 0, 40, 10));
                    let areas: Vec<Rect> = areas.collect();
                    let heads = Heads::of_the_system();
                    flow.draw(canvas, &areas, page, &heads, ThemePalette::dark());
                });
                screen.text()
            });
            pages.collect()
        };
        let alone = screens(1);
        assert_eq!(alone.len(), 3);
        assert!(alone[0].contains("a row 3") && alone[0].contains("b row 2"));
        assert!(alone[1].contains("c row 8") && !alone[1].contains("c row 9"));
        assert!(alone[2].contains("c row 10") && alone[2].contains(" c "));
        let beside = screens(2);
        assert_eq!(beside.len(), 2);
        assert!(beside[0].contains("b row 2") && beside[0].contains("c row 8"));
    }
}
