//! Rows and columns of a history page (D-50): the panels in bands, two side
//! by side from [`HISTORY_TWO_COLUMN_WIDTH`], over the time axis. The
//! callers keep the rows of everything else out of the plans here.
//!
//! The last panel of an odd number would stand beside nothing. So the last
//! three share a band, two of them under each other in one of its columns,
//! and no place stays empty (D-191).
//!
//! Every strip has the same height, so the bands read alike: a row at
//! least, then as many as fit. The rows left over go to the bands in order,
//! the CPU and the memory first, each strip up to twice the others' height,
//! and the few a strip height does not divide to the first band short of
//! that, so no row stays blank under the axis. Bands that do not fit wait
//! below; the chart pages scroll to them a band at a time (D-107). A run's
//! charts go on pages instead ([`paginate`], D-112), so every strip keeps
//! its legend.

use std::ops::Range;

use dgxtop_core::view::{HISTORY_PANEL_GAP, HISTORY_TWO_COLUMN_WIDTH};
use ratatui::layout::Rect;

use crate::num::saturate_u16;

/// Rows of the time axis under the bands.
pub(super) const AXIS_ROWS: u16 = 1;
/// Rows a strip needs for the three lines of its legend: the last value,
/// the mean and the peak.
const LEGIBLE_STRIP_ROWS: u16 = 3;
/// Tallest strip, but for the rows left over.
const MAX_STRIP_ROWS: u16 = 8;

/// Where everything goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HistoryLayout {
    pub(super) panel_width: u16,
    /// The bands shown, and what lies above and below them.
    pub(super) bands: Vec<Band>,
    pub(super) above: Unseen,
    pub(super) below: Unseen,
}

/// Columns of panels side by side, all of them as high as the band.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Band {
    pub(super) columns: Vec<Vec<PanelRows>>,
    pub(super) rows: u16,
}

/// One panel of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PanelRows {
    /// Its place among the panels of the page.
    pub(super) panel: usize,
    /// The row of its title and those of its strips.
    pub(super) rows: u16,
}

/// Bands that are not shown, and the panels in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unseen {
    pub(super) bands: usize,
    pub(super) panels: usize,
}

impl HistoryLayout {
    /// The `column` of panels in `area`, the rows of a band or the axis.
    pub(super) const fn column(&self, area: Rect, column: u16) -> Rect {
        Rect {
            x: area.x + column * (self.panel_width + HISTORY_PANEL_GAP),
            width: self.panel_width,
            ..area
        }
    }
}

/// Panels a band holds side by side in `width`.
const fn columns_of(width: u16) -> u16 {
    if width >= HISTORY_TWO_COLUMN_WIDTH {
        2
    } else {
        1
    }
}

/// The panels of a band by its columns, before it has any rows.
#[derive(Debug, Clone)]
struct Columns {
    panels: Vec<Range<usize>>,
    /// The titles and the strips of the column that needs the most rows.
    titles: u16,
    strips: u16,
}

impl Columns {
    /// `panels` of a page whose panels have so many `strips` each.
    fn of(panels: Vec<Range<usize>>, strips: &[u16]) -> Self {
        let needs = panels.iter().map(|panels| {
            let strips: u16 = strips[panels.clone()].iter().sum();
            (strips, saturate_u16(panels.len()))
        });
        let (strips, titles) = needs.max().unwrap_or_default();
        Self {
            panels,
            titles,
            strips,
        }
    }

    /// All of its panels.
    fn all(&self) -> Range<usize> {
        let first = self.panels.first().map_or(0, |panels| panels.start);
        first..self.panels.last().map_or(first, |panels| panels.end)
    }

    /// The rows it takes with strips of `strip_rows` rows.
    const fn rows(&self, strip_rows: u16) -> u16 {
        let strips = self.strips.saturating_mul(strip_rows);
        self.titles.saturating_add(strips)
    }

    /// The band in `rows` rows, which each column shares out evenly among
    /// its strips, the first ones a row more while some are left over.
    fn in_rows(&self, rows: u16, strips: &[u16]) -> Band {
        let share = |panels: &Range<usize>| {
            let all = strips[panels.clone()].iter().sum();
            let left = rows.saturating_sub(saturate_u16(panels.len()));
            let each = left.checked_div(all).unwrap_or(0);
            let mut over = left.checked_rem(all).unwrap_or(0);
            let panels = panels.clone().map(|panel| {
                let strips = strips[panel];
                let more = over.min(strips);
                over -= more;
                let rows = 1 + strips * each + more;
                PanelRows { panel, rows }
            });
            panels.collect()
        };
        Band {
            columns: self.panels.iter().map(share).collect(),
            rows,
        }
    }
}

/// Panels of `strips` strips each, in bands `width` wide, each in a column
/// of its own. The ones without strips are folded (D-114): they come first
/// and sit in bands of their own, so the others pair up as if they were not
/// there.
fn bands_of(width: u16, strips: &[u16]) -> Vec<Columns> {
    let columns = usize::from(columns_of(width));
    let folded = strips.iter().take_while(|strips| **strips == 0).count();
    [0..folded, folded..strips.len()]
        .into_iter()
        .flat_map(|Range { start, end }| {
            let bands = (start..end).step_by(columns);
            bands.map(move |first| first..(first + columns).min(end))
        })
        .map(|panels| Columns::of(panels.map(|panel| panel..panel + 1).collect(), strips))
        .collect()
}

/// `bands` without the empty place beside a last panel that is alone: it
/// shares the band of the two before it, in the columns that need the fewest
/// rows. That is never more than the two bands need, but as one it has to
/// fit in `rows`.
fn filled(mut bands: Vec<Columns>, rows: u16, strips: &[u16]) -> Vec<Columns> {
    let [.., pair, alone] = bands.as_slice() else {
        return bands;
    };
    if pair.panels.len() < 2 || pair.strips == 0 || alone.panels.len() > 1 {
        return bands;
    }
    let Range { start, end } = pair.all().start..alone.all().end;
    let cuts = [end - 1, start + 1];
    let ways = cuts.map(|cut| Columns::of(vec![start..cut, cut..end], strips));
    let least = ways.into_iter().min_by_key(|way| way.rows(1));
    if let Some(shared) = least.filter(|shared| shared.rows(1) <= rows) {
        bands.truncate(bands.len() - 2);
        bands.push(shared);
    }
    bands
}

/// Rows `bands` take with strips of `strip_rows` rows.
fn rows_of(bands: &[Columns], strip_rows: u16) -> u16 {
    let rows = bands.iter().map(|band| band.rows(strip_rows));
    rows.fold(0, u16::saturating_add)
}

/// The panels of `strips` strips each in as few pages of `rows` rows as
/// give every strip those of its legend (D-112), the fullest page as little
/// full as can be, so they fill alike. A band too tall for any page is
/// alone on its own.
pub(super) fn paginate(width: u16, rows: u16, strips: &[u16]) -> Vec<Range<usize>> {
    let bands = bands_of(width, strips);
    let fill = |rows: u16| {
        let mut pages: Vec<Range<usize>> = Vec::new();
        let mut left = 0;
        for band in &bands {
            let height = band.rows(LEGIBLE_STRIP_ROWS);
            match pages.last_mut() {
                Some(page) if height <= left => {
                    page.end = band.all().end;
                    left -= height;
                }
                _ => {
                    pages.push(band.all());
                    left = rows.saturating_sub(height);
                }
            }
        }
        pages
    };
    let fewest = fill(rows);
    (1..rows)
        .map(fill)
        .find(|pages| pages.len() == fewest.len())
        .unwrap_or(fewest)
}

/// Lays out panels of `strips` strips each in `width` columns and `rows`
/// rows of bands, from the band `first` on, but at most from the one after
/// which all the others show.
pub(super) fn plan(width: u16, rows: u16, strips: &[u16], first: usize) -> HistoryLayout {
    let bands = filled(bands_of(width, strips), rows, strips);
    let count = bands.len();
    let fits = |shown: Range<usize>, strip_rows| rows_of(&bands[shown], strip_rows) <= rows;
    let last = (0..count).find(|first| fits(*first..count, 1));
    let first = first.min(last.unwrap_or(0));
    let end = (first..=count).rfind(|end| fits(first..*end, 1));
    let end = end.unwrap_or(first);
    let strip_rows = (1..=MAX_STRIP_ROWS).rfind(|rows| fits(first..end, *rows));
    let strip_rows = strip_rows.unwrap_or(1);

    let shown = &bands[first..end];
    let mut left = rows - rows_of(shown, strip_rows);
    let mut short = None;
    let mut heights = Vec::with_capacity(shown.len());
    for band in shown {
        let higher = left.checked_div(band.strips).unwrap_or(0).min(strip_rows);
        left -= higher * band.strips;
        if band.strips > 0 && higher < strip_rows {
            short.get_or_insert(heights.len());
        }
        heights.push(band.rows(strip_rows + higher));
    }
    if let Some(height) = short.and_then(|short| heights.get_mut(short)) {
        *height += left;
    }

    let unseen = |range: Range<usize>| Unseen {
        bands: range.len(),
        panels: bands[range].iter().map(|band| band.all().len()).sum(),
    };
    let columns = columns_of(width);
    HistoryLayout {
        panel_width: (width - (columns - 1) * HISTORY_PANEL_GAP) / columns,
        bands: shown
            .iter()
            .zip(heights)
            .map(|(band, rows)| band.in_rows(rows, strips))
            .collect(),
        above: unseen(0..first),
        below: unseen(end..count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture's panels: CPU, memory, four GPU panels of two GPUs, the
    /// disk and the network pairs.
    const PANELS: [u16; 8] = [1, 1, 2, 2, 2, 2, 2, 2];

    fn unseen(bands: usize, panels: usize) -> Unseen {
        Unseen { bands, panels }
    }

    fn rows(layout: &HistoryLayout) -> Vec<u16> {
        layout.bands.iter().map(|band| band.rows).collect()
    }

    /// The panels in each column of each band.
    fn panels(layout: &HistoryLayout) -> Vec<Vec<Vec<usize>>> {
        let of = |column: &Vec<PanelRows>| column.iter().map(|it| it.panel).collect();
        let bands = layout.bands.iter();
        bands
            .map(|band| band.columns.iter().map(of).collect())
            .collect()
    }

    /// A run's panels go on pages giving every strip its legend's three
    /// rows (D-112): one page when they fit; else the fewest pages, the
    /// bands shared out so the pages fill alike.
    #[test]
    fn a_runs_panels_go_on_pages_that_fill_alike() {
        // A run's panels: CPU, memory, GPU, tasks, disk and network, two a
        // band on a wide terminal.
        const RUN: [u16; 6] = [2, 3, 2, 3, 2, 2];
        // Bands: 3, 3 and 2 strips: 10 + 10 + 7 rows legible.
        let all = paginate(211, 27, &RUN);
        assert_eq!((all.len(), all[0].clone()), (1, 0..6), "27 rows: all fit");
        let pages = paginate(211, 24, &RUN);
        assert_eq!(pages, [0..2, 2..6], "the fullest page as little full");
        // One a band: six bands, 7 + 10 + 7 + 10 + 7 + 7 rows.
        let narrow = paginate(100, 28, &RUN);
        assert_eq!(narrow, [0..3, 3..6], "two pages of 24 rows");
        // A band taller than any page is alone on its own.
        assert_eq!(paginate(100, 5, &[1, 9, 1]), [0..1, 1..2, 2..3]);
        assert_eq!(paginate(100, 0, &[1, 1]), [0..1, 1..2]);
        assert_eq!(paginate(100, 10, &[]), []);
    }

    #[test]
    fn a_short_terminal_scrolls_a_band_at_a_time() {
        // 100×30: one panel a band, 24 rows for the bands: all at one row
        // a strip; the CPU and the memory take the two rows left.
        let layout = plan(98, 24, &PANELS, 0);
        assert_eq!(rows(&layout), [3, 3, 3, 3, 3, 3, 3, 3]);
        // 80×24: 18 rows; the disk and the network wait below.
        let layout = plan(78, 18, &PANELS, 0);
        assert_eq!((layout.above, layout.below), (unseen(0, 0), unseen(2, 2)));
        assert_eq!(rows(&layout), [3; 6], "every row is used");
        // A band down: the CPU scrolls out, the disk in.
        let layout = plan(78, 18, &PANELS, 1);
        assert_eq!(panels(&layout)[0], [[1]]);
        assert_eq!((layout.above, layout.below), (unseen(1, 1), unseen(1, 1)));
        // Scrolling stops once the network shows.
        let last = plan(78, 18, &PANELS, 2);
        assert_eq!((last.above, last.below), (unseen(2, 2), unseen(0, 0)));
        assert_eq!(plan(78, 18, &PANELS, 9), last);
        // Two panels a band: bands and panels count apart.
        let wide = plan(200, 7, &PANELS, 1);
        assert_eq!(panels(&wide)[0], [[2], [3]]);
        assert_eq!((wide.above, wide.below), (unseen(1, 2), unseen(1, 2)));
        // Too short for any band; no panels at all.
        let layout = plan(78, 1, &PANELS, 0);
        assert_eq!((layout.bands.len(), layout.below), (0, unseen(8, 8)));
        assert_eq!(plan(211, 35, &[], 0).bands, []);
    }

    /// The rows left over make the first bands higher, each strip up to
    /// twice the others', and no row stays blank under the axis.
    #[test]
    fn the_first_bands_take_the_rows_left_over() {
        // Strips of three rows take 24; the four more go to the first band.
        assert_eq!(rows(&plan(100, 28, &[3, 2, 2], 0)), [14, 7, 7]);
        assert_eq!(rows(&plan(100, 16, &[2], 0)), [16]);
        // Twice as high at most, then the next one's turn.
        assert_eq!(rows(&plan(100, 12, &[1, 3], 0)), [5, 7]);
    }

    /// Folded panels keep the row of their title in bands of their own
    /// (D-114), and the others pair up without them.
    #[test]
    fn folded_panels_stand_in_bands_of_their_own() {
        let layout = plan(200, 30, &[0, 0, 0, 1, 2], 0);
        let bands = panels(&layout);
        assert_eq!(bands[..2], [vec![vec![0], vec![1]], vec![vec![2]]]);
        assert_eq!(bands[2..], [[[3], [4]]]);
        assert_eq!(rows(&layout)[..2], [1, 1]);
        assert_eq!(rows(&layout).iter().sum::<u16>(), 30);
        // One that is open alone has no pair to stand with.
        assert_eq!(panels(&plan(200, 30, &[0, 0, 1], 0)).len(), 2);
    }

    /// Where a panel would stand beside nothing the last three share a band:
    /// two of them under each other, as they need the fewest rows, and both
    /// columns down to the axis (D-191).
    #[test]
    fn an_odd_panel_leaves_no_place_empty() {
        let shown = |strips: &[u16], rows| {
            let layout = plan(211, rows, strips, 0);
            for band in &layout.bands {
                for column in &band.columns {
                    let filled: u16 = column.iter().map(|it| it.rows).sum();
                    assert_eq!(filled, band.rows, "{strips:?} in {rows}: {band:?}");
                }
            }
            layout
        };
        // CPU, memory, power, disk and network of the whole machine.
        let layout = shown(&[1, 1, 1, 2, 2], 35);
        let last: &[&[usize]] = &[&[2, 3], &[4]];
        assert_eq!(panels(&layout)[1], last);
        assert_eq!(rows(&layout), [9, 26]);
        let heights = layout.bands[1].columns[0].iter().map(|it| it.rows);
        assert_eq!(heights.collect::<Vec<_>>(), [9, 17], "all strips alike");
        // The two with the fewest strips, whichever they are.
        let last: &[&[usize]] = &[&[0], &[1, 2]];
        assert_eq!(panels(&shown(&[3, 1, 1], 30))[0], last);
        for rows in 12..60 {
            shown(&[1, 1, 1, 2, 2], rows);
            shown(&[2, 3, 2], rows);
        }
        // A narrow page has one column, and a short one scrolls as before.
        assert_eq!(plan(100, 30, &[1, 1, 1], 0).bands.len(), 3);
        let short = plan(211, 4, &[1, 1, 1, 2, 2], 9);
        assert_eq!(panels(&short), [[[4]]]);
        assert_eq!((short.above, short.below), (unseen(2, 4), unseen(0, 0)));
    }
}
