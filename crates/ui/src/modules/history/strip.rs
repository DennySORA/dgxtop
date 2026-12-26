//! The strips of a history panel (D-50), one a series, each left to right:
//!
//! - the gutter: alone in its panel a strip has the top of its scale and
//!   zero there, among others its label over the top of its scale;
//! - the plot: each half of a column a bar, the mean over its time in block
//!   glyphs, colored by its level (or for a rate by its direction, as on the
//!   overview), a memory chart's tracked processes stacked at its foot in
//!   their colors (D-64); a dotted base where nothing was recorded, so a gap
//!   never reads as zero. Peaks are not drawn (D-57): the legend gives the
//!   highest of what shows. A click looks closer at the time it is made on;
//! - the legend: the value of the last bar, the mean and the peak (and for
//!   power the energy), as many as the strip has rows.

use dgxtop_core::metric::Unit;
use dgxtop_core::view::{HISTORY_GUTTER_COLUMNS, HISTORY_LEGEND_COLUMNS, HistoryPart, TimeAxis};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::color::Rgb;
use crate::format::{NOT_AVAILABLE, format_energy, format_scale_top, format_value, pad_left};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Curve, Hit};
use crate::theme::{LevelScale, ThemePalette};
use crate::widgets::{Chart, RowCursor, split_columns};

/// Marks a column where nothing was recorded.
const NO_DATA: &str = "┈";
/// So long after its last bar a series still is what that says: not all are
/// read with every beat.
const STILL_NOW_S: i64 = 15;

/// How a strip colors its columns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Paint {
    /// Each by how high its value is on a scale of its own, which need not
    /// be the strip's: a temperature stays green up to 50 °C (D-126).
    Levels(LevelScale),
    /// All alike: a rate, or a series without a bound, whose height says
    /// nothing about how much is too much.
    One(Color),
}

impl Paint {
    /// The paint of a series and the top of its scale: its level up to
    /// `bound`; without one `color`, scaled to its `peak` (D-41).
    pub(super) fn up_to(
        bound: Option<f64>,
        peak: Option<f64>,
        unit: Unit,
        color: Color,
    ) -> (Self, Option<f64>) {
        let is_scale = |top: &f64| top.is_finite() && *top > 0.0;
        match bound.filter(is_scale) {
            Some(_) if unit == Unit::DegC => (Self::Levels(LevelScale::TEMPERATURE), bound),
            Some(top) => (Self::Levels(LevelScale::share_of(top)), bound),
            None => (Self::One(color), peak.filter(is_scale)),
        }
    }
}

/// One series of a panel: what its plot draws and its legend says.
#[derive(Debug, Clone)]
pub(super) struct Strip<'a> {
    /// What it is among the others of its panel (`GPU 0`, `read`).
    pub(super) label: Span<'static>,
    /// Its mean in each bar of the time shown.
    pub(super) means: &'a [Option<f64>],
    /// The tracked processes' parts, stacked at the foot (D-64).
    pub(super) parts: &'a [HistoryPart],
    pub(super) unit: Unit,
    pub(super) paint: Paint,
    /// The top of its scale. The strips of a panel that have none share the
    /// tallest bar they show, so a device's two rates compare and the
    /// busiest stretch reaches the top (D-57).
    pub(super) scale: Option<f64>,
    pub(super) mean: Option<f64>,
    pub(super) peak: Option<f64>,
    /// Joules over the window, for a power.
    pub(super) energy: Option<f64>,
}

/// Columns of a strip's plot in `width`.
pub(super) const fn plot_width(width: u16) -> u16 {
    width.saturating_sub(HISTORY_GUTTER_COLUMNS + HISTORY_LEGEND_COLUMNS)
}

/// Draws `strips` over `axis` under one another, sharing the rows of `area`,
/// the first ones a row taller while some are left over, so none stays blank.
pub(super) fn draw_strips(
    canvas: &mut Canvas<'_>,
    area: Rect,
    strips: &[Strip<'_>],
    axis: &TimeAxis,
    theme: &ThemePalette,
) {
    let width = plot_width(area.width);
    let charts = strips.iter().map(|strip| chart_of(strip, axis, theme));
    let charts: Vec<Chart> = charts.collect();
    let unscaled = strips.iter().zip(&charts);
    let unscaled = unscaled.filter(|(strip, _)| strip.scale.is_none());
    let tallest = unscaled.filter_map(|(_, chart)| chart.peak(width));
    let tallest = tallest.reduce(f64::max).filter(|tallest| *tallest > 0.0);

    let count = saturate_u16(strips.len()).max(1);
    let (each, over) = (area.height / count, area.height % count);
    let mut rows = RowCursor::new(area);
    for (index, (strip, chart)) in (0..).zip(strips.iter().zip(charts)) {
        let Some(area) = rows.take(each + u16::from(index < over)) else {
            break;
        };
        let top = strip.scale.or(tallest);
        let gutter = Rect {
            width: HISTORY_GUTTER_COLUMNS.min(area.width),
            ..area
        };
        let beside = Rect {
            x: gutter.right(),
            width: area.width - gutter.width,
            ..area
        };
        let (plot, legend) = split_columns(beside, width);
        draw_gutter(canvas, gutter, (strip, top), strips.len() == 1, theme);
        if !plot.is_empty() {
            chart.max(top).draw(canvas, plot);
            canvas.hit(plot, Hit::Chart(plot));
        }
        draw_legend(canvas, legend, strip, axis, theme);
    }
}

/// The columns, two bars in each, and a dotted base where nothing was
/// recorded.
fn chart_of(strip: &Strip<'_>, axis: &TimeAxis, theme: &ThemePalette) -> Chart {
    let colors = match strip.paint {
        Paint::Levels(levels) => theme.ramp(levels),
        Paint::One(color) => Rgb::from(color).into(),
    };
    let parts = strip.parts.iter().map(|part| {
        let color = theme.process_color(part.slot);
        (Curve::of(part.means.iter().copied()), color.into())
    });
    Chart::of_bars(strip.means, axis.came_ns, colors)
        .parts(parts.collect())
        .fading(theme.surface)
        .mark_gaps(NO_DATA, theme.text_muted)
}

/// The gutter: its labels end at the axis line of the plot.
fn draw_gutter(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (strip, top): (&Strip<'_>, Option<f64>),
    alone: bool,
    theme: &ThemePalette,
) {
    let top = top.map_or_default(|top| format_scale_top(top, strip.unit));
    let last = area.height.saturating_sub(1);
    for row in 0..area.height {
        let label = match (alone, row) {
            (true, 0) => Span::styled(top.as_str(), theme.label_style()),
            (true, _) if row == last => Span::styled("0", theme.label_style()),
            (false, 0) => strip.label.clone(),
            (false, 1) => Span::styled(top.as_str(), theme.muted_style()),
            _ => Span::styled("", theme.muted_style()),
        };
        let tick = if label.content.is_empty() {
            "│"
        } else {
            "┤"
        };
        let width = usize::from(HISTORY_GUTTER_COLUMNS - 1);
        let line = Line::from(vec![
            Span::styled(pad_left(&label.content, width), label.style),
            Span::styled(tick, theme.border_style()),
        ]);
        let place = Rect {
            y: area.y + row,
            height: 1,
            ..area
        };
        canvas.line(place, &line);
    }
}

/// The last value, `now` where it is of the present, the mean and the peak,
/// from the first of them that fits, then the energy of a power:
/// `max 98.0%`.
fn draw_legend(
    canvas: &mut Canvas<'_>,
    area: Rect,
    strip: &Strip<'_>,
    axis: &TimeAxis,
    theme: &ThemePalette,
) {
    let entry = |label: &str, text: String, style: Style| {
        Line::from(vec![
            Span::styled(format!("{label} "), theme.label_style()),
            Span::styled(text, style),
        ])
    };
    let mut known = (0..).zip(strip.means.iter().rev());
    let last = known.find_map(|(bars, mean)| Some((bars, (*mean)?)));
    let (bars, last) = last.unzip();
    let step_s = axis.window.step_s;
    let is_now = |bars: i64| bars * step_s <= step_s.max(STILL_NOW_S);
    let is_now = axis.came_ns.is_some() && bars.is_none_or(is_now);
    let last = (if is_now { "now" } else { "last" }, last);
    let values = [last, ("avg", strip.mean), ("max", strip.peak)];
    let hidden = values.len().saturating_sub(usize::from(area.height));
    let lines = values.into_iter().skip(hidden).map(|(label, value)| {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return entry(label, NOT_AVAILABLE.to_owned(), theme.muted_style());
        };
        let style = match strip.paint {
            Paint::Levels(levels) => Style::new().fg(theme.level_color(levels.level(value))),
            Paint::One(_) => theme.text_style(),
        };
        entry(label, format_value(value, strip.unit), style)
    });
    let energy = strip.energy.into_iter();
    let energy = energy.map(|joules| entry("energy", format_energy(joules), theme.text_style()));
    let lines: Vec<Line<'_>> = lines.chain(energy).collect();
    RowCursor::new(area).write(canvas, &lines);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::history::panels::{Panel, gpu_panels, history_gpus, machine_panels};
    use crate::stage::{Screen, at_rest};
    use crate::test_fixtures::{GIB, history_view, is_shade};
    use dgxtop_core::config::Settings;
    use dgxtop_core::view::{HistoryChartKind, HistoryView};

    const WIDTH: u16 = 84;

    /// Each minute of the last hour at what `value` gives it.
    fn hour_of(value: impl Fn(u32) -> f64) -> Vec<Option<f64>> {
        (0..60).map(|minute| Some(value(minute))).collect()
    }

    /// `strips` over the last hour, in `rows` rows.
    fn shown(strips: &[Strip<'_>], rows: u16) -> Screen {
        at_rest(Rect::new(0, 0, WIDTH, rows), |canvas| {
            let theme = ThemePalette::dark();
            draw_strips(canvas, canvas.area(), strips, &history_view().axis, theme);
        })
    }

    /// The colors of the columns' feet in row `y`, from the left.
    fn feet(screen: &Screen, y: u16) -> Vec<Color> {
        let glyphs = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let plot = HISTORY_GUTTER_COLUMNS..HISTORY_GUTTER_COLUMNS + plot_width(WIDTH);
        plot.map(|x| &screen[(x, y)])
            .filter(|cell| glyphs.contains(&cell.symbol()))
            .map(|cell| cell.fg)
            .collect()
    }

    fn panels(history: &HistoryView) -> Vec<Panel<'_>> {
        let settings = Settings {
            folded: Vec::new(),
            ..Settings::default()
        };
        let theme = ThemePalette::dark();
        let gpu = &history_gpus(history)[0].entity_id;
        let of_gpu = gpu_panels(history, Some(gpu), &settings, theme);
        let machine = machine_panels(history, &settings, theme).into_iter();
        machine.chain(of_gpu).collect()
    }

    fn strips_of<'a>(panels: &'a [Panel<'a>], fold: &str) -> &'a [Strip<'a>] {
        let mut panels = panels.iter();
        &panels
            .find(|panel| panel.fold == Some(fold))
            .unwrap()
            .strips
    }

    /// Two bars a column up to the right edge, a dot under those nothing is
    /// known of, and a click anywhere on them looks closer.
    #[test]
    fn a_column_shows_two_bars() {
        let history = history_view();
        let panels = panels(&history);
        let mut cpu = strips_of(&panels, "history.cpu")[0].clone();
        let bars = [Some(100.0), Some(100.0), None, None, Some(0.0), Some(100.0)];
        cpu.means = &bars;
        let screen = shown(&[cpu], 1);
        let plot = Rect::new(HISTORY_GUTTER_COLUMNS, 0, plot_width(WIDTH), 1);
        let row: String = screen.row(0).chars().skip(plot.x.into()).collect();
        let row: String = row.chars().take(plot.width.into()).collect();
        assert!(row.ends_with("┈┈▆┈▗"), "{row}");
        assert_eq!(screen.area_of(&Hit::Chart(plot)), Some(plot));
    }

    /// The last bar is `now` only while it is of the present.
    #[test]
    fn a_series_that_ended_has_a_last_value() {
        let history = history_view();
        let panels = panels(&history);
        let mut cpu = strips_of(&panels, "history.cpu")[0].clone();
        let ended = [&[Some(40.0); 60][..], &[None; 2]].concat();
        for (unknown, says) in [(0, "now 40.0%"), (1, "now 40.0%"), (2, "last 40.0%")] {
            cpu.means = &ended[..60 + unknown];
            let text = shown(&[cpu.clone()], 3).text();
            assert!(text.contains(says), "{unknown}: {text}");
        }
    }

    /// A panel of fewer strips than its band's other panel shares the band's
    /// rows among them (D-106): no blank rows under it, the first strips a
    /// row taller while rows are left over.
    #[test]
    fn strips_share_the_rows_of_their_panel() {
        let history = history_view();
        let panels = panels(&history);
        let cpu = &strips_of(&panels, "history.cpu")[0];
        for (rows, strips, heights) in [
            (9, 3, vec![3, 3, 3]),
            (9, 1, vec![9]),
            (10, 3, vec![4, 3, 3]),
            (11, 3, vec![4, 4, 3]),
            (2, 3, vec![1, 1]),
        ] {
            let screen = shown(&vec![cpu.clone(); strips], rows);
            let plots = screen.scene.plots.iter().map(|plot| plot.area.height);
            assert_eq!(plots.collect::<Vec<_>>(), heights, "{rows} rows");
        }
    }

    /// A memory strip stacks its tracked processes at the foot of each
    /// column in their colors.
    #[test]
    fn a_memory_strip_draws_its_processes_in_their_colors() {
        let theme = ThemePalette::dark();
        let mut history = history_view();
        let mut charts = history.charts.iter_mut();
        let memory = charts.find(|chart| chart.kind == HistoryChartKind::GpuMemory);
        let memory = memory.unwrap();
        memory.means = hour_of(|_| 40.0 * GIB);
        memory.parts = vec![HistoryPart {
            slot: 2,
            means: vec![Some(30.0 * GIB); 60],
        }];
        let panels = panels(&history);
        let screen = shown(strips_of(&panels, "history.gpu_memory"), 3);
        let x = HISTORY_GUTTER_COLUMNS + plot_width(WIDTH) - 5;
        assert_eq!(screen[(x, 2)].fg, theme.process_color(2));
        assert_ne!(screen[(x, 0)].fg, theme.process_color(2));
    }

    /// A temperature strip's columns and legend stay green up to 50 °C and
    /// turn from there, like the temperatures written elsewhere (D-126):
    /// GPU 0 idles at 40 °C, then runs a job at 75 °C.
    #[test]
    fn a_temperature_strip_turns_only_past_fifty_degrees() {
        let theme = ThemePalette::dark();
        let history = history_view();
        let panels = panels(&history);
        let screen = shown(strips_of(&panels, "history.gpu_thermal"), 3);
        assert_eq!(screen[screen.place_of("75°C").unwrap()].fg, theme.warning);
        let feet = feet(&screen, 2);
        let is = |color: &Color, of| is_shade(*color, of, theme.surface);
        assert!(is(feet.first().unwrap(), theme.success));
        assert!(is(feet.last().unwrap(), theme.warning));
    }

    /// A stall pressure's strip (D-135) is as high as its own peak, which
    /// the gutter prints with its tenth, yet colored by the time lost:
    /// 2.4 % fills the strip in a color short of the red a full bounded
    /// strip would take, and 0.4 % stays green.
    #[test]
    fn a_pressure_strip_is_scaled_to_its_peak_and_colored_by_the_time_lost() {
        let theme = ThemePalette::dark();
        let mut history = history_view();
        let mut chart = history.charts[0].clone();
        chart.kind = HistoryChartKind::MemoryPressureSome;
        (chart.scale_max, chart.peak, chart.mean) = (None, Some(2.4), Some(0.4));
        chart.means = hour_of(|minute| if minute >= 50 { 2.4 } else { 0.4 });
        history.charts.push(chart);
        let panels = panels(&history);
        // The RAM in use above it, three rows each.
        let screen = shown(strips_of(&panels, "history.memory"), 6);
        assert!(screen.row(3).starts_with("  some┤"), "{}", screen.text());
        assert!(screen.row(4).starts_with("  2.4%┤"), "{}", screen.text());
        let now = screen[screen.place_of("2.4% ").unwrap()].fg;
        assert_ne!(now, theme.success);
        assert_ne!(now, theme.danger, "full height, far from red");
        let feet = feet(&screen, 5);
        let is = |color: &Color, of| is_shade(*color, of, theme.surface);
        assert!(is(feet.first().unwrap(), theme.success));
        assert!(is(feet.last().unwrap(), now));
    }

    /// A device's rates compare (D-57): both are drawn against the tallest
    /// column of the two, one a minute here: the read's last averages
    /// 59 KiB/s, below its 64 KiB/s peak within the minute.
    #[test]
    fn a_rate_pair_scales_to_its_tallest_column() {
        let history = history_view();
        let panels = panels(&history);
        let screen = shown(strips_of(&panels, "history.disk"), 8);
        for (y, start) in [
            (0, "  read┤"),
            (1, " 59K/s┤"),
            (4, " write┤"),
            (5, " 59K/s┤"),
        ] {
            assert!(screen.row(y).starts_with(start), "{}", screen.text());
        }
    }
}
