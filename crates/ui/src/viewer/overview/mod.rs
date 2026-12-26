//! The Overview: the panels of the whole machine in rows (D-38).
//!
//! The CPU stands beside the memory and the disks beside the network; the
//! GPUs and the processes have rows of their own. Every row first gets the
//! least it can be read in, then what it wants, one after the other; the
//! processes take what is left. A folded panel keeps one row (D-114). The
//! open CPU panel shows all its cores: where that takes too many rows beside
//! the memory it has a row to itself, and others give way to it (D-170).

use dgxtop_core::config::OverviewPanel;
use ratatui::layout::{Rect, Size};

use super::isolation;
use crate::modules::{Show, cpu, disk, gpu, memory, network, processes};
use crate::scene::Canvas;
use crate::views::panel_title;

/// A panel of the grid.
struct Panel {
    id: OverviewPanel,
    /// Rows with a lower rank get what they want first, and stay when the
    /// screen has no room for all.
    rank: u8,
    /// Its share of a row it stands in with another, in percent.
    share: u16,
    /// The least it can be read in.
    columns: u16,
    rows: u16,
    /// How many rows of a place it makes use of.
    wants: fn(&Show<'_>, Size) -> u16,
    draw: fn(&mut Canvas<'_>, Rect, &Show<'_>),
}

const PROCESSES: Panel = Panel {
    id: OverviewPanel::Processes,
    rank: 4,
    share: 100,
    columns: 40,
    rows: 5,
    wants: |show, _| processes::rows(show),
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
            wants: |show, place| cpu::rows(show, place.width),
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
            wants: |show, place| memory::rows(show, place.width),
            draw: memory::draw,
        },
    ],
    &[Panel {
        id: OverviewPanel::Gpu,
        rank: 1,
        share: 100,
        columns: 36,
        rows: 4,
        wants: |show, place| gpu::rows(show, place.height),
        draw: gpu::draw,
    }],
    &[
        Panel {
            id: OverviewPanel::Disk,
            rank: 5,
            share: 50,
            columns: 36,
            rows: 4,
            wants: |show, _| disk::rows(show),
            draw: disk::draw,
        },
        Panel {
            id: OverviewPanel::Network,
            rank: 6,
            share: 50,
            columns: 36,
            rows: 4,
            wants: |show, _| network::rows(show),
            draw: network::draw,
        },
    ],
    &[PROCESSES],
];

/// The rank of the open CPU panel: whoever opens it wants to see its cores.
const OPENED: u8 = 0;
/// The most rows the processes take in their turn: the first six come
/// before the disks and interfaces below their busiest (D-162).
const PROCESSES_TURN: u16 = 10;
/// The rows a folded panel keeps.
const FOLDED: u16 = 1;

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

    /// The rows it makes use of when it is its turn and `room` are there.
    fn wants(&self, show: &Show<'_>, room: u16) -> u16 {
        if self.folded {
            return FOLDED;
        }
        let room = if self.holds(PROCESSES.id) {
            room.min(PROCESSES_TURN)
        } else {
            room
        };
        let wanted = self.panels.iter().map(|(panel, width)| {
            let place = Size::new(*width, room);
            (panel.wants)(show, place)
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
    let mut turns: Vec<usize> = (0..rows.len()).collect();
    turns.sort_by_key(|index| rows[*index].rank(show));
    for index in turns {
        let room = heights[index] + spare;
        let more = rows[index].wants(show, room).saturating_sub(heights[index]);
        heights[index] += more;
        spare -= more;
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
