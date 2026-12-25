//! CPU module: the CPU's model on the title (an arm64 CPU's kinds of
//! cores, D-132); the first temperature (in the level color of its 0–100 °C
//! scale, D-104) with the cluster it comes from where it is the hottest of
//! several (D-137), the first CPU package's power after `⚡` (D-106) and the
//! current and maximum frequency of each kind of core, with the limit the
//! cpufreq policy sets where it caps them (D-136), with load and tasks
//! on the same line when they fit; the
//! utilization bar with its chart under it (D-43); the usr/sys/iowait/steal
//! breakdown, joined by the CPU's stall pressure when both fit (D-135). In
//! the overview it starts collapsed (D-36); a click on the panel or `c` adds
//! what the first line has no room for: every core with its bar, its
//! temperature and its frequency, and the other sensors (D-166).

use dgxtop_core::metric::Unit;
use dgxtop_core::view::{CoreView, CpuView, FrequencyGroup, MetricCell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::figures::{NOT_READ, gap, glance, named, power_icon, separator};
use super::{Show, pressure};
use crate::format::{clean, fixed, pad_left, truncate_to_width, value_text};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::widgets::{Chart, EMPTY_PANEL_ROWS, Meter, RowCursor, draw_empty_panel, draw_panel};

/// Narrowest cell of a core: its id, a bar, its share and a gutter.
const MIN_CORE_CELL: u16 = 16;
/// Columns of a core's id and the blank after it.
const CORE_ID: u16 = 4;
/// Core rows aimed for before adding grid columns.
const PREFERRED_CORE_ROWS: u16 = 16;
/// What stays of a core's bar beside more than its share.
const LEAST_CORE_BAR: u16 = 8;
/// Rows of the cores under which the other sensors give way.
const LEAST_CORE_ROWS: u16 = 2;
/// Rows of the utilization chart under the bar (D-43).
const CHART_ROWS: u16 = 3;
/// What it keeps of them before the cores stand in more columns.
const LEAST_CHART_ROWS: u16 = 1;
/// Rows besides the text lines: the utilization bar and its chart.
const BAR_AND_CHART_ROWS: u16 = 1 + CHART_ROWS;
/// Columns of a share (`45.3%`, `100%`).
const PERCENT_WIDTH: u16 = 5;
/// After its title.
const CLOSED: &str = " ▸";
const OPEN: &str = " ▾";
/// The keys acting on the panel, at the right of its title (D-70): the
/// fullest form that fits beside the CPU's name.
const OPENING_KEYS: &[&str] = &["c/click cores", "c cores"];
const CLOSING_KEYS: &[&str] = &["c/click collapse", "c collapse"];
/// Breakdown marker drawn in each part's color.
const SWATCH: &str = "■ ";
/// What a core does not tell now: an idle one has no frequency.
const NOT_TOLD: &str = "–";
/// A kilohertz, the step cpufreq counts in, in the megahertz of a cell.
const MEGAHERTZ_PER_KILOHERTZ: f64 = 0.001;

/// The rows it takes in a panel `width` wide: closed, its chart and the lines
/// around it; open, its cores and other sensors too.
pub(crate) fn rows(show: &Show<'_>, width: u16) -> u16 {
    let Some(cpu) = show.model.modules.cpu.as_deref() else {
        return EMPTY_PANEL_ROWS;
    };
    let inner = width.saturating_sub(2);
    let text = text_lines(cpu, inner, show.theme).len();
    let closed = 2 + saturate_u16(text) + BAR_AND_CHART_ROWS;
    if !show.ui.cpu_open {
        return closed;
    }
    let sensors = saturate_u16(sensor_lines(cpu, inner, show.theme).len());
    closed + sensors + Grid::of(cpu.cores.len(), inner, PREFERRED_CORE_ROWS).rows
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(cpu) = show.model.modules.cpu.as_deref() else {
        draw_empty_panel(canvas, area, "CPU", NOT_READ, theme);
        return;
    };
    let open = show.ui.cpu_open;
    let mut title = format!("CPU{}", if open { OPEN } else { CLOSED });
    if let Some(name) = cpu.model.as_deref() {
        title.push(' ');
        title.push_str(&clean(name));
    }
    let keys = if open { CLOSING_KEYS } else { OPENING_KEYS };
    let inner = draw_panel(canvas, area, &title, keys, theme);
    // A click on the closed panel opens it; open, only its title closes it,
    // so a click on a core does nothing.
    let handle = if open {
        Rect { height: 1, ..area }
    } else {
        area
    };
    canvas.hit(handle, Hit::Cpu);
    let mut rows = RowCursor::new(inner);
    let mut above = text_lines(cpu, inner.width, theme);
    let mut below = above.split_off(1);
    let cores = if open {
        let around = 2 + LEAST_CHART_ROWS + saturate_u16(below.len());
        let mut left = rows.remaining().saturating_sub(around);
        let sensors = sensor_lines(cpu, inner.width, theme);
        let taken = saturate_u16(sensors.len());
        if left >= taken + LEAST_CORE_ROWS {
            below.extend(sensors);
            left -= taken;
        }
        Grid::of(cpu.cores.len(), inner.width, left).rows.min(left)
    } else {
        0
    };
    // The chart takes the rows the others leave, so none stays blank where
    // the panel beside it is taller or the cores fill fewer (D-70).
    let under = saturate_u16(below.len()) + cores;
    let chart = rows.remaining().saturating_sub(1 + under);
    for line in above {
        if let Some(row) = rows.next_row() {
            canvas.line(row, &line);
        }
    }
    let least = if open {
        1 + LEAST_CHART_ROWS
    } else {
        BAR_AND_CHART_ROWS
    };
    if let Some(area) = rows.take(chart.max(least)) {
        draw_utilization(canvas, area, cpu, theme);
    }
    for line in below {
        if let Some(row) = rows.next_row() {
            canvas.line(row, &line);
        }
    }
    if let Some(area) = rows.take(cores) {
        draw_cores(canvas, area, &cpu.cores, theme);
    }
}

/// The temperatures and powers beside those of the first line, as many on a
/// line as fit, their kind told once: `cluster 0e 42°C  0p 45°C  SoC 45°C`.
fn sensor_lines(cpu: &CpuView, width: u16, theme: &ThemePalette) -> Vec<Line<'static>> {
    let temperatures = cpu.package_temperatures.iter().chain(&cpu.soc_temperatures);
    let powers = cpu.package_power.iter().skip(1).chain(&cpu.power);
    let others = temperatures.skip(1).chain(powers);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut last_kind = String::new();
    for sensor in others.filter(|sensor| sensor.cell.value_f64().is_some()) {
        let name = clean(&sensor.label);
        let (kind, own) = name.split_once(' ').unwrap_or((&name, &name));
        let told = |name: &str| {
            let mut spans = vec![named(name, theme)];
            spans.extend(glance(&sensor.cell, style_of(&sensor.cell, theme), theme));
            Line::from(spans)
        };
        let short = told(if kind == last_kind { own } else { &name });
        let between = gap(theme);
        match lines.last_mut() {
            Some(line) if line.width() + between.width() + short.width() <= usize::from(width) => {
                line.push_span(between);
                line.extend(short);
            }
            _ => lines.push(told(&name)),
        }
        kind.clone_into(&mut last_kind);
    }
    lines
}

/// The sensors line first, joined by load and tasks when both fit `width`,
/// then the breakdown, joined by the CPU's stall pressure, while it has
/// something to say (D-143), when both fit (D-135), and, when it did not
/// fit, the load line.
fn text_lines(cpu: &CpuView, width: u16, theme: &ThemePalette) -> Vec<Line<'static>> {
    let load = load_line(cpu, theme);
    let summary = fitting_summary(cpu, &load, width, theme);
    let mut lines = join_if_fits(summary, load, width, theme);
    let breakdown = breakdown_line(cpu, theme);
    let below_chart = match pressure::telling(cpu.pressure.as_ref()) {
        Some(stalls) => join_if_fits(breakdown, pressure::line(stalls, theme), width, theme),
        None => vec![breakdown],
    };
    lines.splice(1..1, below_chart);
    lines
}

/// `first` and `second` on one line where both fit `width`, else each on
/// its own.
fn join_if_fits(
    mut first: Line<'static>,
    second: Line<'static>,
    width: u16,
    theme: &ThemePalette,
) -> Vec<Line<'static>> {
    let between = separator(theme);
    if first.width() + between.width() + second.width() > usize::from(width) {
        return vec![first, second];
    }
    first.push_span(between);
    first.extend(second);
    vec![first]
}

/// `util ▆▆▆▆▆▆▆▆▆ 45.3%` with the utilization history under it (D-43).
fn draw_utilization(canvas: &mut Canvas<'_>, area: Rect, cpu: &CpuView, theme: &ThemePalette) {
    let history = Chart::of_levels(&cpu.utilization_trend.points, None, theme)
        .max(Some(100.0))
        .fading(theme.surface);
    let name = Span::styled("util", theme.label_style());
    Meter::new(name, &value_text(&cpu.total), share_of(&cpu.total))
        .value_end(PERCENT_WIDTH)
        .history(Some(history))
        .draw(canvas, area, theme);
}

/// A percentage as a share, 0 to 1.
fn share_of(percent: &MetricCell) -> Option<f64> {
    percent.value_f64().map(|percent| percent / 100.0)
}

/// `71°C │ ⚡12 W │ 2.1/2.8 GHz · 3.4/3.9 GHz` (D-66): the first temperature
/// in its level color (D-104), the first CPU package's power while it has a
/// value (D-106) and, per kind of core, the mean frequency its cores run at
/// now (D-67) over their maximum; the expanded panel lists every sensor.
fn summary_line(cpu: &CpuView, theme: &ThemePalette) -> Line<'static> {
    summary_with(cpu, None, theme)
}

/// [`summary_line`] with the cluster its temperature comes from after it,
/// `89°C cluster 0p` (D-137), where the package's temperature is its
/// hottest cluster's; `None` where a sensor reports the package itself.
fn named_summary_line(cpu: &CpuView, theme: &ThemePalette) -> Option<Line<'static>> {
    let cluster = cpu.hottest_cluster.as_deref()?;
    Some(summary_with(cpu, Some(cluster), theme))
}

/// The summary line; `origin` follows a package's temperature, muted.
fn summary_with(cpu: &CpuView, origin: Option<&str>, theme: &ThemePalette) -> Line<'static> {
    let package = cpu.package_temperatures.first();
    let temperature = package.or_else(|| cpu.soc_temperatures.first());
    let mut parts: Vec<Vec<Span<'static>>> = Vec::new();
    if let Some(sensor) = temperature {
        let mut spans = glance(&sensor.cell, theme.temperature_style(&sensor.cell), theme);
        let read = package.is_some() && sensor.cell.value_f64().is_some();
        if let Some(origin) = origin.filter(|_| read) {
            let origin = format!(" {}", clean(origin));
            spans.push(Span::styled(origin, theme.muted_style()));
        }
        parts.push(spans);
    }
    // Shown only while it is read: a host whose CPU power cannot be read
    // has none (D-106).
    let power = cpu.package_power.first().map(|power| &power.cell);
    if let Some(power) = power.filter(|power| power.value_f64().is_some()) {
        let mut spans = vec![power_icon(theme)];
        spans.extend(glance(power, theme.cell_style(power), theme));
        parts.push(spans);
    }
    if !cpu.frequencies.is_empty() {
        parts.push(frequency_spans(&cpu.frequencies, theme));
    }
    let mut spans = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            spans.push(separator(theme));
        }
        spans.extend(part);
    }
    Line::from(spans)
}

/// The summary line, naming the hottest cluster after the temperature
/// (D-137) unless that would push `load` off its line or the line past
/// `width`: the cluster is also on the package's row of the expanded
/// panel, the load nowhere else.
fn fitting_summary(
    cpu: &CpuView,
    load: &Line<'_>,
    width: u16,
    theme: &ThemePalette,
) -> Line<'static> {
    let plain = summary_line(cpu, theme);
    let Some(named) = named_summary_line(cpu, theme) else {
        return plain;
    };
    let width = usize::from(width);
    let with_load = |line: &Line<'_>| line.width() + separator(theme).width() + load.width();
    let keeps_load = with_load(&named) <= width || with_load(&plain) > width;
    if keeps_load && named.width() <= width {
        named
    } else {
        plain
    }
}

/// `2.1/2.8 GHz · 3.4/3.9 GHz`: each kind of core's current frequency over
/// its maximum; `–` for a kind whose cores report no current frequency
/// (idle), and only the current one when cpufreq gives no maximum. A kind
/// the cpufreq policy caps reads `2.9/3.0 (3.9) GHz` (D-136): what it runs
/// at over the limit set for it, in the warning color, then what the
/// hardware can do.
fn frequency_spans(groups: &[FrequencyGroup], theme: &ThemePalette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" · ", theme.muted_style()));
        }
        spans.push(gigahertz(&group.current).map_or_else(
            || Span::styled(NOT_TOLD, theme.muted_style()),
            |current| Span::styled(current, theme.cell_style(&group.current)),
        ));
        if let Some((limit, maximum)) = frequency_cap(group) {
            spans.push(Span::styled("/", theme.label_style()));
            spans.push(Span::styled(limit, Style::new().fg(theme.warning)));
            spans.push(Span::styled(format!(" ({maximum})"), theme.label_style()));
        } else {
            let top = gigahertz(&group.maximum).or_else(|| gigahertz(&group.limit));
            if let Some(top) = top {
                spans.push(Span::styled(format!("/{top}"), theme.label_style()));
            }
        }
        spans.push(Span::styled(" GHz", theme.label_style()));
    }
    spans
}

/// The cap a kind of core runs under (D-136): its limit and its maximum in
/// GHz, with as few decimals as tell them apart, while the cpufreq policy
/// holds the cores below what the hardware can do; `None` while nothing
/// caps them or either is not read.
fn frequency_cap(group: &FrequencyGroup) -> Option<(String, String)> {
    let (limit, maximum) = (group.limit.value_f64()?, group.maximum.value_f64()?);
    // cpufreq counts in whole kHz: anything lower than the maximum caps.
    if limit + MEGAHERTZ_PER_KILOHERTZ / 2.0 >= maximum {
        return None;
    }
    (1..=3)
        .map(|decimals| {
            (
                fixed(limit / 1000.0, decimals),
                fixed(maximum / 1000.0, decimals),
            )
        })
        .find(|(limit, maximum)| limit != maximum)
}

/// A frequency cell (MHz) as GHz with one decimal; `None` without a value.
fn gigahertz(cell: &MetricCell) -> Option<String> {
    Some(format!("{:.1}", cell.value_f64()? / 1000.0))
}

/// `load 1.34 1.15 1.05 │ tasks 2/763`; on a line of its own when the
/// panel, narrower than memory (D-40), cannot fit it beside the sensors.
/// Each average is in the level color of that many CPUs busy (D-143): a
/// load of half the CPUs is amber like a half-full utilization bar, one
/// of every CPU red, where tasks begin to wait for a CPU.
fn load_line(cpu: &CpuView, theme: &ThemePalette) -> Line<'static> {
    let count = |cell: &MetricCell| glance(cell, theme.cell_style(cell), theme);
    let mut spans = vec![named("load", theme)];
    for (index, cell) in cpu.load.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(" "));
        }
        spans.extend(glance(cell, theme.load_style(cell, cpu.cores.len()), theme));
    }
    spans.push(separator(theme));
    spans.push(named("tasks", theme));
    spans.extend(count(&cpu.tasks_running));
    spans.push(Span::styled("/", theme.muted_style()));
    spans.extend(count(&cpu.tasks_total));
    Line::from(spans)
}

/// A temperature in its level color (D-104), anything else in its tone.
fn style_of(cell: &MetricCell, theme: &ThemePalette) -> Style {
    if cell.unit == Unit::DegC {
        theme.temperature_style(cell)
    } else {
        theme.cell_style(cell)
    }
}

/// `■ usr 3%  ■ sys 2%  ■ iowait 0%  ■ steal 0%`, each marker in its color.
fn breakdown_line(cpu: &CpuView, theme: &ThemePalette) -> Line<'static> {
    let parts: [(&str, &MetricCell, Color); 4] = [
        ("usr", &cpu.user, theme.success),
        ("sys", &cpu.system, theme.danger),
        ("iowait", &cpu.iowait, theme.warning),
        ("steal", &cpu.steal, theme.text_muted),
    ];
    let mut spans = Vec::new();
    for (label, cell, color) in parts {
        if !spans.is_empty() {
            spans.push(gap(theme));
        }
        spans.push(Span::styled(SWATCH, Style::new().fg(color)));
        spans.push(named(label, theme));
        spans.extend(glance(cell, theme.cell_style(cell), theme));
    }
    Line::from(spans)
}

/// The cells of the cores, in columns read top to bottom.
#[derive(Debug, Clone, Copy)]
struct Grid {
    columns: u16,
    /// Rows for every core, however many there are.
    rows: u16,
}

impl Grid {
    /// `count` cores in `width` columns: about `height` rows, two columns
    /// at least once there are more than four cores.
    fn of(count: usize, width: u16, height: u16) -> Self {
        let wanted = saturate_u16(count.div_ceil(usize::from(height.max(1))));
        let least = if count > 4 { 2 } else { 1 };
        let most = (width / MIN_CORE_CELL).max(1);
        let columns = wanted.max(least).min(most);
        Self {
            columns,
            rows: saturate_u16(count.div_ceil(usize::from(columns))),
        }
    }
}

/// The cores in their grid; where not all fit, the last cell counts the
/// rest.
fn draw_cores(canvas: &mut Canvas<'_>, area: Rect, cores: &[CoreView], theme: &ThemePalette) {
    if cores.is_empty() || area.is_empty() {
        return;
    }
    let grid = Grid::of(cores.len(), area.width, area.height);
    let rows = usize::from(grid.rows.min(area.height));
    let capacity = usize::from(grid.columns) * rows;
    let shown = if cores.len() > capacity {
        capacity - 1
    } else {
        cores.len()
    };
    let width = area.width / grid.columns;
    let cell = |index: usize| Rect {
        x: area.x + saturate_u16(index / rows) * width,
        y: area.y + saturate_u16(index % rows),
        width: width.saturating_sub(1),
        height: 1,
    };
    let facts = fitting_facts(cores, width);
    for (index, core) in cores.iter().take(shown).enumerate() {
        draw_core(canvas, cell(index), core, &facts, theme);
    }
    if shown < cores.len() {
        let text = format!("+{} cores", cores.len() - shown);
        canvas.write(cell(shown), &text, theme.muted_style());
    }
}

/// What a cell with room for it tells of a core beside its share.
struct CoreFact {
    reading: fn(&CoreView) -> &MetricCell,
    text: fn(&MetricCell) -> Option<String>,
    /// Columns of the longest text.
    width: u16,
}

/// The first one goes last where the room gets short.
const CORE_FACTS: [CoreFact; 2] = [
    CoreFact {
        reading: |core| &core.temperature,
        text: |cell| cell.value_f64().map(|_| value_text(cell)),
        width: 5,
    },
    CoreFact {
        reading: |core| &core.frequency,
        text: |cell| gigahertz(cell).map(|frequency| format!("{frequency} GHz")),
        width: 7,
    },
];

/// The facts some of the `cores` report, as many as leave their bars long
/// enough in cells `width` wide.
fn fitting_facts(cores: &[CoreView], width: u16) -> Vec<CoreFact> {
    let mut room = width.saturating_sub(1 + CORE_ID + LEAST_CORE_BAR + 1 + PERCENT_WIDTH);
    let reported = CORE_FACTS
        .into_iter()
        .filter(|fact| cores.iter().any(|core| (fact.reading)(core).is_reported()));
    let fits = |fact: &CoreFact| {
        let has_room = fact.width < room;
        room = room.saturating_sub(1 + fact.width);
        has_room
    };
    reported.take_while(fits).collect()
}

/// `  3 ▆▆▆▆▆▆▆▆  45.3%  62°C 3.4 GHz`.
fn draw_core(
    canvas: &mut Canvas<'_>,
    cell: Rect,
    core: &CoreView,
    facts: &[CoreFact],
    theme: &ThemePalette,
) {
    let facts = facts.iter().map(|fact| {
        let reading = (fact.reading)(core);
        let (text, style) = (fact.text)(reading).map_or_else(
            || (NOT_TOLD.to_owned(), theme.muted_style()),
            |text| (text, style_of(reading, theme)),
        );
        let text = pad_left(&text, usize::from(fact.width));
        Span::styled(format!(" {text}"), style)
    });
    let facts = Line::from_iter(facts);
    let taken = saturate_u16(facts.width()).min(cell.width);
    let meter = Rect {
        width: cell.width - taken,
        ..cell
    };
    let beside = Rect {
        x: meter.right(),
        width: taken,
        ..cell
    };
    canvas.line(beside, &facts);
    let id = truncate_to_width(&clean(&core.core_id), 3);
    let name = Span::styled(format!("{id:>3}"), theme.muted_style());
    let value = value_text(&core.utilization);
    Meter::new(name, &value, share_of(&core.utilization))
        .indent(CORE_ID)
        .value_end(PERCENT_WIDTH)
        .draw(canvas, meter, theme);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;
    use crate::state::UiState;
    use crate::test_fixtures::{self, drawn, text_of, texts_of};
    use dgxtop_core::metric::Scalar;
    use dgxtop_core::view::{CellState, LabeledCell};

    fn megahertz(value: Option<f64>) -> MetricCell {
        value.map_or_else(
            || MetricCell::missing(Unit::MHz, CellState::Unavailable),
            |mhz| MetricCell {
                value: Scalar::real(mhz),
                ..MetricCell::missing(Unit::MHz, CellState::Ok)
            },
        )
    }

    /// A kind of core nothing caps: its limit is its maximum.
    fn group(current: Option<f64>, maximum: Option<f64>) -> FrequencyGroup {
        capped(current, maximum, maximum)
    }

    fn capped(current: Option<f64>, limit: Option<f64>, maximum: Option<f64>) -> FrequencyGroup {
        FrequencyGroup {
            maximum: megahertz(maximum),
            limit: megahertz(limit),
            current: megahertz(current),
            cores: 10,
        }
    }

    fn frequency_text(groups: &[FrequencyGroup]) -> String {
        text_of(&Line::from(frequency_spans(groups, ThemePalette::dark())))
    }

    /// A hybrid CPU shows each kind of core's current over its maximum
    /// frequency; one kind shows one value; an idle kind shows `–`; no
    /// maximum shows only the current frequency.
    #[test]
    fn frequencies_show_current_over_maximum_per_kind_of_core() {
        assert_eq!(
            frequency_text(&[
                group(Some(2100.0), Some(2808.0)),
                group(Some(3400.0), Some(3900.0))
            ]),
            "2.1/2.8 GHz · 3.4/3.9 GHz"
        );
        assert_eq!(
            frequency_text(&[group(Some(3000.0), Some(4500.0))]),
            "3.0/4.5 GHz"
        );
        assert_eq!(frequency_text(&[group(None, Some(3900.0))]), "–/3.9 GHz");
        assert_eq!(frequency_text(&[group(Some(1800.0), None)]), "1.8 GHz");
    }

    /// A kind of core the cpufreq policy caps shows the limit it runs
    /// under, in the warning color, before what the hardware can do
    /// (D-136); a kind nothing caps keeps `current/maximum`. A limit and a
    /// maximum a tenth of a GHz cannot tell apart get the decimals that
    /// do, and a driver that reports no limit changes nothing.
    #[test]
    fn a_capped_kind_shows_its_limit_before_the_hardware_maximum() {
        let theme = ThemePalette::dark();
        let groups = [
            group(Some(2100.0), Some(2808.0)),
            capped(Some(2900.0), Some(3000.0), Some(3900.0)),
        ];
        assert_eq!(frequency_text(&groups), "2.1/2.8 GHz · 2.9/3.0 (3.9) GHz");
        let spans = frequency_spans(&groups, theme);
        let limit = spans.iter().find(|span| span.content == "3.0").unwrap();
        assert_eq!(limit.style.fg, Some(theme.warning));
        assert_eq!(
            frequency_text(&[capped(Some(3800.0), Some(3850.0), Some(3900.0))]),
            "3.8/3.85 (3.90) GHz"
        );
        assert_eq!(
            frequency_text(&[capped(Some(3400.0), None, Some(3900.0))]),
            "3.4/3.9 GHz"
        );
        // Without a maximum the limit is the top the cores can reach.
        assert_eq!(
            frequency_text(&[capped(Some(1800.0), Some(2000.0), None)]),
            "1.8/2.0 GHz"
        );
        assert_eq!(frequency_cap(&group(Some(3400.0), Some(3900.0))), None);
    }

    /// The CPU line writes its temperature in its level color (D-104) and
    /// its package power after `⚡` only while it has a value (D-106); the
    /// platform's power is never taken for the CPU's.
    #[test]
    fn the_summary_colors_the_temperature_and_shows_power_only_when_read() {
        let theme = ThemePalette::dark();
        let mut cpu = test_fixtures::cpu_view();
        let line = summary_line(&cpu, theme);
        let text = text_of(&line);
        assert!(text.starts_with("68°C │ ⚡45.2 W"), "{text}");
        assert_eq!(
            line.spans[0].style.fg,
            Some(test_fixtures::temperature_color(68.0))
        );
        for state in [
            CellState::Unavailable,
            CellState::ReadFailed,
            CellState::Stale,
        ] {
            cpu.package_power[0].cell = MetricCell::missing(Unit::Watts, state);
            let text = text_of(&summary_line(&cpu, theme));
            assert!(
                !text.contains('⚡') && !text.contains(" W"),
                "{state:?}: {text}"
            );
        }
        cpu.package_power.clear();
        let text = text_of(&summary_line(&cpu, theme));
        assert!(
            !text.contains("61.5"),
            "the platform's, not the CPU's: {text}"
        );
    }

    /// Without cpufreq the summary has no frequency part and no dangling
    /// separator.
    #[test]
    fn the_summary_omits_a_missing_frequency() {
        let mut cpu = test_fixtures::cpu_view();
        let text = |cpu: &CpuView| text_of(&summary_line(cpu, ThemePalette::dark()));
        assert!(text(&cpu).ends_with("│ 3.0/3.9 GHz"), "{}", text(&cpu));
        cpu.frequencies.clear();
        let without = text(&cpu);
        assert!(
            !without.contains("GHz") && !without.ends_with("│ "),
            "{without}"
        );
    }

    /// The title names the CPU (an arm64 CPU by its kinds of cores) and
    /// keeps a shorter form of its keys where the full one no longer fits
    /// beside the name.
    #[test]
    fn the_title_names_the_cpu_and_keeps_its_keys() {
        let mut model = test_fixtures::view_model(dgxtop_core::commands::ViewKind::Overview, 1);
        let mut cpu = test_fixtures::cpu_view();
        cpu.model = Some("10× Cortex-A725 + 10× Cortex-X925".to_owned());
        model.modules.cpu = Some(std::sync::Arc::new(cpu));
        let title_row = |width: u16| drawn(&model, &UiState::default(), (width, 10), draw).row(0);
        let wide = title_row(80);
        assert!(
            wide.contains(" CPU ▸ 10× Cortex-A725 + 10× Cortex-X925 "),
            "{wide}"
        );
        assert!(wide.contains(" c/click cores ╮"), "{wide}");
        // The overview's CPU panel on a 136-column terminal (D-40).
        let narrow = title_row(57);
        assert!(
            narrow.contains(" CPU ▸ 10× Cortex-A725 + 10× Cortex-X925 "),
            "{narrow}"
        );
        assert!(narrow.contains(" c cores ╮"), "{narrow}");
    }

    /// Collapsed, the utilization chart takes the rows a taller panel has
    /// beyond its own, so no blank rows stay under the breakdown (D-70).
    #[test]
    fn the_collapsed_chart_fills_a_taller_panel() {
        let model = test_fixtures::view_model(dgxtop_core::commands::ViewKind::Overview, 1);
        let ui = UiState::default();
        let own = rows(
            &Show {
                model: &model,
                ui: &ui,
                theme: ThemePalette::dark(),
            },
            80,
        );
        for height in [own, own + 4] {
            let screen = drawn(&model, &ui, (80, height), draw);
            let breakdown = screen.row_of("usr");
            assert_eq!(breakdown, Some(height - 2), "above the bottom border");
        }
    }

    /// Open, the panel has no blank row either: however many rows the cores
    /// fill, the last of them stands on the lower border.
    #[test]
    fn the_open_panel_leaves_no_row_blank() {
        let mut model = test_fixtures::view_model(dgxtop_core::commands::ViewKind::Overview, 1);
        let mut cpu = test_fixtures::cpu_view();
        let core = cpu.cores[0].clone();
        cpu.cores = (0..32)
            .map(|id: usize| CoreView {
                core_id: id.to_string(),
                ..core.clone()
            })
            .collect();
        model.modules.cpu = Some(std::sync::Arc::new(cpu));
        let ui = UiState {
            cpu_open: true,
            ..UiState::default()
        };
        for height in 14..40 {
            let screen = drawn(&model, &ui, (57, height), draw);
            let last = screen.row(height - 2);
            assert!(
                last.contains('▆') || last.contains("cores"),
                "{height}: {}",
                screen.text()
            );
        }
    }

    /// The CPU's stall pressure follows the breakdown on its line where
    /// both fit, else on the next one (D-135); it has no `full`. A kernel
    /// without PSI keeps the lines it had.
    #[test]
    fn the_cpu_pressure_follows_the_breakdown() {
        let theme = ThemePalette::dark();
        let texts = |cpu: &CpuView, width: u16| texts_of(&text_lines(cpu, width, theme));
        let mut cpu = test_fixtures::cpu_view();
        let without = texts(&cpu, 200);
        cpu.pressure = Some(test_fixtures::pressure_view([1.5, 0.7, 0.2], None));
        let wide = texts(&cpu, 200);
        assert_eq!(wide.len(), without.len());
        assert!(
            wide[1].ends_with("│ pressure some 1.5% 0.7% 0.2%  (10s 1m 5m)"),
            "{wide:?}"
        );
        assert!(wide[1].starts_with("■ usr"), "{wide:?}");
        let narrow = texts(&cpu, 60);
        assert_eq!(narrow[2], "pressure some 1.5% 0.7% 0.2%  (10s 1m 5m)");
        assert!(!narrow[1].contains("pressure"), "{narrow:?}");
        assert!(narrow.iter().all(|line| !line.contains("full")));
    }

    fn cores(count: usize) -> Vec<CoreView> {
        let core = |id: usize| CoreView {
            core_id: id.to_string(),
            utilization: test_fixtures::ok(45.3, Unit::Percent),
            frequency: megahertz(Some(3400.0)),
            temperature: test_fixtures::ok(62.0, Unit::DegC),
        };
        (0..count).map(core).collect()
    }

    fn drawn_cores(cores: &[CoreView], (width, height): (u16, u16)) -> Vec<String> {
        let area = Rect::new(0, 0, width, height);
        let theme = ThemePalette::dark();
        let screen = at_rest(area, |canvas| draw_cores(canvas, area, cores, theme));
        (0..height).map(|row| screen.row(row)).collect()
    }

    /// Every core has a cell of its own; in columns too few for them the
    /// last cell counts the rest.
    #[test]
    fn the_cores_fill_a_grid_and_the_last_cell_counts_the_rest() {
        let cores = cores(12);
        assert_eq!(
            drawn_cores(&cores, (48, 4))[0],
            "  0 ▆▆▆▆▆ 45.3%   4 ▆▆▆▆▆ 45.3%   8 ▆▆▆▆▆ 45.3% "
        );
        let few = drawn_cores(&cores, (34, 4));
        assert_eq!(few[3], "  3 ▆▆▆▆▆▆ 45.3% +5 cores         ");
        let one_column = drawn_cores(&cores, (20, 3));
        assert!(one_column[0].starts_with("  0 ▆"));
        assert!(one_column[2].starts_with("+10 cores"));
    }

    /// A cell tells as much more of its core as leaves the bar long enough,
    /// and only what some of the cores report (D-166).
    #[test]
    fn a_wide_cell_tells_the_heat_and_the_clock_of_its_core() {
        let mut two = cores(2);
        for (width, told) in [
            (24, "  1 ▆▆▆▆▆▆▆▆▆▆▆▆▆ 45.3% "),
            (27, "  1 ▆▆▆▆▆▆▆▆▆▆ 45.3%  62°C "),
            (34, "  1 ▆▆▆▆▆▆▆▆▆ 45.3%  62°C 3.4 GHz "),
        ] {
            assert_eq!(drawn_cores(&two, (width, 2))[1], told);
        }
        // An arm64 CPU tells no heat of a core, and no clock of an idle one.
        for core in &mut two {
            core.temperature = MetricCell::missing(Unit::DegC, CellState::Unavailable);
        }
        two[1].frequency = megahertz(None);
        let rows = drawn_cores(&two, (27, 2));
        assert_eq!(rows[0], "  0 ▆▆▆▆▆▆▆▆ 45.3% 3.4 GHz ");
        assert_eq!(rows[1], "  1 ▆▆▆▆▆▆▆▆ 45.3%       – ");
    }

    /// What the first line tells is not told again, and what is not read
    /// has no place (D-166).
    #[test]
    fn the_open_panel_tells_the_sensors_the_first_line_leaves_out() {
        let mut cpu = test_fixtures::cpu_view();
        let told = |cpu: &CpuView, width| texts_of(&sensor_lines(cpu, width, ThemePalette::dark()));
        assert_eq!(told(&cpu, 80), ["soc 42°C  platform 61.5 W"]);
        let cluster = |name: &str, celsius| LabeledCell {
            label: format!("cluster {name}"),
            cell: test_fixtures::ok(celsius, Unit::DegC),
        };
        cpu.power.clear();
        cpu.package_temperatures
            .extend([cluster("0e", 42.0), cluster("0p", 45.0)]);
        assert_eq!(told(&cpu, 80), ["cluster 0e 42°C  0p 45°C  soc 42°C"]);
        assert_eq!(told(&cpu, 24), ["cluster 0e 42°C  0p 45°C", "soc 42°C"]);
        cpu.package_temperatures.truncate(1);
        cpu.soc_temperatures[0].cell = MetricCell::missing(Unit::DegC, CellState::PermissionDenied);
        assert_eq!(told(&cpu, 80), [""; 0]);
    }

    /// While no task waited for a CPU, every average reads `0.0%` and the
    /// pressure is left out (D-143): the lines are those of a kernel
    /// without PSI.
    #[test]
    fn a_cpu_pressure_of_nothing_is_left_out() {
        let theme = ThemePalette::dark();
        let texts = |cpu: &CpuView| texts_of(&text_lines(cpu, 200, theme));
        let mut cpu = test_fixtures::cpu_view();
        let without = texts(&cpu);
        cpu.pressure = Some(test_fixtures::pressure_view([0.0, 0.0, 0.04], None));
        assert_eq!(texts(&cpu), without);
        cpu.pressure = Some(test_fixtures::pressure_view([0.0, 0.0, 0.05], None));
        assert!(texts(&cpu)[1].contains("pressure some 0.0% 0.0% 0.1%"));
    }

    /// Each load average is written in the level color of that many CPUs
    /// busy (D-143): of eight CPUs a load of four is the amber of a
    /// half-full bar, one of eight and more red. Without a count of the
    /// CPUs, or where it is not read, it keeps its tone.
    #[test]
    fn the_load_takes_the_level_color_of_that_many_cpus_busy() {
        let theme = ThemePalette::dark();
        let load = |value: f64| test_fixtures::ok(value, Unit::Count);
        let colors = |cpu: &CpuView| -> Vec<Option<Color>> {
            let line = load_line(cpu, theme);
            // `load `, then each average with a space between.
            [1, 3, 5]
                .into_iter()
                .map(|index| line.spans[index].style.fg)
                .collect()
        };
        let mut cpu = test_fixtures::cpu_view();
        assert_eq!(cpu.cores.len(), 8);
        cpu.load = [load(1.0), load(4.0), load(8.0)];
        assert_eq!(
            colors(&cpu),
            vec![
                Some(theme.level_color(0.125)),
                Some(theme.warning),
                Some(theme.danger),
            ]
        );
        cpu.load[0] = load(40.0);
        assert_eq!(colors(&cpu)[0], Some(theme.danger), "more tasks than CPUs");
        cpu.load[1] = MetricCell::missing(Unit::Count, CellState::ReadFailed);
        assert_eq!(
            colors(&cpu)[1],
            theme.cell_style(&cpu.load[1]).fg,
            "a load that is not read keeps its tone"
        );
        cpu.cores.clear();
        assert_eq!(colors(&cpu)[2], Some(theme.text), "no CPUs counted");
    }

    /// Where the package's temperature is its hottest cluster's, the CPU
    /// line names that cluster after it (D-137), muted, unless that would
    /// push the load off the line or the line past the panel; a package a
    /// sensor reports itself, or the `SoC`'s temperature in its place, names
    /// none.
    #[test]
    fn the_cpu_line_names_the_hottest_cluster_where_it_fits() {
        let theme = ThemePalette::dark();
        let first = |cpu: &CpuView, width: u16| text_of(&text_lines(cpu, width, theme)[0]);
        let mut cpu = test_fixtures::cpu_view();
        cpu.package_power.clear();
        let plain = first(&cpu, 200);
        assert!(plain.starts_with("68°C │ "), "{plain}");
        cpu.hottest_cluster = Some("cluster 0p".to_owned());
        let named = first(&cpu, 200);
        assert!(named.starts_with("68°C cluster 0p │ "), "{named}");
        assert!(named.contains("load "), "{named}");
        let line = named_summary_line(&cpu, theme).unwrap();
        assert_eq!(line.spans[1].content, " cluster 0p");
        assert_eq!(line.spans[1].style, theme.muted_style());
        // A width that holds the load only without the cluster keeps the
        // load on the line.
        let joined = u16::try_from(plain.chars().count()).unwrap();
        let tight = first(&cpu, joined);
        assert!(
            tight.starts_with("68°C │ ") && tight.contains("load "),
            "{tight}"
        );
        // Too narrow for the load either way: the cluster is named while
        // the line itself fits.
        let narrow = first(&cpu, 34);
        assert!(narrow.starts_with("68°C cluster 0p │ "), "{narrow}");
        assert!(!narrow.contains("load "), "{narrow}");
        // The SoC's temperature standing in for a missing package names none.
        cpu.package_temperatures.clear();
        assert!(!first(&cpu, 200).contains("cluster"));
    }
}
