//! Rows and columns of a history page (D-50): the panels in bands, two side
//! by side from [`HISTORY_TWO_COLUMN_WIDTH`], over the time axis. The
//! callers keep the rows of everything else out of the plans here.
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

/// Panels side by side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Band {
    /// Their places among the panels of the page.
    pub(super) panels: Range<usize>,
    /// The row of their titles and those of their strips.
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

/// The panels of each band, and the strips of the one with the most.
type BandStrips = (Range<usize>, u16);

/// Panels of `strips` strips each, in bands `width` wide. The ones without
/// strips are folded (D-114): they come first and sit in bands of their
/// own, so the others pair up as if they were not there.
fn bands_of(width: u16, strips: &[u16]) -> Vec<BandStrips> {
    let columns = usize::from(columns_of(width));
    let folded = strips.iter().take_while(|strips| **strips == 0).count();
    [0..folded, folded..strips.len()]
        .into_iter()
        .flat_map(|Range { start, end }| {
            let bands = (start..end).step_by(columns);
            bands.map(move |first| first..(first + columns).min(end))
        })
        .map(|panels| {
            let most = strips[panels.clone()].iter().copied().max();
            (panels, most.unwrap_or(0))
        })
        .collect()
}

/// Rows `bands` take, each its titles and strips of `strip_rows` rows.
fn rows_of(bands: &[BandStrips], strip_rows: u16) -> u16 {
    bands.iter().fold(0, |rows: u16, (_, strips)| {
        rows.saturating_add(1 + strips.saturating_mul(strip_rows))
    })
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
            let height = rows_of(std::slice::from_ref(band), LEGIBLE_STRIP_ROWS);
            match pages.last_mut() {
                Some(page) if height <= left => {
                    page.end = band.0.end;
                    left -= height;
                }
                _ => {
                    pages.push(band.0.clone());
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
    let bands = bands_of(width, strips);
    let count = bands.len();
    let fits = |shown: Range<usize>, strip_rows| rows_of(&bands[shown], strip_rows) <= rows;
    let last = (0..count).find(|first| fits(*first..count, 1));
    let first = first.min(last.unwrap_or(0));
    let end = (first..=count).rfind(|end| fits(first..*end, 1));
    let end = end.unwrap_or(first);
    let strip_rows = (1..=MAX_STRIP_ROWS).rfind(|rows| fits(first..end, *rows));
    let strip_rows = strip_rows.unwrap_or(1);

    let mut left = rows - rows_of(&bands[first..end], strip_rows);
    let mut short = None;
    let mut shown = Vec::with_capacity(end - first);
    for (panels, strips) in &bands[first..end] {
        let strips = *strips;
        let higher = left.checked_div(strips).unwrap_or(0).min(strip_rows);
        left -= higher * strips;
        if strips > 0 && higher < strip_rows {
            short.get_or_insert(shown.len());
        }
        shown.push(Band {
            panels: panels.clone(),
            rows: 1 + strips * (strip_rows + higher),
        });
    }
    if let Some(band) = short.and_then(|short| shown.get_mut(short)) {
        band.rows += left;
    }

    let unseen = |range: Range<usize>| Unseen {
        bands: range.len(),
        panels: bands[range].iter().map(|(panels, _)| panels.len()).sum(),
    };
    let columns = columns_of(width);
    HistoryLayout {
        panel_width: (width - (columns - 1) * HISTORY_PANEL_GAP) / columns,
        bands: shown,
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
        assert_eq!(layout.bands[0].panels, 1..2);
        assert_eq!((layout.above, layout.below), (unseen(1, 1), unseen(1, 1)));
        // Scrolling stops once the network shows.
        let last = plan(78, 18, &PANELS, 2);
        assert_eq!((last.above, last.below), (unseen(2, 2), unseen(0, 0)));
        assert_eq!(plan(78, 18, &PANELS, 9), last);
        // Two panels a band: bands and panels count apart.
        let wide = plan(200, 7, &PANELS, 1);
        assert_eq!(wide.bands[0].panels, 2..4);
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
        let layout = plan(200, 30, &[0, 0, 0, 1, 2, 2], 0);
        let bands: Vec<Range<usize>> = layout
            .bands
            .iter()
            .map(|band| band.panels.clone())
            .collect();
        assert_eq!(bands, [0..2, 2..3, 3..5, 5..6]);
        assert_eq!(rows(&layout)[..2], [1, 1]);
        assert_eq!(rows(&layout).iter().sum::<u16>(), 30);
    }
}
