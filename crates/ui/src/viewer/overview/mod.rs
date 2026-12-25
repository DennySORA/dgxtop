//! The Overview: the panels of the whole machine in rows (D-38).
//!
//! The CPU stands beside the memory and the disks beside the network; the
//! GPUs and the processes have rows of their own. Every row first gets the
//! least it can be read in, then what it wants, one after the other; the
//! processes take what is left. A folded panel keeps one row (D-114).

use ratatui::layout::{Rect, Size};

use super::isolation;
use crate::modules::{Show, cpu, disk, gpu, memory, network, processes};
use crate::scene::Canvas;

/// A panel of the grid.
struct Panel {
    /// Its name in the configuration, and where it is folded.
    id: &'static str,
    title: &'static str,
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
    id: "processes",
    title: "GPU Processes",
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
            id: "cpu",
            title: "CPU",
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
            id: "memory",
            title: "Memory",
            rank: 3,
            share: 58,
            columns: 30,
            rows: 3,
            wants: |show, place| memory::rows(show, place.width),
            draw: memory::draw,
        },
    ],
    &[Panel {
        id: "gpu",
        title: "GPUs",
        rank: 1,
        share: 100,
        columns: 36,
        rows: 4,
        wants: |show, place| gpu::rows(show, place.height),
        draw: gpu::draw,
    }],
    &[
        Panel {
            id: "disk",
            title: "Disk I/O",
            rank: 5,
            share: 50,
            columns: 36,
            rows: 4,
            wants: |show, _| disk::rows(show),
            draw: disk::draw,
        },
        Panel {
            id: "network",
            title: "Network",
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
    fn least(&self) -> u16 {
        if self.folded {
            return FOLDED;
        }
        let rows = self.panels.iter().map(|(panel, _)| panel.rows);
        rows.max().unwrap_or(0)
    }

    fn rank(&self, show: &Show<'_>) -> u8 {
        let ranks = self.panels.iter().map(|(panel, _)| {
            if show.ui.cpu_open && panel.id == "cpu" {
                OPENED
            } else {
                panel.rank
            }
        });
        ranks.min().unwrap_or(u8::MAX)
    }

    fn holds(&self, id: &str) -> bool {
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

pub(super) fn draw(canvas: &mut Canvas<'_>, body: Rect, show: &Show<'_>) {
    place(body, show, |panel, area| {
        isolation::draw(canvas, area, panel.title, show.theme, |canvas| {
            (panel.draw)(canvas, area, show);
        });
    });
}

/// Gives each panel its part of `body`.
fn place(body: Rect, show: &Show<'_>, mut put: impl FnMut(&'static Panel, Rect)) {
    // The processes alone (`z`, D-121).
    if show.ui.zoomed && is_enabled(&PROCESSES, show) {
        put(&PROCESSES, body);
        return;
    }
    let mut rows = rows(body.width, show);
    while total(rows.iter().map(Row::least)) > body.height {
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

/// Whether the configuration shows it; before it is known, all are shown.
fn is_enabled(panel: &Panel, show: &Show<'_>) -> bool {
    let enabled = &show.model.enabled_modules;
    enabled.is_empty() || enabled.iter().any(|module| module.as_str() == panel.id)
}

/// The panels a screen this wide shows, row by row. The folded ones of a
/// row stand above the open ones, which share its width.
fn rows(width: u16, show: &Show<'_>) -> Vec<Row> {
    let mut rows = Vec::new();
    for members in GRID {
        let members = members
            .iter()
            .filter(|panel| panel.columns <= width && is_enabled(panel, show));
        let (folded, open): (Vec<_>, Vec<_>) =
            members.partition(|panel| show.ui.folds.contains(panel.id));
        for (panels, folded) in [(folded, true), (open, false)] {
            let needed = total(panels.iter().map(|panel| panel.columns));
            let together = if needed <= width { panels.len() } else { 1 };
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
    let mut heights: Vec<u16> = rows.iter().map(Row::least).collect();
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
