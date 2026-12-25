//! The history views' time axis (D-50, D-77, D-82): under each column of
//! panels, a label at every tick of the window on the local clock the bars
//! follow ([`clock_ticks`]): `14:00`, a day's first tick `10-11`, or for
//! day steps the dates, at a step that gives the window about six ticks.
//! The Overview's bars end with the one being filled now and a run's with
//! its latest, maybe days ago, so both read the clock rather than "ago".
//! A label that would touch its right neighbour is left out.

use ratatui::layout::Rect;

use crate::format::{display_width, format_local_clock, format_local_date};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// Most ticks a window gets besides its latest.
const MAX_TICKS: i64 = 6;
const DAY: i64 = 86_400;
/// Steps between two ticks in seconds, the finest first, and the longest,
/// for the 300 days of day bars.
const STEPS: [i64; 17] = [
    60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 14_400, 21_600, 43_200, DAY, 172_800,
    604_800, 1_209_600, 2_592_000,
];
const LONGEST_STEP: i64 = 90 * DAY;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// The time a page's charts draw, on the wall clock, whole bars of it, and
/// how far east of UTC the local clock is, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Window {
    pub(super) start_ns: u64,
    pub(super) end_ns: u64,
    pub(super) utc_offset_s: i32,
}

/// A tick: its column in the plot and its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tick {
    column: u16,
    label: String,
}

/// The ticks of `window` over `width` columns at local times on round
/// steps, the latest first.
pub(super) fn clock_ticks(window: &Window, width: u16) -> Vec<Tick> {
    // Seconds on the local clock from here on.
    let local =
        |utc_ns: u64| (utc_ns / NANOS_PER_SECOND).cast_signed() + i64::from(window.utc_offset_s);
    let (start, end) = (local(window.start_ns), local(window.end_ns));
    let span = end - start;
    if width < 2 || span <= 0 {
        return Vec::new();
    }
    let mut steps = STEPS.into_iter();
    let step = steps.find(|step| span / step <= MAX_TICKS);
    let step = step.unwrap_or(LONGEST_STEP);
    let latest = end.div_euclid(step) * step;
    std::iter::successors(Some(latest), |tick| Some(tick - step))
        .take_while(|tick| *tick >= start)
        .map(|tick| {
            let column = (tick - start) * i64::from(width - 1) / span;
            let of_day = if tick.rem_euclid(DAY) == 0 {
                format_local_date
            } else {
                format_local_clock
            };
            Tick {
                column: u16::try_from(column).unwrap_or(u16::MAX),
                label: of_day(tick * NANOS_PER_SECOND.cast_signed(), 0),
            }
        })
        .collect()
}

/// Draws `ticks`, the rightmost first, under the `plot` they are of.
pub(super) fn draw_axis(canvas: &mut Canvas<'_>, plot: Rect, ticks: &[Tick], theme: &ThemePalette) {
    // Right to left, so the recent ticks win when crowded.
    let mut free_until = plot.right();
    for tick in ticks {
        let width = saturate_u16(display_width(&tick.label));
        let centered = (plot.x + tick.column).saturating_sub(width / 2);
        let x = centered.min(plot.right().saturating_sub(width)).max(plot.x);
        if x + width <= free_until {
            let cells = canvas.buffer_mut();
            cells.set_string(x, plot.y, &tick.label, theme.muted_style());
            free_until = x.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60 * NANOS_PER_SECOND;
    /// 2026-10-04T00:00:00Z.
    const MIDNIGHT: u64 = 1_791_072_000_000_000_000;

    fn clock_labels((start_ns, end_ns): (u64, u64), utc_offset_s: i32) -> Vec<(u16, String)> {
        let window = Window {
            start_ns,
            end_ns,
            utc_offset_s,
        };
        let ticks = clock_ticks(&window, 81).into_iter();
        ticks.map(|tick| (tick.column, tick.label)).collect()
    }

    /// A run's axis reads the local clock, a day's first tick its date.
    #[test]
    fn a_run_axis_reads_the_local_clock() {
        // 80 minutes to 09:30 at UTC+8: every 15 minutes.
        let end = MIDNIGHT + 90 * MINUTE;
        let labels = clock_labels((end - 80 * MINUTE, end), 8 * 3_600);
        assert_eq!(labels[0], (80, "09:30".to_owned()));
        assert_eq!(labels[1], (65, "09:15".to_owned()));
        assert_eq!(labels.last().unwrap().1, "08:15");
        // Two days: every 12 hours; midnights as dates.
        let days = clock_labels((MIDNIGHT - 2 * 24 * 60 * MINUTE, MIDNIGHT), 0);
        let texts: Vec<&str> = days.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(texts, vec!["10-04", "12:00", "10-03", "12:00", "10-02"]);
        // Twenty days of day bars: weekly dates.
        let weeks = clock_labels((MIDNIGHT - 20 * 24 * 60 * MINUTE, MIDNIGHT), 0);
        assert!(
            weeks.iter().all(|(_, label)| label.contains('-')),
            "{weeks:?}"
        );
        // Sixty days of day bars (D-82): about six date ticks.
        let months = clock_labels((MIDNIGHT - 60 * 24 * 60 * MINUTE, MIDNIGHT), 0);
        assert!((4..=7).contains(&months.len()), "{months:?}");
        // A run whose bars are not read yet has no time to show.
        assert_eq!(clock_labels((0, 0), 0), []);
    }
}
