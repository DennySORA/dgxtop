//! The history views' time axis (D-50, D-77, D-82): under each column of
//! panels, a label at every tick of the time shown, on the local clock its
//! bars follow ([`clock_ticks`]): `14:00`, or `14:00:15` where ticks are
//! closer than minutes, a day's first tick `10-11`, or for day steps the
//! dates, at a step that gives about six ticks. The middle of a label stands
//! at its time. The bars may end days ago, so they read the clock rather
//! than "ago". A label that would touch its right neighbour is left out.

use dgxtop_core::view::TimeAxis;
use ratatui::layout::Rect;

use crate::format::{
    display_width, format_local_clock, format_local_date, format_local_second, format_local_short,
};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// Most ticks a chart gets besides its latest.
const MAX_TICKS: i64 = 6;
const MINUTE: i64 = 60;
const DAY: i64 = 86_400;
/// Steps between two ticks in seconds, the finest first, and the longest,
/// for the 300 days of day bars.
const STEPS: [i64; 21] = [
    5, 10, 15, 30, MINUTE, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 14_400, 21_600, 43_200,
    DAY, 172_800, 604_800, 1_209_600, 2_592_000,
];
const LONGEST_STEP: i64 = 90 * DAY;
const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// A tick: the bars left of it, two a column, and its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules) struct Tick {
    bars: u16,
    label: String,
}

/// The ticks of `axis` under `width` columns of its bars at local times on
/// round steps, the latest first.
pub(in crate::modules) fn clock_ticks(axis: &TimeAxis, width: u16) -> Vec<Tick> {
    let end = axis.end_s() + i64::from(axis.utc_offset_s);
    let span = axis.window.step_s * 2 * i64::from(width);
    ticks_between((end - span, end), width)
}

/// The same under `width` columns from `start` to `end`, seconds on the
/// local clock.
pub(in crate::modules) fn ticks_between((start, end): (i64, i64), width: u16) -> Vec<Tick> {
    let span = end.saturating_sub(start);
    if span <= 0 || width == 0 {
        return Vec::new();
    }
    let mut steps = STEPS.into_iter();
    let step = steps.find(|step| span / step <= MAX_TICKS);
    let step = step.unwrap_or(LONGEST_STEP);
    let latest = end.div_euclid(step) * step;
    std::iter::successors(Some(latest), |tick| Some(tick - step))
        .take_while(|tick| *tick >= start)
        .map(|tick| {
            let label = if tick.rem_euclid(DAY) == 0 {
                format_local_date
            } else if step < MINUTE {
                format_local_second
            } else {
                format_local_clock
            };
            let bars = (tick - start) * 2 * i64::from(width) / span;
            Tick {
                bars: u16::try_from(bars).unwrap_or(u16::MAX),
                label: label(tick * NANOS_PER_SECOND, 0),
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
        let left = tick.bars.saturating_sub(width) / 2;
        let x = plot.x + left.min(plot.width.saturating_sub(width));
        if x + width <= free_until {
            let cells = canvas.buffer_mut();
            cells.set_string(x, plot.y, &tick.label, theme.muted_style());
            free_until = x.saturating_sub(1);
        }
    }
}

/// Draws `ticks` into the lower border of the panel that `plot` is in, whose
/// row it is given: `┴18:00──────┴19:00`. A panel full of charts has its
/// clock without giving up a row for it.
pub(in crate::modules) fn draw_border_axis(
    canvas: &mut Canvas<'_>,
    plot: Rect,
    ticks: &[Tick],
    theme: &ThemePalette,
) {
    let mut free_until = plot.right();
    for tick in ticks {
        let x = plot.x + (tick.bars / 2).min(plot.width.saturating_sub(1));
        let width = saturate_u16(display_width(&tick.label));
        if x + width < free_until {
            let cells = canvas.buffer_mut();
            cells.set_string(x, plot.y, "┴", theme.muted_style());
            cells.set_string(x + 1, plot.y, &tick.label, theme.label_style());
            free_until = x;
        }
    }
}

/// `keys`, the fullest first, each after those that go through the time as
/// far as `axis` knows of more, then alone.
pub(in crate::modules) fn with_time_keys(keys: &[&str], axis: Option<&TimeAxis>) -> Vec<String> {
    let along: &[&str] = match axis.map(|axis| (axis.has_earlier(), axis.is_earlier())) {
        Some((true, true)) => &[
            "[/] earlier/later · Esc now",
            "[/] move · Esc now",
            "[/] move",
        ],
        Some((false, true)) => &["] later · Esc now", "] later"],
        Some((true, false)) => &["[ earlier"],
        Some((false, false)) | None => &[],
    };
    let both = keys
        .iter()
        .flat_map(|keys| along.iter().map(move |along| format!("{along} · {keys}")));
    both.chain(keys.iter().map(|keys| (*keys).to_owned()))
        .collect()
}

/// ` · 12-25 22:14 – 23:44` for a title while `axis` shows an earlier time.
pub(in crate::modules) fn earlier_time(axis: &TimeAxis) -> String {
    if !axis.is_earlier() {
        return String::new();
    }
    let [start, end] = [axis.start_s(), axis.end_s()].map(|time| time * NANOS_PER_SECOND);
    let offset = axis.utc_offset_s;
    let is_one_day = format_local_date(start, offset) == format_local_date(end, offset);
    let until = if is_one_day {
        format_local_clock
    } else {
        format_local_short
    };
    let from = format_local_short(start, offset);
    format!(" · {from} – {}", until(end, offset))
}

#[cfg(test)]
mod tests {
    use dgxtop_core::bars::{BarSize, SPARE_BARS, Window};

    use super::*;

    const HOUR: i64 = 3_600;
    /// 2026-10-04T00:00:00Z.
    const MIDNIGHT: i64 = 1_791_072_000;
    const WIDTH: u16 = 80;

    /// 160 bars of `step_s` that end at `end_s`.
    fn axis(step_s: i64, end_s: i64, utc_offset_s: i32) -> TimeAxis {
        TimeAxis {
            bar: BarSize::OneMinute,
            window: Window {
                start_s: end_s - (160 + 2) * step_s,
                step_s,
                count: 160 + SPARE_BARS,
            },
            utc_offset_s,
            recorded: (0, end_s - 1),
            came_ns: None,
        }
    }

    fn labels(axis: &TimeAxis) -> Vec<(u16, String)> {
        let ticks = clock_ticks(axis, WIDTH).into_iter();
        ticks.map(|tick| (tick.bars, tick.label)).collect()
    }

    /// A tick stands at a round local time, a day's first is its date, and
    /// closer than minutes they tell the seconds.
    #[test]
    fn the_axis_reads_the_local_clock() {
        // 80 minutes in bars of 30 s to 09:30 at UTC+8.
        let end = MIDNIGHT + HOUR + 1_800;
        let ticks = labels(&axis(30, end, 8 * 3_600));
        assert_eq!(ticks[0], (160, "09:30".to_owned()));
        assert_eq!(ticks[1], (130, "09:15".to_owned()));
        assert_eq!(ticks.last().unwrap().1, "08:15");
        let seconds = labels(&axis(1, MIDNIGHT + 30, 0));
        let texts = seconds.iter().map(|(_, label)| label.as_str());
        let texts: Vec<&str> = texts.collect();
        assert_eq!(
            texts,
            [
                "00:00:30", "10-04", "23:59:30", "23:59:00", "23:58:30", "23:58:00"
            ]
        );
        // Months of day bars: about six dates.
        let months = labels(&axis(DAY, MIDNIGHT, 0));
        assert!((4..=7).contains(&months.len()), "{months:?}");
        assert!(months.iter().all(|(_, label)| label.contains('-')));
        assert_eq!(clock_ticks(&axis(1, MIDNIGHT, 0), 0), []);
    }

    /// The title names an earlier time, its day once unless it ends on
    /// another.
    #[test]
    fn a_title_names_an_earlier_time() {
        let mut shown = axis(60, MIDNIGHT + 5 * HOUR, 0);
        assert_eq!(earlier_time(&shown), "", "up to the present");
        shown.recorded.1 = MIDNIGHT + 9 * HOUR;
        assert_eq!(earlier_time(&shown), " · 10-04 02:20 – 05:00");
        shown.utc_offset_s = -4 * 3_600;
        assert_eq!(earlier_time(&shown), " · 10-03 22:20 – 10-04 01:00");
    }

    /// Only the keys that lead somewhere are named.
    #[test]
    fn the_keys_of_the_time_lead_somewhere() {
        let mut shown = axis(60, MIDNIGHT, 0);
        let named = |axis: &TimeAxis| with_time_keys(&["L time"], Some(axis));
        assert_eq!(named(&shown), ["[ earlier · L time", "L time"]);
        shown.recorded.1 = MIDNIGHT;
        assert_eq!(named(&shown)[0], "[/] earlier/later · Esc now · L time");
        shown.recorded.0 = shown.start_s();
        assert_eq!(named(&shown)[0], "] later · Esc now · L time");
        shown.recorded.1 -= 1;
        assert_eq!(named(&shown), ["L time"], "all of it shows");
        assert_eq!(with_time_keys(&["L time"], None), ["L time"]);
    }
}
