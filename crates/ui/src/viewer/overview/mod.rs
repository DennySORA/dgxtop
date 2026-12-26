//! The Overview: the panels of the whole machine in rows (D-38).
//!
//! The CPU stands beside the memory and the disks beside the network; the
//! GPUs and the processes have rows of their own. Every row first gets the
//! least it can be read in, then they grow in turns (D-172): the charts of
//! the disks and the network come before a third process, for `z` shows all
//! processes. What is left is theirs. A folded panel keeps one row (D-114).
//! The open CPU panel shows all its cores: where that takes too many rows
//! beside the memory it has a row to itself, and others give way to it
//! (D-170).

use dgxtop_core::config::OverviewPanel;
use ratatui::layout::{Rect, Size};

use super::isolation;
use crate::modules::{CHARTED_RATE_ROWS, Show, cpu, disk, gpu, memory, network, processes};
use crate::scene::Canvas;
use crate::views::panel_title;

/// How many rows a panel makes use of at a turn, out of a place of that size.
type Grow = (u8, fn(&Show<'_>, Size) -> u16);

/// A panel of the grid.
struct Panel {
    id: OverviewPanel,
    /// Rows with a lower rank stay when the screen has no room for all.
    rank: u8,
    /// Its share of a row it stands in with another, in percent.
    share: u16,
    /// The least it can be read in.
    columns: u16,
    rows: u16,
    grows: &'static [Grow],
    draw: fn(&mut Canvas<'_>, Rect, &Show<'_>),
}

/// Only the open CPU panel grows at the first turn: whoever opens it wants
/// to see its cores.
const OPENED: u8 = 0;
const LAST_TURN: u8 = 7;
/// The rows of two processes, and of six: these come before a second disk or
/// interface (D-162).
const TWO_PROCESSES: u16 = 6;
const SIX_PROCESSES: u16 = 10;
/// The rows of a panel with both charts of its rates and one line more, which
/// it has however many processes there are: no panel moves for one more.
const ROOMY_RATES: u16 = CHARTED_RATE_ROWS + 1;
/// The rows a folded panel keeps.
const FOLDED: u16 = 1;

const PROCESSES: Panel = Panel {
    id: OverviewPanel::Processes,
    rank: 4,
    share: 100,
    columns: 40,
    rows: 5,
    grows: &[
        (2, |show, _| processes::rows(show).min(TWO_PROCESSES)),
        (6, |show, _| processes::rows(show).min(SIX_PROCESSES)),
    ],
    draw: processes::draw,
};

/// The panels, row by row.
const GRID: [&[Panel]; 4] = [
    &[
        Panel {
            id: OverviewPanel::Cpu,
            rank: 2,
            share: 42,
            columns: 36,
            rows: 4,
            grows: &[(4, |show, place| cpu::rows(show, place.width))],
            draw: cpu::draw,
        },
        // Wider than the CPU: on unified memory it carries the GPU's RAM
        // (D-40).
        Panel {
            id: OverviewPanel::Memory,
            rank: 3,
            share: 58,
            columns: 30,
            rows: 3,
            grows: &[(4, |show, place| memory::rows(show, place.width))],
            draw: memory::draw,
        },
    ],
    &[Panel {
        id: OverviewPanel::Gpu,
        rank: 1,
        share: 100,
        columns: 36,
        rows: 4,
        grows: &[(1, |show, place| gpu::rows(show, place.height))],
        draw: gpu::draw,
    }],
    &[
        Panel {
            id: OverviewPanel::Disk,
            rank: 5,
            share: 50,
            columns: 36,
            rows: 4,
            grows: &[
                (3, |show, place| charted(disk::rows(show), place)),
                (5, |show, _| disk::rows(show).min(ROOMY_RATES)),
                (LAST_TURN, |show, _| disk::rows(show)),
            ],
            draw: disk::draw,
        },
        Panel {
            id: OverviewPanel::Network,
            rank: 6,
            share: 50,
            columns: 36,
            rows: 4,
            grows: &[
                (3, |show, place| charted(network::rows(show), place)),
                (5, |show, _| network::rows(show).min(ROOMY_RATES)),
                (LAST_TURN, |show, _| network::rows(show)),
            ],
            draw: network::draw,
        },
    ],
    &[PROCESSES],
];

/// The rows of a panel of `rows` with both its charts, where `place` has them.
const fn charted(rows: u16, place: Size) -> u16 {
    if rows < CHARTED_RATE_ROWS {
        rows
    } else if place.height < CHARTED_RATE_ROWS {
        0
    } else {
        CHARTED_RATE_ROWS
    }
}

/// Panels side by side, with their widths.
struct Row {
    panels: Vec<(&'static Panel, u16)>,
    folded: bool,
}

impl Row {
    /// The fewest rows it can stand in, out of `available` ones.
    fn least(&self, show: &Show<'_>, available: u16) -> u16 {
        if self.folded {
            return FOLDED;
        }
        let rows = self.panels.iter().map(|(panel, width)| {
            if is_open(panel, show) {
                cpu::least_open_rows(show, *width).clamp(panel.rows, available.max(panel.rows))
            } else {
                panel.rows
            }
        });
        rows.max().unwrap_or(0)
    }

    fn rank(&self, show: &Show<'_>) -> u8 {
        let ranks = self.panels.iter().map(|(panel, _)| {
            if is_open(panel, show) {
                OPENED
            } else {
                panel.rank
            }
        });
        ranks.min().unwrap_or(u8::MAX)
    }

    fn holds(&self, id: OverviewPanel) -> bool {
        self.panels.iter().any(|(panel, _)| panel.id == id)
    }

    /// The rows it makes use of at `turn` when `room` are there.
    fn wants(&self, turn: u8, show: &Show<'_>, room: u16) -> u16 {
        if self.folded {
            return FOLDED;
        }
        let wanted = self.panels.iter().flat_map(|(panel, width)| {
            let at_turn = panel.grows.iter().filter(move |(its, _)| {
                let its = if is_open(panel, show) { OPENED } else { *its };
                its == turn
            });
            at_turn.map(|(_, rows)| rows(show, Size::new(*width, room)))
        });
        wanted.max().unwrap_or(0).min(room)
    }
}

fn is_open(panel: &Panel, show: &Show<'_>) -> bool {
    show.ui.cpu_open && panel.id == OverviewPanel::Cpu
}

pub(super) fn draw(canvas: &mut Canvas<'_>, body: Rect, show: &Show<'_>) {
    place(body, show, |panel, area| {
        isolation::draw(canvas, area, panel_title(panel.id), show.theme, |canvas| {
            (panel.draw)(canvas, area, show);
        });
    });
}

/// The rows in which nothing is left out, `width` wide.
pub(super) fn whole(width: u16, show: &Show<'_>) -> u16 {
    let rows = rows_of(width, show, false).into_iter().map(|row| {
        let at_turns = (OPENED..=LAST_TURN).map(|turn| row.wants(turn, show, u16::MAX));
        let all = row.holds(PROCESSES.id).then(|| processes::rows(show));
        let rows = at_turns.chain(all).max().unwrap_or(0);
        rows.max(row.least(show, u16::MAX))
    });
    total(rows)
}

/// Gives each panel its part of `body`.
fn place(body: Rect, show: &Show<'_>, mut put: impl FnMut(&'static Panel, Rect)) {
    // The processes alone (`z`, D-121).
    if show.ui.zoomed && show.ui.settings.shows(PROCESSES.id) {
        put(&PROCESSES, body);
        return;
    }
    let needed = |rows: &[Row]| total(rows.iter().map(|row| row.least(show, body.height)));
    let mut rows = rows_of(body.width, show, false);
    if show.ui.cpu_open && needed(&rows) > body.height {
        rows = rows_of(body.width, show, true);
    }
    while needed(&rows) > body.height {
        let last = (0..rows.len()).max_by_key(|index| rows[*index].rank(show));
        let Some(last) = last else { return };
        rows.remove(last);
    }
    let heights = heights(&rows, body.height, show);
    let mut top = body.y;
    for (row, height) in rows.into_iter().zip(heights) {
        let mut left = body.x;
        for (panel, width) in row.panels {
            put(panel, Rect::new(left, top, width, height));
            left += width;
        }
        top += height;
    }
}

/// The panels a screen this wide shows, row by row. The folded ones of a
/// row stand above the open ones, which share its width, but for the open
/// CPU panel where it is to stand `alone`.
fn rows_of(width: u16, show: &Show<'_>, alone: bool) -> Vec<Row> {
    let settings = &show.ui.settings;
    let mut rows = Vec::new();
    for members in GRID {
        let members = members
            .iter()
            .filter(|panel| panel.columns <= width && settings.shows(panel.id));
        let (folded, open): (Vec<_>, Vec<_>) =
            members.partition(|panel| settings.folds(panel.id.name()));
        for (panels, folded) in [(folded, true), (open, false)] {
            let needed = total(panels.iter().map(|panel| panel.columns));
            let has_opened = alone && panels.iter().any(|panel| is_open(panel, show));
            let together = if needed > width || has_opened {
                1
            } else {
                panels.len()
            };
            rows.extend(panels.chunks(together.max(1)).map(|panels| Row {
                panels: side_by_side(panels, width),
                folded,
            }));
        }
    }
    rows
}

/// The widths of one or two panels.
fn side_by_side(panels: &[&'static Panel], width: u16) -> Vec<(&'static Panel, u16)> {
    let mut left = width;
    let mut placed = Vec::new();
    for (index, panel) in panels.iter().enumerate() {
        let after = total(panels[index + 1..].iter().map(|panel| panel.columns));
        let share = u32::from(width) * u32::from(panel.share) / 100;
        let wide = if after == 0 {
            left
        } else {
            let share = u16::try_from(share).unwrap_or(width);
            share.clamp(panel.columns, left - after)
        };
        placed.push((*panel, wide));
        left -= wide;
    }
    placed
}

/// The height of each row out of `available` ones.
fn heights(rows: &[Row], available: u16, show: &Show<'_>) -> Vec<u16> {
    let mut heights: Vec<u16> = rows.iter().map(|row| row.least(show, available)).collect();
    let mut spare = available - total(heights.iter().copied());
    for turn in OPENED..=LAST_TURN {
        for (row, height) in rows.iter().zip(&mut heights) {
            let wanted = row.wants(turn, show, *height + spare);
            let more = wanted.saturating_sub(*height);
            *height += more;
            spare -= more;
        }
    }
    let last = rows.len().saturating_sub(1);
    let rest = rows.iter().position(|row| row.holds(PROCESSES.id));
    if let Some(height) = heights.get_mut(rest.unwrap_or(last)) {
        *height += spare;
    }
    heights
}

fn total(rows: impl Iterator<Item = u16>) -> u16 {
    rows.fold(0, u16::saturating_add)
}

#[cfg(test)]
mod tests;
