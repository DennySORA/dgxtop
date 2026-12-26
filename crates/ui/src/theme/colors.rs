//! Colors that say what something is, the same in every theme: processes,
//! GPUs, resources and the rows of the memory panel.

use dgxtop_core::view::{MemoryHolder, PROCESS_COLOR_SLOTS};
use ratatui::style::Color;

/// Colors of the tracked GPU processes, in slot order (D-64, D-65), the
/// same in every theme: teal, orange, magenta, blue, rose, violet, olive,
/// orchid. Validated as a categorical set on each theme's background
/// with the data-viz palette validator: any two colors, since any two can
/// meet in a bar, stay apart for full color vision (`OKLab` ΔE ≥ 16.0) and
/// under protanopia and deuteranopia (ΔE ≥ 7.9, so names always go beside
/// them); neighbors in this order (which processes of one name take,
/// wrapping around) at least ΔE 21.6 / 10.3; each is at least ΔE 12.3 /
/// 6.0 from the gauge levels, the tracks and the gray of other processes,
/// darker than the green and amber that say how full a bar is; each holds
/// 3:1 contrast.
pub(super) const PROCESSES: [Color; PROCESS_COLOR_SLOTS] = [
    Color::Rgb(0x1e, 0x6b, 0x98),
    Color::Rgb(0xd3, 0x7c, 0x07),
    Color::Rgb(0xc9, 0x03, 0xa4),
    Color::Rgb(0x4a, 0x8d, 0xef),
    Color::Rgb(0x9e, 0x4a, 0x5f),
    Color::Rgb(0x8a, 0x3c, 0xe1),
    Color::Rgb(0x75, 0x73, 0x07),
    Color::Rgb(0xbc, 0x77, 0xbc),
];

/// Colors of the GPUs by their number (D-123), the same in every theme and
/// wherever a GPU is named: sky blue, pink, yellow, aqua, violet, green,
/// salmon, teal; a ninth GPU takes the first again. Validated as text on
/// each theme's backgrounds: the first two, the most common pair, stay
/// apart by `OKLab` ΔE ≥ 27.5 (≥ 10.9 under protanopia and deuteranopia),
/// the first four by ≥ 19.0 (10.9), all eight by ≥ 12.9 (3.1, so the GPU's
/// number always goes beside its color); each is at least ΔE 10.7 from the
/// level colors (the first four 16.1), so a label never reads as how full
/// a bar is, 12.1 from the grays of text and 8.8 from the process colors
/// (the first four 10.5), and holds 4.5:1 contrast.
pub(super) const GPUS: [Color; 8] = [
    Color::Rgb(0x00, 0xb8, 0xf8),
    Color::Rgb(0xf8, 0x78, 0xc0),
    Color::Rgb(0xf8, 0xf8, 0x28),
    Color::Rgb(0x68, 0xf8, 0xf8),
    Color::Rgb(0xb8, 0x80, 0xf8),
    Color::Rgb(0x8c, 0xfc, 0x98),
    Color::Rgb(0xf8, 0xa8, 0xa0),
    Color::Rgb(0x00, 0xb0, 0xa0),
];

/// The colors of [`PROCESSES`] and [`GPUS`] on a terminal that has sixteen
/// (D-185), by their number there: the nearest ones would give two of them
/// the same.
pub(super) const PROCESSES_OF_SIXTEEN: [u8; PROCESS_COLOR_SLOTS] = [6, 3, 13, 12, 1, 5, 2, 14];
pub(super) const GPUS_OF_SIXTEEN: [u8; 8] = [12, 13, 11, 14, 5, 10, 9, 6];

/// Title colors of the resources (D-74), bright and the same in every
/// theme, so a resource's panels look alike on every page; the host's
/// power (D-106) takes the teal the removed Sources view had.
pub(super) const SECTIONS: [(&str, Color); 11] = [
    ("GPU Processes", Color::Rgb(0xff, 0x9e, 0x64)),
    ("CPU", Color::Rgb(0x7a, 0xa2, 0xf7)),
    ("Memory", Color::Rgb(0x9e, 0xce, 0x6a)),
    ("GPUs", Color::Rgb(0xe0, 0xaf, 0x68)),
    ("GPU", Color::Rgb(0xe0, 0xaf, 0x68)),
    ("Disk", Color::Rgb(0xbb, 0x9a, 0xf7)),
    ("Network", Color::Rgb(0x7d, 0xcf, 0xff)),
    ("History", Color::Rgb(0xf7, 0x76, 0x8e)),
    ("Settings", Color::Rgb(0xc0, 0xca, 0xf5)),
    ("Power", Color::Rgb(0x73, 0xda, 0xca)),
    ("System", Color::Rgb(0xb4, 0xf9, 0xf8)),
];

/// Who holds the RAM (D-167), the same in every theme: any two stay apart by
/// `OKLab` ΔE ≥ 18.5 (≥ 12.0 under protanopia and deuteranopia). What files
/// left there is set back, since it goes as soon as somebody needs the room.
pub(super) const MEMORY_HOLDERS: [(MemoryHolder, Color); 5] = [
    (MemoryHolder::Programs, Color::Rgb(0x7a, 0xa2, 0xf7)),
    (MemoryHolder::Devices, Color::Rgb(0xe0, 0xaf, 0x68)),
    (MemoryHolder::Shared, Color::Rgb(0x73, 0xda, 0xca)),
    (MemoryHolder::Kernel, Color::Rgb(0xd5, 0x6f, 0xa8)),
    (MemoryHolder::Cache, CACHE),
];
const CACHE: Color = Color::Rgb(0x5b, 0x64, 0x8c);
/// [`CACHE`] on a terminal of sixteen: a gray lighter than what is free.
pub(super) const CACHE_OF_SIXTEEN: (Color, u8) = (CACHE, 7);

/// What a row of the memory panel speaks of (D-143); each has a label
/// color of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemoryRow {
    /// The RAM in use and what the system holds of it.
    Ram,
    /// What GPU processes hold of a RAM shared with a GPU.
    Gpu,
    /// What is left to use: available, cache and buffers.
    Available,
    /// Swap and what moves in and out of it.
    Swap,
}

/// Label colors of the memory panel's rows (D-143), the same in every
/// theme: the title colors of the resources the rows speak of (D-74), the
/// RAM in Memory's green, the GPU's share in the GPUs' sand, swap, which a
/// disk holds, in Disk's violet; what is left takes Power's teal, the one
/// title color no panel beside it uses. Bright hues, none a level color:
/// they name a row, the figures after them say how much.
pub(super) const MEMORY_ROWS: [(MemoryRow, Color); 4] = [
    (MemoryRow::Ram, Color::Rgb(0x9e, 0xce, 0x6a)),
    (MemoryRow::Gpu, Color::Rgb(0xe0, 0xaf, 0x68)),
    (MemoryRow::Available, Color::Rgb(0x73, 0xda, 0xca)),
    (MemoryRow::Swap, Color::Rgb(0xbb, 0x9a, 0xf7)),
];

/// What the system itself holds of a RAM shared with a GPU (D-69): a green
/// at least `OKLab` ΔE 17.1 from every process color, the track and the
/// gray (10.1 under protanopia and deuteranopia); a shared RAM's bar has no
/// level colors to mistake it for.
pub(super) const OS_MEMORY: Color = Color::Rgb(0x5a, 0xc8, 0x78);
