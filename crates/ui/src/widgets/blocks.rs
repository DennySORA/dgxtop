//! Blocks of `key value` rows: all a view says about one thing (D-50). They
//! keep their order, in as few columns as hold them with a blank row between
//! two, else without, and the columns end close together. Blocks that do not
//! all fit go on pages, which `↑`/`↓` turn (D-110), under a divider that
//! says which page shows and what the next one holds (D-116).

use std::ops::Range;

use ratatui::layout::Rect;
use ratatui::text::Span;

use super::bar::{Fill, draw_bar};
use super::rows::RowCursor;
use super::rule::{draw_divider, page_tails};
use crate::color::Rgb;
use crate::format::{display_width, truncate_to_width};
use crate::num::{mark, saturate_u16};
use crate::scene::{Canvas, WHEEL_WIDTH, Wheel};
use crate::theme::ThemePalette;

/// The narrowest column: a key and most values whole.
const LEAST_WIDTH: u16 = 44;
const MOST_COLUMNS: u16 = 4;
/// Columns between two columns of blocks.
const COLUMN_GAP: u16 = 3;
/// Columns between a key and its value.
const KEY_GAP: u16 = 2;
/// Columns between the two values of a table's row.
const CELL_GAP: u16 = 3;
const BAR_WIDTH: u16 = 14;

/// A value: its styled spans.
pub(crate) type Value = Vec<Span<'static>>;

/// What stands before a value and shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Lead {
    /// A fan that turns, by how often the real one does in a minute.
    Fan(f64),
    /// A bar, filled up to a share of 1.
    Bar(f64),
}

impl Lead {
    const fn width(self) -> u16 {
        match self {
            Self::Fan(_) => WHEEL_WIDTH,
            Self::Bar(_) => BAR_WIDTH,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockRow {
    /// Its name, in the color of one unless it has its own.
    pub key: Span<'static>,
    /// The value, or a table's values now and at most.
    pub cells: Vec<Value>,
    pub lead: Option<Lead>,
}

impl BlockRow {
    pub(crate) fn new(key: impl Into<Span<'static>>, value: Value) -> Self {
        Self {
            key: key.into(),
            cells: vec![value],
            lead: None,
        }
    }

    pub(crate) const fn led_by(mut self, lead: Option<Lead>) -> Self {
        self.lead = lead;
        self
    }
}

/// What a view says about one thing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub title: &'static str,
    /// The names of a table's two values.
    pub headings: Option<[&'static str; 2]>,
    pub rows: Vec<BlockRow>,
}

impl Block {
    /// The block of what there is to say, unless that is nothing.
    pub(crate) fn of(
        title: &'static str,
        rows: impl IntoIterator<Item = Option<BlockRow>>,
    ) -> Option<Self> {
        let rows: Vec<BlockRow> = rows.into_iter().flatten().collect();
        (!rows.is_empty()).then_some(Self {
            title,
            headings: None,
            rows,
        })
    }

    /// Names the two values of each of its rows.
    pub(crate) const fn headed(mut self, headings: [&'static str; 2]) -> Self {
        self.headings = Some(headings);
        self
    }

    /// Its title and its rows.
    fn height(&self) -> u16 {
        saturate_u16(self.rows.len()).saturating_add(1)
    }
}

/// Draws into `area` the divider and under it page `page` of `blocks`, or
/// the last one where there are fewer.
pub(crate) fn draw_blocks(
    canvas: &mut Canvas<'_>,
    area: Rect,
    blocks: &[Block],
    page: usize,
    theme: &ThemePalette,
) {
    let mut rows = RowCursor::new(area);
    let Some(divider) = rows.next_row() else {
        return;
    };
    let under = rows.rest().unwrap_or_default();
    let pages = if under.is_empty() {
        Vec::new()
    } else {
        paginate(blocks, (under.width, under.height))
    };
    let last = pages.len().saturating_sub(1);
    let shown = page.min(last);
    let next = pages.get(shown + 1).map(|page| &blocks[page.blocks()]);
    let next = next
        .into_iter()
        .flatten()
        .map(|block| block.title.to_owned());
    let tails = page_tails((shown, pages.len()), &next.collect::<Vec<_>>(), "section");
    draw_divider(canvas, divider, &tails, theme);
    canvas.pages(shown, last - shown);
    if let Some(page) = pages.get(shown) {
        page.draw(canvas, under, blocks, theme);
    }
}

/// The rows of the divider and all of `blocks` in `width` columns, with as
/// many of them beside each other as show their rows whole.
pub(crate) fn blocks_height(blocks: &[Block], width: u16) -> u16 {
    let heights: Vec<u16> = blocks.iter().map(Block::height).collect();
    let shows_all = |columns: &Vec<Range<usize>>| {
        let room = column_width(width, columns.len());
        let mut columns = columns.iter();
        columns.all(|column| widths(&blocks[column.clone()]).whole() <= room)
    };
    let counts = (1..=most_columns(width)).rev();
    let mut layouts = counts.map(|count| balanced(&heights, 0..blocks.len(), count));
    let columns = layouts.find(shows_all);
    let columns = columns.unwrap_or_else(|| balanced(&heights, 0..blocks.len(), 1));
    tallest(&heights, &columns, 1).saturating_add(1)
}

fn most_columns(width: u16) -> u16 {
    (width.saturating_add(COLUMN_GAP) / (LEAST_WIDTH + COLUMN_GAP)).clamp(1, MOST_COLUMNS)
}

/// How wide each of `count` columns is.
fn column_width(width: u16, count: usize) -> u16 {
    let count = saturate_u16(count).max(1);
    (width.saturating_sub(COLUMN_GAP * (count - 1)) / count).max(1)
}

/// What the rows of a column need: their keys, and their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Widths {
    keys: u16,
    values: u16,
}

impl Widths {
    const fn whole(self) -> u16 {
        self.keys + KEY_GAP + self.values
    }
}

fn widths(blocks: &[Block]) -> Widths {
    let rows = || blocks.iter().flat_map(|block| &block.rows);
    let values = |row: &BlockRow| {
        let cells = row.cells.iter().map(|value| width_of(value));
        let cells = cells.reduce(|before, value| before + CELL_GAP + value);
        cells.unwrap_or(0) + row.lead.map_or(0, |lead| lead.width() + 1)
    };
    Widths {
        keys: saturate_u16(rows().map(|row| row.key.width()).max().unwrap_or(0)),
        values: rows().map(values).max().unwrap_or(0),
    }
}

/// The blocks of one page and where they stand.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Page {
    /// The blocks of each column, as positions in the list of all.
    columns: Vec<Range<usize>>,
    column_width: u16,
    /// Blank rows between two blocks of a column.
    gap: u16,
}

/// `blocks` on pages of `width` × `rows`: each holds what fits from where
/// the one before stopped, and at least one block, cut at the foot.
fn paginate(blocks: &[Block], (width, rows): (u16, u16)) -> Vec<Page> {
    let heights: Vec<u16> = blocks.iter().map(Block::height).collect();
    let most = most_columns(width);
    let mut pages = Vec::new();
    let mut start = 0;
    while start < heights.len() {
        let fitting = filled(&heights, start..heights.len(), most, rows);
        let end = fitting.last().map_or(start + 1, |column| column.end);
        let layouts = [1, 0]
            .into_iter()
            .flat_map(|gap| (1..=most).map(move |count| (gap, count)));
        let mut layouts = layouts.map(|(gap, count)| (gap, balanced(&heights, start..end, count)));
        let fitting = layouts.find(|(gap, columns)| tallest(&heights, columns, *gap) <= rows);
        let (gap, columns) = fitting.unwrap_or_else(|| (0, balanced(&heights, start..end, 1)));
        pages.push(Page {
            column_width: column_width(width, columns.len()),
            gap,
            columns,
        });
        start = end;
    }
    pages
}

/// The rows of the tallest of `columns` with `gap` rows between its blocks.
fn tallest(heights: &[u16], columns: &[Range<usize>], gap: u16) -> u16 {
    let height = |column: &Range<usize>| {
        let gaps = gap.saturating_mul(saturate_u16(column.len()).saturating_sub(1));
        let blocks = heights[column.clone()].iter().copied();
        blocks.fold(gaps, u16::saturating_add)
    };
    columns.iter().map(height).max().unwrap_or(0)
}

/// The blocks `of` in at most `count` columns, the tallest as short as it
/// can be.
fn balanced(heights: &[u16], of: Range<usize>, count: u16) -> Vec<Range<usize>> {
    let least = heights[of.clone()].iter().copied().max().unwrap_or(0);
    let mut columns = (least..=u16::MAX).map(|rows| filled(heights, of.clone(), count, rows));
    let holds_all =
        |columns: &Vec<Range<usize>>| columns.last().is_none_or(|last| last.end == of.end);
    columns.find(holds_all).unwrap_or_default()
}

/// As many of the blocks `of` as `count` columns of `rows` rows hold, each
/// column filled before the next.
fn filled(heights: &[u16], of: Range<usize>, count: u16, rows: u16) -> Vec<Range<usize>> {
    let mut columns: Vec<Range<usize>> = Vec::new();
    let mut left = 0;
    for index in of {
        let height = heights[index];
        if height > left {
            if height > rows || columns.len() == usize::from(count) {
                break;
            }
            columns.push(index..index);
            left = rows;
        }
        if let Some(column) = columns.last_mut() {
            column.end = index + 1;
        }
        left -= height;
    }
    columns
}

impl Page {
    fn blocks(&self) -> Range<usize> {
        let first = self.columns.first().map_or(0, |column| column.start);
        first..self.columns.last().map_or(first, |column| column.end)
    }

    fn draw(&self, canvas: &mut Canvas<'_>, area: Rect, blocks: &[Block], theme: &ThemePalette) {
        let mut x = area.x;
        for column in &self.columns {
            let place = Rect {
                x,
                width: self.column_width.min(area.right().saturating_sub(x)),
                ..area
            };
            draw_column(canvas, place, &blocks[column.clone()], self.gap, theme);
            x = x.saturating_add(self.column_width + COLUMN_GAP);
        }
    }
}

/// Draws `blocks` under each other, their keys as wide as the widest.
fn draw_column(
    canvas: &mut Canvas<'_>,
    area: Rect,
    blocks: &[Block],
    gap: u16,
    theme: &ThemePalette,
) {
    let mut rows = RowCursor::new(area);
    let first = area.x + (widths(blocks).keys + KEY_GAP).min(area.width);
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            rows.take(gap);
        }
        let tables = block.rows.iter().filter(|row| row.cells.len() > 1);
        let values = tables
            .filter_map(|row| row.cells.first())
            .map(|value| width_of(value));
        let second = first + values.max().unwrap_or(0) + CELL_GAP;
        let columns = [first, second.min(area.right())];
        if let Some(row) = rows.next_row() {
            draw_title(canvas, row, block, columns, theme);
        }
        for block_row in &block.rows {
            if let Some(row) = rows.next_row() {
                draw_row(canvas, row, block_row, columns, theme);
            }
        }
    }
}

/// `Clocks ───── now ─── max ──`: the title on a line that names a table's
/// values over them.
fn draw_title(
    canvas: &mut Canvas<'_>,
    row: Rect,
    block: &Block,
    columns: [u16; 2],
    theme: &ThemePalette,
) {
    canvas.write(
        row,
        &"─".repeat(usize::from(row.width)),
        theme.border_style(),
    );
    canvas.write(row, &format!("{} ", block.title), theme.title_style());
    for (heading, x) in block.headings.iter().flatten().zip(columns) {
        let place = from(row, x.saturating_sub(1));
        canvas.write(place, &format!(" {heading} "), theme.label_style());
    }
}

/// `graphics      180 MHz    3090 MHz`: the key, then the values, each cut
/// where the row ends.
fn draw_row(
    canvas: &mut Canvas<'_>,
    row: Rect,
    BlockRow { key, cells, lead }: &BlockRow,
    [first, second]: [u16; 2],
    theme: &ThemePalette,
) {
    canvas.write(row, &key.content, theme.label_style().patch(key.style));
    let Some(value) = cells.first() else { return };
    let color = value.first().and_then(|span| span.style.fg);
    let color = color.unwrap_or(theme.text).into();
    let place = lead.map_or(first, |lead| {
        draw_lead(canvas, from(row, first), lead, color, theme)
    });
    draw_value(canvas, from(row, place), value);
    if let Some(most) = cells.get(1) {
        draw_value(canvas, from(row, second), most);
    }
}

/// Draws `lead` at the start of `row`; the column its value starts at.
fn draw_lead(
    canvas: &mut Canvas<'_>,
    row: Rect,
    lead: Lead,
    color: Rgb,
    theme: &ThemePalette,
) -> u16 {
    let place = Rect {
        width: lead.width().min(row.width),
        ..row
    };
    match lead {
        Lead::Fan(rpm) => canvas.wheel(Wheel {
            x: place.x,
            y: place.y,
            rpm: mark(rpm),
            color,
        }),
        Lead::Bar(share) => draw_bar(canvas, place, &Fill::up_to(Some(share), None), theme),
    }
    place.right() + 1
}

/// Writes `value`; the span that does not fit ends in `…`.
fn draw_value(canvas: &mut Canvas<'_>, mut place: Rect, value: &[Span<'static>]) {
    for span in value {
        let text = truncate_to_width(&span.content, usize::from(place.width));
        canvas.write(place, &text, span.style);
        if text != span.content {
            break;
        }
        place = from(place, place.x + saturate_u16(display_width(&text)));
    }
}

/// What is left of `row` from column `x` on.
fn from(row: Rect, x: u16) -> Rect {
    let x = x.clamp(row.x, row.right());
    Rect {
        x,
        width: row.right() - x,
        ..row
    }
}

fn width_of(value: &[Span<'static>]) -> u16 {
    saturate_u16(value.iter().map(Span::width).sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Screen, at_rest};

    /// Blocks of `heights` rows each, their titles included.
    fn blocks(heights: &[usize]) -> Vec<Block> {
        let titles = ["one", "two", "three", "four", "five", "six"];
        let titles = titles.into_iter().cycle();
        let block = |(height, title): (&usize, _)| {
            let rows = (1..*height).map(|_| Some(BlockRow::new("key", vec!["value".into()])));
            Block::of(title, rows).unwrap()
        };
        heights.iter().zip(titles).map(block).collect()
    }

    /// The blocks of an RTX 5080.
    const GPU: [usize; 12] = [5, 4, 5, 9, 6, 6, 7, 5, 6, 8, 7, 4];

    /// Where the columns of each page end.
    fn columns(heights: &[usize], size: (u16, u16)) -> Vec<Vec<usize>> {
        let pages = paginate(&blocks(heights), size).into_iter();
        let ends = |page: Page| page.columns.iter().map(|column| column.end).collect();
        pages.map(ends).collect()
    }

    #[test]
    fn as_few_columns_as_hold_the_blocks_end_close_together() {
        assert_eq!(columns(&GPU, (134, 100)), [[12]]);
        assert_eq!(columns(&GPU, (134, 60)), [[6, 12]]);
        assert_eq!(columns(&GPU, (181, 30)), [[4, 8, 12]]);
        assert_eq!(columns(&[], (134, 30)), [[0; 0]; 0]);
        let wide = paginate(&blocks(&GPU), (134, 60));
        assert_eq!((wide[0].column_width, wide[0].gap), (65, 1));
        let tight = paginate(&blocks(&[5, 5, 5]), (60, 15));
        assert_eq!((tight[0].column_width, tight[0].gap), (60, 0));
        // A blank row between two comes before a column less.
        let airy = paginate(&blocks(&[5, 5, 5]), (134, 15));
        assert_eq!((airy[0].columns.len(), airy[0].gap), (2, 1));
    }

    /// A view that has the room asks for no more rows than its blocks need
    /// beside each other, and gets them so; a long value keeps its column
    /// wide enough.
    #[test]
    fn blocks_stand_beside_each_other_while_all_is_whole() {
        let mut all = blocks(&[5, 5, 5, 5]);
        assert_eq!(
            [60, 134, 211].map(|width| blocks_height(&all, width)),
            [24, 12, 6]
        );
        all[2].rows[0] = BlockRow::new("key", vec!["x".repeat(60).into()]);
        assert_eq!(
            [60, 134, 211].map(|width| blocks_height(&all, width)),
            [24, 12, 12]
        );
        for (width, columns) in [(134, 2), (211, 2)] {
            let rows = blocks_height(&all, width) - 1;
            assert_eq!(paginate(&all, (width, rows))[0].columns.len(), columns);
        }
    }

    /// Every block is on one page, in its place; one taller than a page has
    /// a page of its own.
    #[test]
    fn blocks_too_many_for_a_page_go_on_the_next() {
        for (heights, size) in [(&GPU[..], (78, 13)), (&[3, 30, 3], (78, 9))] {
            let blocks = blocks(heights);
            let pages = paginate(&blocks, size);
            assert!(pages.len() > 1);
            let shown = pages.iter().flat_map(Page::blocks);
            assert_eq!(
                shown.collect::<Vec<_>>(),
                (0..blocks.len()).collect::<Vec<_>>()
            );
        }
        assert_eq!(columns(&[3, 30, 3], (78, 9)), [[1], [2], [3]]);
    }

    fn drawn(blocks: &[Block], page: usize, (width, height): (u16, u16)) -> Screen {
        at_rest(Rect::new(0, 0, width, height), |canvas| {
            let area = canvas.area();
            draw_blocks(canvas, area, blocks, page, ThemePalette::dark());
        })
    }

    #[test]
    fn the_divider_names_the_page_and_what_the_next_one_holds() {
        let blocks = blocks(&[5, 4, 5]);
        let first = drawn(&blocks, 0, (60, 10));
        assert!(
            first
                .row(0)
                .ends_with(" page 1 of 2 · next: three  j/k/↑/↓ page ")
        );
        assert_eq!((first.scene.pages.above, first.scene.pages.below), (0, 1));
        // A page that is no longer there shows the last.
        let last = drawn(&blocks, 7, (60, 10));
        assert!(last.row(0).ends_with(" page 2 of 2  j/k/↑/↓ page "));
        assert_eq!((last.scene.pages.above, last.scene.pages.below), (1, 0));
        let whole = drawn(&blocks, 0, (60, 20));
        assert_eq!(whole.row(0), "─".repeat(60));
        // No row for a block: the divider alone.
        assert_eq!(drawn(&blocks, 0, (60, 1)).row(0), "─".repeat(60));
    }

    #[test]
    fn keys_and_values_stand_in_columns_and_a_long_value_is_cut() {
        let row = |key, cells: &[&'static str]| BlockRow {
            key: Span::raw(key),
            cells: cells.iter().map(|text| vec![Span::raw(*text)]).collect(),
            lead: None,
        };
        let clocks = Block {
            title: "Clocks",
            headings: Some(["now", "max"]),
            rows: vec![
                row("graphics", &["180 MHz", "3090 MHz"]),
                row("SM", &["2970 MHz", "3090 MHz"]),
            ],
        };
        let device = Block {
            title: "Device",
            headings: None,
            rows: vec![row("UUID", &["GPU-3f0c5a4e-8a41-4b0c-b2d5-6e3f4f0a9b1c"])],
        };
        let screen = drawn(&[clocks, device], 0, (44, 6));
        assert_eq!(
            screen.rows()[1..6],
            [
                "Clocks ── now ────── max ───────────────────",
                "graphics  180 MHz    3090 MHz               ",
                "SM        2970 MHz   3090 MHz               ",
                "Device ─────────────────────────────────────",
                "UUID      GPU-3f0c5a4e-8a41-4b0c-b2d5-6e3f4…",
            ]
        );
    }
}
