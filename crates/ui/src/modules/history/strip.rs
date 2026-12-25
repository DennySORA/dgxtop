//! The strips of a history panel (D-50), one a series, each left to right:
//!
//! - the gutter: alone in its panel a strip has the top of its scale and
//!   zero there, among others its label over the top of its scale;
//! - the plot: each column the mean over its time in block glyphs, colored
//!   by its level (or for a rate by its direction, as on the overview), a
//!   memory chart's tracked processes stacked at its foot in their colors
//!   (D-64); a dotted base where nothing was recorded, so a gap never reads
//!   as zero. Peaks are not drawn (D-57): the legend gives the window's
//!   peak;
//! - the legend: the value now (or a run's last), the mean and the peak
//!   (and for power the energy), as many as the strip has rows.

use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{
    HISTORY_GUTTER_COLUMNS, HISTORY_LEGEND_COLUMNS, HistoryPart, HistoryPointView,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::axis::Window;
use crate::format::{NOT_AVAILABLE, format_energy, format_scale_top, format_value, pad_left};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::{LevelScale, ThemePalette};
use crate::widgets::{Chart, RowCursor, split_columns};

/// Marks a column where nothing was recorded.
const NO_DATA: &str = "┈";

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
    pub(super) points: &'a [HistoryPointView],
    /// The tracked processes' parts, stacked at the foot (D-64).
    pub(super) parts: &'a [HistoryPart],
    pub(super) unit: Unit,
    pub(super) paint: Paint,
    /// The top of its scale. The strips of a panel that have none share the
    /// tallest column they draw, so a device's two rates compare and the
    /// busiest stretch reaches the top (D-57).
    pub(super) scale: Option<f64>,
    /// The legend's first entry: `now`, or for a run that ended `last`.
    pub(super) latest: (&'static str, Option<f64>),
    pub(super) mean: Option<f64>,
    pub(super) peak: Option<f64>,
    /// Joules over the window, for a power.
    pub(super) energy: Option<f64>,
}

/// Columns of a strip's plot in `width`.
pub(super) const fn plot_width(width: u16) -> u16 {
    width.saturating_sub(HISTORY_GUTTER_COLUMNS + HISTORY_LEGEND_COLUMNS)
}

/// Draws `strips` under one another, sharing the rows of `area`, the first
/// ones a row taller while some are left over, so none stays blank.
pub(super) fn draw_strips(
    canvas: &mut Canvas<'_>,
    area: Rect,
    strips: &[Strip<'_>],
    window: &Window,
    theme: &ThemePalette,
) {
    let window = (window.start_ns, window.end_ns);
    let means = strips.iter().map(|strip| {
        let bars = strip.points.iter();
        let bars = bars.map(|bar| (bar.start_utc_ns, bar.end_utc_ns, bar.mean));
        columns_of(bars, window, plot_width(area.width))
    });
    let means: Vec<Vec<Option<f64>>> = means.collect();
    let unscaled = strips.iter().zip(&means);
    let unscaled = unscaled.filter(|(strip, _)| strip.scale.is_none());
    let columns = unscaled.flat_map(|(_, means)| means.iter().flatten().copied());
    let tallest = columns.reduce(f64::max).filter(|tallest| *tallest > 0.0);

    let count = saturate_u16(strips.len()).max(1);
    let (each, over) = (area.height / count, area.height % count);
    let mut rows = RowCursor::new(area);
    for (index, (strip, means)) in (0..).zip(strips.iter().zip(&means)) {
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
        let (plot, legend) = split_columns(beside, plot_width(area.width));
        draw_gutter(canvas, gutter, (strip, top), strips.len() == 1, theme);
        draw_plot(canvas, plot, strip, (means, top), theme);
        draw_legend(canvas, legend, strip, theme);
    }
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

/// The columns, then the dotted base where nothing was recorded.
fn draw_plot(
    canvas: &mut Canvas<'_>,
    area: Rect,
    strip: &Strip<'_>,
    (means, top): (&[Option<f64>], Option<f64>),
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let chart = match strip.paint {
        Paint::Levels(levels) => Chart::of_levels(means, Some(levels), theme),
        Paint::One(color) => Chart::new(means, color.into()),
    };
    let parts = strip.parts.iter().map(|part| {
        // As many even cells as it has means, over the same window.
        let cells = (0..).zip(&part.means);
        let cells = cells.map(|(cell, mean)| (cell, cell + 1, *mean));
        let count = u64::try_from(part.means.len()).unwrap_or(u64::MAX);
        columns_of(cells, (0, count), area.width)
    });
    let parts: Vec<Vec<Option<f64>>> = parts.collect();
    let stacked = strip.parts.iter().zip(&parts);
    let stacked = stacked.map(|(part, means)| {
        let color = theme.process_color(part.slot);
        (means.as_slice(), color.into())
    });
    let chart = chart.max(top).parts(stacked.collect());
    chart.fading(theme.surface).draw(canvas, area);
    let base = area.bottom() - 1;
    for (x, mean) in (area.x..).zip(means) {
        if mean.is_none() {
            let cells = canvas.buffer_mut();
            cells.set_string(x, base, NO_DATA, theme.muted_style());
        }
    }
}

/// The value now, the mean and the peak, from the first of them that fits,
/// then the energy of a power: `max 98.0%`.
fn draw_legend(canvas: &mut Canvas<'_>, area: Rect, strip: &Strip<'_>, theme: &ThemePalette) {
    let entry = |label: &str, text: String, style: Style| {
        Line::from(vec![
            Span::styled(format!("{label} "), theme.label_style()),
            Span::styled(text, style),
        ])
    };
    let values = [strip.latest, ("avg", strip.mean), ("max", strip.peak)];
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

/// `width` columns over the time from `start` to `end`: in each the mean of
/// the `cells` it overlaps, a `(from, to, mean)` weighted by the overlap;
/// `None` where no cell with a value does, so a gap stays blank.
fn columns_of(
    cells: impl Iterator<Item = (u64, u64, Option<f64>)>,
    (start, end): (u64, u64),
    width: u16,
) -> Vec<Option<f64>> {
    let span = u128::from(end.saturating_sub(start)).max(1);
    // Times count `width`-fold, so that the edges of the columns, at the
    // multiples of the span, are whole.
    let place = |time: u64| {
        let since = u128::from(time.saturating_sub(start)).min(span);
        since * u128::from(width)
    };
    let mut sums = vec![(0.0, 0.0); usize::from(width)];
    for (from, to, mean) in cells {
        let Some(mean) = mean.filter(|mean| mean.is_finite()) else {
            continue;
        };
        let (from, to) = (place(from), place(to));
        for column in from / span..to.div_ceil(span) {
            let overlap = to.min((column + 1) * span) - from.max(column * span);
            let weight = overlap.to_f64_lossy();
            let column = usize::try_from(column).unwrap_or(usize::MAX);
            if let Some((sum, weights)) = sums.get_mut(column) {
                *sum += mean * weight;
                *weights += weight;
            }
        }
    }
    let means = sums.into_iter();
    means
        .map(|(sum, weights)| (weights > 0.0).then(|| sum / weights))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::history::panels::{Panel, gpu_panels, history_gpus, machine_panels};
    use crate::stage::{Screen, at_rest};
    use crate::test_fixtures::{GIB, HISTORY_END, history_view, is_shade};
    use dgxtop_core::config::Settings;
    use dgxtop_core::view::{HistoryChartKind, HistoryView};

    const SECOND: u64 = 1_000_000_000;
    const HOUR_START: u64 = HISTORY_END - 3_600 * SECOND;
    const WIDTH: u16 = 84;

    /// Each minute of the last hour at what `value` gives it.
    fn hour_of(value: impl Fn(u64) -> f64) -> Vec<HistoryPointView> {
        let point = |minute: u64| HistoryPointView {
            start_utc_ns: HOUR_START + minute * 60 * SECOND,
            end_utc_ns: HOUR_START + (minute + 1) * 60 * SECOND,
            mean: Some(value(minute)),
            max: Some(value(minute)),
        };
        (0..60).map(point).collect()
    }

    /// `strips` over the last hour, in `rows` rows.
    fn shown(strips: &[Strip<'_>], rows: u16) -> Screen {
        let window = Window {
            start_ns: HOUR_START,
            end_ns: HISTORY_END,
            utc_offset_s: 0,
        };
        at_rest(Rect::new(0, 0, WIDTH, rows), |canvas| {
            let theme = ThemePalette::dark();
            draw_strips(canvas, canvas.area(), strips, &window, theme);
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
        let of_gpu = gpu_panels(history, gpu, &settings, theme);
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

    #[test]
    fn columns_follow_time_and_keep_gaps() {
        // Four cells of 10 s over 40 s in four columns: one each.
        let cells = [
            (0, 10, Some(10.0)),
            (10, 20, None),
            (20, 30, Some(30.0)),
            (30, 40, Some(40.0)),
        ];
        let columns = |window, width| columns_of(cells.into_iter(), window, width);
        assert_eq!(
            columns((0, 40), 4),
            [Some(10.0), None, Some(30.0), Some(40.0)]
        );
        // Two columns merge two cells each; the gap only narrows the
        // weight, it never counts as zero.
        assert_eq!(columns((0, 40), 2), [Some(10.0), Some(35.0)]);
        // Three of 13⅓ s each: the last has all of a cell and a third of
        // the one before it.
        let thirds = columns((0, 40), 3);
        assert_eq!(thirds[0], Some(10.0));
        assert!((thirds[2].unwrap() - 37.5).abs() < 1e-9, "{thirds:?}");
        // Eight: a cell covers two; what lies before the window is left out.
        let late = columns((30, 70), 8);
        assert_eq!(late[..3], [Some(40.0), Some(40.0), None]);
        assert_eq!(late[3..], [None; 5]);
        assert_eq!(columns((0, 40), 0), []);
        // A run whose bars are not read yet has neither cells nor a span.
        assert_eq!(columns_of(std::iter::empty(), (0, 0), 2), [None; 2]);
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
            let plots = screen.scene.parts.iter().map(|part| part.area.height);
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
        memory.points = hour_of(|_| 40.0 * GIB);
        memory.parts = vec![HistoryPart {
            slot: 2,
            means: vec![Some(30.0 * GIB); 60],
        }];
        let panels = panels(&history);
        let screen = shown(strips_of(&panels, "history.gpu_memory"), 3);
        let x = HISTORY_GUTTER_COLUMNS + 5;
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
        chart.points = hour_of(|minute| if minute >= 50 { 2.4 } else { 0.4 });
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
