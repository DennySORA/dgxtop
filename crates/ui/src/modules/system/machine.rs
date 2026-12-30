//! The Machine page (D-187): what only a look inside the machine tells. At
//! the left its charts over the time chosen: who holds the RAM and how long
//! tasks waited for it, how warm each part is, how fast each fan turns, how
//! busy each drive is; at the right in words what these parts are and what
//! the kernel does with them.
//! What another page shows is not here: neither what went wrong nor how a
//! GPU does, nor the links and the load of the Overview.

use dgxtop_core::entity::attributes;
use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{
    CellState, DriveView, FanView, HistoryChartKind, HistoryChartView, HistoryView, MemoryHolder,
    MetricCell, SYSTEM_MOST_COLUMNS, SystemView, TimeAxis, system_plot_columns,
};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

use super::facts::{Fact, Facts};
use super::flow::{Part, draw_panes};
use super::strips::{Group, Heads, Scale, Stack, Strip, chart_of, part_name};
use super::time_row;
use crate::color::Rgb;
use crate::format::{clean, display_width, format_duration_ms, format_value, value_text};
use crate::modules::Show;
use crate::modules::entries::{dotted, part_of, reading, reading_in, words};
use crate::modules::figures::{NOT_READ, swatch};
use crate::modules::history::axis::{Tick, clock_ticks};
use crate::scene::{Canvas, Curve};
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{BlockRow, Chart, RowCursor, Tail, draw_empty_panel};

/// The machine's own fans are drawn against so many turns at least, so one
/// that idles does not look like one at its limit.
const FAN_SCALE_RPM: f64 = 2_000.0;
/// Seldom more than this many tasks wait for a drive.
const MANY_BLOCKED: f64 = 20.0;
/// The top of a stall pressure's chart at least (D-135): its peak, but a
/// stall of a hundredth of a percent must not fill its rows.
const LEAST_PRESSURE_SCALE: f64 = 1.0;

/// Draws the page into `area`; what there is to say of its other pages.
pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) -> Vec<Tail> {
    let theme = show.theme;
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        time_row::draw(canvas, row, None, show);
    }
    let Some(body) = rows.rest() else {
        return Vec::new();
    };
    let Some(system) = show.model.modules.system.as_deref() else {
        draw_empty_panel(canvas, body, "Machine", NOT_READ, theme);
        return Vec::new();
    };
    let machine = Machine {
        system,
        history: show.model.modules.history.as_deref(),
        theme,
    };
    let kernel = show.model.header.kernel.as_deref();
    let facts = machine.facts(kernel).into_iter().map(Part::Facts);
    let panes = (machine.groups(), facts.collect());
    let drawn = Drawn::of(machine.history.map(|history| &history.axis), area.width);
    draw_panes(canvas, body, panes, &drawn.as_ref(), show)
}

/// What the plots of a page show, and what its columns are called.
pub(super) struct Drawn {
    ticks: Vec<Tick>,
    now: &'static str,
}

impl Drawn {
    pub(super) fn of(axis: Option<&TimeAxis>, columns: u16) -> Self {
        let plot = system_plot_columns(columns);
        Self {
            ticks: axis.map_or_default(|axis| clock_ticks(axis, plot)),
            now: if axis.is_some_and(TimeAxis::is_earlier) {
                "last"
            } else {
                "now"
            },
        }
    }

    pub(super) const fn as_ref(&self) -> Heads<'_> {
        Heads {
            now: self.now,
            ticks: self.ticks.as_slice(),
            ..Heads::of_the_system()
        }
    }
}

/// The machine as it is read now, and what is recorded of it.
struct Machine<'a> {
    system: &'a SystemView,
    history: Option<&'a HistoryView>,
    theme: &'static ThemePalette,
}

impl Machine<'_> {
    /// What is recorded of `subject`, over the time shown.
    fn recorded(&self, kind: HistoryChartKind, subject: &str) -> Option<&HistoryChartView> {
        let mut charts = self.history?.charts.iter();
        charts.find(|chart| chart.kind == kind && chart.subject == subject)
    }

    fn is_earlier(&self) -> bool {
        self.history
            .is_some_and(|history| history.axis.is_earlier())
    }

    /// What a row says now: the reading, or of a time that is over the last
    /// value it had.
    fn told(
        &self,
        cell: &MetricCell,
        recorded: Option<&HistoryChartView>,
    ) -> (String, Option<f64>) {
        if !self.is_earlier() {
            return (value_text(cell), cell.value_f64());
        }
        let last = recorded.and_then(|chart| chart.means.iter().rev().copied().flatten().next());
        let text = last.map_or_else(String::new, |last| format_value(last, cell.unit));
        (text, last)
    }

    fn groups(&self) -> Vec<Group> {
        let groups = [
            self.memory_charts(),
            self.temperatures(),
            self.fans(),
            self.drives_busy(),
        ];
        groups.into_iter().flatten().collect()
    }

    /// Who holds the RAM, and under that how long tasks waited for it
    /// (D-191): full is not yet too full.
    fn memory_charts(&self) -> Option<Group> {
        let title = ("Memory", Subject::Memory);
        let total = self.system.memory_total.value_f64();
        let total = total.filter(|total| *total > 0.0);
        let waits = self.waits_for_memory();
        let group = match total.and_then(|total| self.memory_held(total)) {
            Some(held) => Group::stacked(title, held, waits),
            None => Group::of(title, waits)?,
        };
        Some(Group {
            fact: total.map_or_default(|total| self.memory_in_use(total)),
            ..group
        })
    }

    /// `31.0 GiB of 62.6 GiB in use`: the figure that every other view has
    /// (D-191). The holders are counted apart and do not add up to it.
    fn memory_in_use(&self, total: f64) -> Vec<Span<'static>> {
        let recorded = self.recorded(HistoryChartKind::MemoryUsed, "");
        let (used, Some(bytes)) = self.told(&self.system.memory_used, recorded) else {
            return Vec::new();
        };
        let style = Scale::of_limit(total, total).style(bytes, self.theme);
        let whole = format!(" of {} in use", format_value(total, Unit::Bytes));
        vec![Span::styled(used, style), self.theme.aside(whole)]
    }

    /// The share of the time that some tasks waited for memory, and that all
    /// of them did at once (D-135).
    fn waits_for_memory(&self) -> Vec<Strip> {
        use HistoryChartKind as Kind;
        let Some(pressure) = &self.system.memory_pressure else {
            return Vec::new();
        };
        let waits = [
            (
                "some tasks wait",
                Kind::MemoryPressureSome,
                Some(&pressure.some),
            ),
            (
                "all tasks wait",
                Kind::MemoryPressureFull,
                pressure.full.as_ref(),
            ),
        ];
        let strips = waits.into_iter().filter_map(|(name, kind, averages)| {
            let [now, ..] = averages?;
            let recorded = self.recorded(kind, "");
            let peak = recorded.and_then(|chart| chart.peak).unwrap_or(0.0);
            let scale = Scale {
                top: Some(peak.max(LEAST_PRESSURE_SCALE)),
                ..Scale::PRESSURE
            };
            let style = self.theme.subject_style(Subject::Memory);
            Some(Strip {
                name: vec![Span::styled(name, style)],
                ..self.strip(name.to_owned(), now, recorded, scale)
            })
        });
        strips.collect()
    }

    /// One chart of all of the RAM, `total` bytes, in the order of its
    /// legend, what is free on top.
    fn memory_held(&self, total: f64) -> Option<Stack> {
        let theme = self.theme;
        let parts = &self.system.memory_parts;
        if parts.is_empty() {
            return None;
        }
        let recorded = |holder| self.recorded(HistoryChartKind::MemoryHeld(holder), "");
        let color = |holder| match holder {
            MemoryHolder::Free => theme.text_muted,
            holder => theme.memory_holder_color(holder),
        };
        let legend = parts.iter().rev().map(|part| {
            let color = color(part.holder);
            let recorded = recorded(part.holder);
            let bytes = if self.is_earlier() {
                recorded.and_then(|chart| chart.means.iter().rev().copied().flatten().next())
            } else {
                Some(part.bytes.to_f64_lossy())
            };
            let peak = recorded.and_then(|chart| chart.peak);
            let size = |bytes: Option<f64>| {
                bytes.map_or_else(String::new, |bytes| format_value(bytes, Unit::Bytes))
            };
            let name = Span::styled(self.holder(part.holder), Style::new().fg(color));
            // The chart leaves blank what is free.
            let mark = if part.holder == MemoryHolder::Free {
                Span::styled("□ ", name.style)
            } else {
                swatch(color)
            };
            Strip {
                name: vec![mark, name],
                now: theme.value(size(bytes)),
                most: Span::styled(
                    size(peak.into_iter().chain(bytes).reduce(f64::max)),
                    theme.label_style(),
                ),
                ..Strip::default()
            }
        });
        let legend = legend.collect();
        let held = parts
            .iter()
            .filter(|part| part.holder != MemoryHolder::Free);
        let held: Vec<(&HistoryChartView, MemoryHolder)> = held
            .filter_map(|part| Some((recorded(part.holder)?, part.holder)))
            .collect();
        let chart = held.last().and_then(|(top, holder)| {
            let axis = &self.history?.axis;
            let whole = (0..top.means.len()).map(|bar| {
                let bars = held
                    .iter()
                    .map(|(chart, _)| chart.means.get(bar).copied().flatten());
                bars.sum::<Option<f64>>()
            });
            let whole: Vec<Option<f64>> = whole.collect();
            // What programs share is as thin as a line there, and would come
            // and go: it counts to the cache above it, as the kernel has it.
            let below = held.iter().filter(|(_, holder)| {
                !matches!(holder, MemoryHolder::Shared | MemoryHolder::Cache)
            });
            let parts = below.map(|(chart, holder)| {
                let curve = Curve::of(chart.means.iter().copied());
                (curve, Rgb::from(color(*holder)))
            });
            let chart = Chart::of_bars(&whole, axis.came_ns, Rgb::from(color(*holder)))
                .parts(parts.collect())
                .max(Some(total))
                .mark_gaps("┈", theme.border);
            Some(chart)
        });
        let chart = chart.unwrap_or_else(|| Chart::of_bars(&[], None, Rgb::default()));
        Some(Stack { chart, legend })
    }

    const fn holder(&self, holder: MemoryHolder) -> &'static str {
        match holder {
            MemoryHolder::Programs => "programs",
            MemoryHolder::Devices if self.system.unified_memory => "GPU",
            MemoryHolder::Devices => "drivers",
            MemoryHolder::Shared => "shared",
            MemoryHolder::Kernel => "kernel",
            MemoryHolder::Cache => "cache",
            MemoryHolder::Free => "free",
        }
    }

    /// A row of `cell`, colored by its level where `scale` knows of one,
    /// else by the part it is of.
    fn strip(
        &self,
        name: String,
        cell: &MetricCell,
        recorded: Option<&HistoryChartView>,
        scale: Scale,
    ) -> Strip {
        let theme = self.theme;
        let style = |value: Option<f64>| {
            value.map_or_else(|| theme.muted_style(), |value| scale.style(value, theme))
        };
        let (now, value) = self.told(cell, recorded);
        let peak = recorded.and_then(|chart| chart.peak);
        // A bar is the mean of its time, what it is now can be above them.
        let peak = peak.into_iter().chain(value).reduce(f64::max);
        let written = |value: Option<f64>| {
            value.map_or_else(String::new, |value| format_value(value, cell.unit))
        };
        let mean = recorded.and_then(|chart| chart.mean);
        let mean = mean.map(|mean| {
            let whole = format!("avg {}", written(Some(mean)));
            let is_wide = display_width(&whole) > usize::from(SYSTEM_MOST_COLUMNS);
            // Its unit stands right above it.
            if is_wide {
                format!("avg {mean:.0}")
            } else {
                whole
            }
        });
        let ramp = scale.ramp(theme.part_color(&name), theme);
        let chart = recorded.zip(self.history);
        let chart = chart
            .map(|(recorded, history)| chart_of(recorded, &history.axis, ramp, scale.top, theme));
        Strip {
            name: part_name(name, theme),
            now: Span::styled(now, style(value)),
            most: Span::styled(written(peak), style(peak)),
            mean: mean.map(|mean| Span::styled(mean, theme.muted_style())),
            chart,
            ..Strip::default()
        }
    }

    fn temperatures(&self) -> Option<Group> {
        let parts = &self.system.temperatures;
        let strips = parts.iter().map(|part| {
            let recorded = self.recorded(HistoryChartKind::PartTemperature, &part.label);
            self.strip(clean(&part.label), &part.cell, recorded, Scale::TEMPERATURE)
        });
        let cells = parts.iter().map(|part| (part.label.as_str(), &part.cell));
        self.group(("Temperature", Subject::Board), strips.collect(), {
            self.highest("hottest", cells, Scale::TEMPERATURE)
        })
    }

    /// Each fan with its blades turning as fast as the real ones do.
    fn fans(&self) -> Option<Group> {
        // A connector without a fan on it has no turns to tell of.
        let is_known = |fan: &&FanView| fan.rpm.value.is_some();
        let fans: Vec<&FanView> = self.system.fans.iter().filter(is_known).collect();
        let turning = fans.iter().map(|fan| fan.rpm.value_f64());
        let scale = Scale {
            top: Some(turning.flatten().fold(FAN_SCALE_RPM, f64::max)),
            ..Scale::default()
        };
        let strips = fans.iter().map(|fan| {
            let recorded = self.recorded(HistoryChartKind::FanSpeed, &fan.label);
            Strip {
                turns: fan.rpm.value_f64(),
                ..self.strip(clean(&fan.label), &fan.rpm, recorded, scale)
            }
        });
        let cells = fans.iter().map(|fan| (fan.label.as_str(), &fan.rpm));
        self.group(("Fans", Subject::Cooling), strips.collect(), {
            self.highest("fastest", cells, Scale::default())
        })
    }

    fn drives_busy(&self) -> Option<Group> {
        let drives = self.system.drives.iter();
        let drives: Vec<&DriveView> = drives.filter(|drive| drive.busy.is_reported()).collect();
        let strips = drives.iter().map(|drive| {
            let recorded = self.recorded(HistoryChartKind::DriveBusy, &drive.name);
            self.strip(clean(&drive.name), &drive.busy, recorded, Scale::PERCENT)
        });
        let cells = drives
            .iter()
            .map(|drive| (drive.name.as_str(), &drive.busy));
        self.group(("Drives busy", Subject::Drive), strips.collect(), {
            self.highest("busiest", cells, Scale::PERCENT)
        })
    }

    fn group(
        &self,
        (title, subject): (&'static str, Subject),
        strips: Vec<Strip>,
        fact: Vec<Span<'static>>,
    ) -> Option<Group> {
        let fact = if self.is_earlier() { Vec::new() } else { fact };
        Group::of((title, subject), strips).map(|group| Group { fact, ..group })
    }

    /// `hottest chipset 48°C`: which of several has the most of it now, where
    /// there are several.
    fn highest<'c>(
        &self,
        word: &'static str,
        cells: impl Iterator<Item = (&'c str, &'c MetricCell)>,
        scale: Scale,
    ) -> Vec<Span<'static>> {
        let theme = self.theme;
        let told: Vec<(&str, f64, &MetricCell)> = cells
            .filter_map(|(name, cell)| Some((name, cell.value_f64()?, cell)))
            .collect();
        let highest = told.iter().max_by(|left, right| left.1.total_cmp(&right.1));
        let Some((name, value, cell)) =
            highest.filter(|(_, value, _)| told.len() > 1 && *value > 0.0)
        else {
            return Vec::new();
        };
        vec![
            theme.aside(format!("{word} ")),
            Span::styled(clean(name), Style::new().fg(theme.part_color(name))),
            Span::styled(format!(" {}", value_text(cell)), scale.style(*value, theme)),
        ]
    }

    fn facts(&self, kernel: Option<&str>) -> Vec<Facts> {
        let theme = self.theme;
        let drives = self.system.drives.iter();
        let drives = drives.flat_map(|drive| self.drive(drive));
        let product = self.attribute(attributes::PRODUCT);
        let product = product.map(|name| Span::styled(name, theme.text_style()));
        let panels = [
            Facts::of(("Memory in detail", Subject::Memory), self.memory(), theme),
            Facts::of(("Drives", Subject::Drive), drives, theme),
            Facts::of(("Kernel", Subject::Kernel), self.kernel(), theme),
            Facts::of(("Machine", Subject::Board), self.machine(kernel), theme)
                .map(|panel| panel.noted(product, theme)),
        ];
        panels.into_iter().flatten().collect()
    }

    fn attribute(&self, name: &str) -> Option<String> {
        let mut attributes = self.system.attributes.iter();
        let (_, value) = attributes.find(|(key, _)| key == name)?;
        Some(clean(value))
    }

    /// What the kernel does all the time, the connections it holds, and what
    /// slows the CPUs down.
    fn kernel(&self) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let (kernel, connections) = (&self.system.kernel, &self.system.connections);
        let waiting = kernel
            .tasks_blocked
            .value_f64()
            .filter(|count| *count > 0.0);
        let waiting = waiting.map(|count| theme.level_color(0.5 + count / MANY_BLOCKED / 2.0));
        let waiting = waiting.map_or_else(|| theme.text_style(), |color| Style::new().fg(color));
        let again = &connections.tcp_retransmits;
        let color = if again.value_f64().is_some_and(|rate| rate >= 1.0) {
            theme.warning
        } else {
            theme.text
        };
        let mut rows = vec![
            reading_in("tasks blocked", &kernel.tasks_blocked, waiting, theme),
            counted("tasks started", &kernel.tasks_started, theme),
            counted("interrupts", &kernel.interrupts, theme),
            counted("switches", &kernel.context_switches, theme),
            reading("TCP", &connections.tcp, theme),
            reading_in("sent again", again, Style::new().fg(color), theme),
            reading("sockets", &connections.sockets, theme),
        ];
        let is_only = kernel.throttle_time.len() == 1;
        rows.extend(kernel.throttle_time.iter().map(|package| {
            let time = package.cell.value_f64()?;
            let key = if is_only {
                "heat slowed".to_owned()
            } else {
                format!("heat slowed {}", clean(&package.label))
            };
            let value = if time > 0.0 {
                let time = format_duration_ms(time);
                let time = Span::styled(time, Style::new().fg(theme.warning));
                vec![time, theme.aside(" since boot")]
            } else {
                vec![Span::styled("never", Style::new().fg(theme.success))]
            };
            Some(BlockRow::new(key, value))
        }));
        rows.push(reading("held back", &kernel.cpus_held_back, theme));
        rows
    }

    /// What the kernel counts of the RAM beside who holds it.
    fn memory(&self) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let memory = &self.system.memory;
        vec![
            part_of("committed", &memory.committed, &memory.commit_limit, theme),
            reading("huge pages", &memory.huge_pages, theme),
            reading("major faults", &memory.major_faults, theme),
            reading("dirty", &memory.dirty, theme),
            reading("writeback", &memory.writeback, theme),
        ]
    }

    /// What a drive is, then what it does now.
    fn drive(&self, drive: &DriveView) -> [Option<Fact>; 2] {
        let theme = self.theme;
        let name = Span::styled(clean(&drive.name), theme.subject_style(Subject::Drive));
        let what = [&drive.model, &drive.link].into_iter().flatten();
        let what = dotted(what.map(|part| theme.value(clean(part))), theme);
        let rate = |mark: &str, cell: &MetricCell, color| {
            let text = cell.value.map(|_| format!("{mark} {}", value_text(cell)));
            text.map(|text| Span::styled(text, Style::new().fg(color)))
        };
        let wait = drive.await_ms.value;
        let wait = wait.map(|_| theme.value(format!("wait {}", value_text(&drive.await_ms))));
        let does = [
            rate("r", &drive.read_bps, theme.success),
            rate("w", &drive.write_bps, theme.accent),
            wait,
        ];
        let does = dotted(does.into_iter().flatten(), theme);
        [
            Some(Fact::new(name, what)),
            (!does.is_empty()).then(|| Fact::new("", does)),
        ]
    }

    /// What the machine is and what it runs.
    fn machine(&self, kernel: Option<&str>) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let told = |key: &'static str, name| Some(words(key, self.attribute(name)?, theme));
        let clocks = [attributes::CPU_GOVERNOR, attributes::CPU_FREQUENCY_DRIVER];
        let clocks = clocks.into_iter().filter_map(|name| self.attribute(name));
        let clocks = dotted(clocks.map(|part| theme.value(part)), theme);
        let restart = self.attribute(attributes::RESTART_REQUIRED).map(|_| {
            let asked = Style::new().fg(theme.warning);
            let asked = Span::styled("an update asks for one", asked);
            BlockRow::new("restart", vec![asked])
        });
        vec![
            told("CPU", attributes::CPU_MODEL),
            told("firmware", attributes::FIRMWARE),
            told("system", attributes::OPERATING_SYSTEM),
            told("DGX", attributes::DGX_RELEASE),
            kernel.map(|kernel| words("Linux", clean(kernel), theme)),
            (!clocks.is_empty()).then(|| BlockRow::new("clocks", clocks)),
            restart,
        ]
    }
}

/// A rate that every kernel has. It is read where somebody looks at it, so
/// its row stands there from the start and waits for the second reading.
fn counted(key: &'static str, rate: &MetricCell, theme: &ThemePalette) -> Option<BlockRow> {
    let is_awaited = rate.state == CellState::Unavailable;
    let awaited = || BlockRow::new(key, vec![Span::styled("–", theme.muted_style())]);
    reading(key, rate, theme).or_else(|| is_awaited.then(awaited))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::view::LabeledCell;

    use super::*;
    use crate::scene::Hit;
    use crate::stage::Screen;
    use crate::test_fixtures::{
        NOTHING_YET, drawn, every_page, is_shade, ok, on, system_history, system_view,
        temperature_color,
    };
    use crate::views::Tab;

    const PANE: (u16, u16) = (136, 38);
    const WIDE: (u16, u16) = (213, 41);
    const SMALL: (u16, u16) = (88, 28);

    fn screen_of((system, history): (SystemView, HistoryView), size: (u16, u16)) -> Screen {
        let (mut model, ui) = on(Tab::System);
        model.modules.system = Some(Arc::new(system));
        model.modules.history = Some(Arc::new(history));
        drawn(&model, &ui, size, crate::modules::system::draw)
    }

    fn screen(system: SystemView, size: (u16, u16)) -> Screen {
        screen_of((system, system_history()), size)
    }

    /// What is recorded, of a time that is over.
    fn earlier() -> HistoryView {
        let mut history = system_history();
        history.axis.came_ns = None;
        history.axis.recorded.1 += 7_200;
        history
    }

    /// The chart shows who holds the RAM in the colors of the names beside
    /// it. A GPU without a memory of its own is named as the holder it is.
    #[test]
    fn the_ram_is_drawn_by_who_holds_it() {
        let theme = ThemePalette::dark();
        let shown = screen(system_view(), PANE);
        for (holder, name, size) in [
            (MemoryHolder::Programs, "■ programs", "4.0 GiB"),
            (MemoryHolder::Devices, "■ GPU", "90.0 GiB"),
            (MemoryHolder::Shared, "■ shared", "1.0 GiB"),
            (MemoryHolder::Kernel, "■ kernel", "1.0 GiB"),
            (MemoryHolder::Cache, "■ cache", "28.0 GiB"),
            (MemoryHolder::Free, "□ free", "4.0 GiB"),
        ] {
            let place = shown.place_of(name).unwrap();
            assert!(shown.row(place.1).contains(size), "{}", shown.text());
            if holder != MemoryHolder::Free {
                let color = theme.memory_holder_color(holder);
                assert_eq!(shown[place].fg, color, "{name}");
            }
        }
        // 90 of 128 GiB: most of the last column of the plot is the GPU's.
        let (top, foot) = (
            shown.place_of("□ free").unwrap().1,
            shown.place_of("■ kernel").unwrap().1,
        );
        let end = 2 + system_plot_columns(PANE.0) + 28;
        let of = |holder| {
            let color = theme.memory_holder_color(holder);
            let is_drawn = |y: &u16| shown[(end, *y)].fg == color || shown[(end, *y)].bg == color;
            (top..=foot).filter(is_drawn).count()
        };
        assert!(of(MemoryHolder::Devices) >= 3, "{}", shown.text());
        assert!(of(MemoryHolder::Cache) >= 1, "{}", shown.text());

        let of_its_own = SystemView {
            unified_memory: false,
            ..system_view()
        };
        assert!(screen(of_its_own, PANE).contains("■ drivers"));
    }

    /// The RAM in use is the figure of every other view (D-191), now and at
    /// an earlier time. The holders are counted apart: theirs is another.
    #[test]
    fn the_ram_in_use_is_the_figure_of_the_other_views() {
        let head = |shown: &Screen| shown.row(shown.row_of("Memory ").unwrap());
        let now = head(&screen(system_view(), PANE));
        assert!(now.contains(" 95.0 GiB of 128 GiB in use "), "{now}");
        let earlier = head(&screen_of((system_view(), earlier()), PANE));
        assert!(
            earlier.contains(" 80.0 GiB of 128 GiB in use "),
            "{earlier}"
        );
    }

    /// Under who holds the RAM stands how long tasks waited for it (D-135,
    /// D-191), now and at the most; a stall of a hundredth of a percent is
    /// no full bar. A kernel that does not count it has no row for it.
    #[test]
    fn the_time_lost_waiting_for_memory_stands_under_its_holders() {
        let shown = screen(system_view(), PANE);
        let (some, all) = ("some tasks wait", "all tasks wait");
        let kernel = shown.row_of("■ kernel").unwrap();
        let [some_y, all_y] = [some, all].map(|name| shown.row_of(name).unwrap());
        assert_eq!(
            [some_y, all_y],
            [kernel + 1, kernel + 2],
            "{}",
            shown.text()
        );
        let (some_row, all_row) = (shown.row(some_y), shown.row(all_y));
        assert!(
            some_row.contains("0.4%") && some_row.contains("3.0%"),
            "{some_row}"
        );
        assert!(all_row.contains("0.1%"), "{all_row}");
        let fullest = |y| {
            let plot = 31..31 + system_plot_columns(PANE.0);
            let cells = plot.map(|x| shown[(x, y)].symbol().to_owned());
            cells.filter(|cell| cell != "┈").max().unwrap()
        };
        assert!(*fullest(some_y) > *"▄", "{some_row}");
        assert_eq!(fullest(all_y), "▁", "{all_row}");

        let mut system = system_view();
        system.memory_pressure.as_mut().unwrap().full = None;
        let shown = screen(system, PANE);
        assert!(shown.contains(some) && !shown.contains(all));
        let mut system = system_view();
        system.memory_pressure = None;
        assert!(!screen(system, PANE).contains("tasks wait"));
        // It is told also where nobody tells who holds the RAM.
        let mut system = system_view();
        system.memory_parts.clear();
        let shown = screen(system, PANE);
        assert!(
            shown.contains(some) && !shown.contains("■"),
            "{}",
            shown.text()
        );
    }

    /// Each part has its name in the color it has everywhere, what it is
    /// now, its course and the most it was, under the names of these.
    #[test]
    fn a_part_tells_what_it_is_now_and_was() {
        let theme = ThemePalette::dark();
        let shown = screen(system_view(), PANE);
        let wireless = shown.place_of("Wi-Fi").unwrap();
        assert_eq!(shown[wireless].fg, theme.subject_color(Subject::Network));
        let row = shown.row(wireless.1);
        assert!(row.contains("44°C") && row.contains("50°C"), "{row}");
        let head = shown.row(shown.row_of("Temperature ").unwrap());
        assert!(head.contains(" now ") && head.contains(" max "), "{head}");
        assert!(head.contains("hottest CPU 0p 45°C"), "{head}");
        // The hot CPU is drawn in the color of its heat.
        let hot = temperature_color(72.0);
        let cpu = shown.place_of("CPU 0p").unwrap().1..shown.place_of("SoC").unwrap().1;
        let mut of_the_cpu = cpu.flat_map(|y| (0..PANE.0).map(move |x| (x, y)));
        let is_hot = of_the_cpu.any(|at| is_shade(shown[at].fg, hot, theme.surface));
        assert!(is_hot, "{}", shown.text());
        assert_eq!(shown.scene.wheels.len(), 2, "both fans turn");
    }

    /// Whatever the size, no figure is left out: what does not fit is on
    /// the next page.
    #[test]
    fn every_size_tells_everything() {
        let (model, ui) = on(Tab::System);
        for size in [PANE, WIDE, SMALL, (60, 20)] {
            let told = every_page(&model, &ui, size);
            for text in [
                "2142 rpm",
                "SoC",
                "6.0 GiB of 161 GiB",
                "ACME 4T · Gen5 x4",
                "r 1.2 MiB/s · w 0 B/s",
                "207",
                "4350/s",
                "Ubuntu 24.04.5 LTS",
                "NVIDIA DGX Spark",
            ] {
                assert!(told.contains(text), "{text} at {size:?} in\n{told}");
            }
        }
    }

    /// What went wrong is on the pages beside it, what the links and the
    /// GPUs do in the views of their own, and only there.
    #[test]
    fn the_page_repeats_nothing_of_the_others() {
        let shown = screen(system_view(), WIDE);
        let hits = shown.scene.hits.iter();
        let troubles = hits.filter(|(_, hit)| matches!(hit, Hit::Event(_)));
        assert_eq!(troubles.count(), 0, "{}", shown.text());
        for text in ["sudden stop", "standstill", "suspect", "GPU 0", "enP7s7"] {
            assert!(!shown.contains(text), "{text} in\n{}", shown.text());
        }
    }

    /// An earlier time has its own last values, and says that it is one.
    #[test]
    fn the_charts_go_back_in_time() {
        let shown = screen_of((system_view(), earlier()), PANE);
        let head = shown.row(shown.row_of("Temperature ").unwrap());
        assert!(
            head.contains(" last ") && !head.contains("hottest"),
            "{head}"
        );
        let cpu = shown.row(shown.row_of("CPU 0p").unwrap());
        assert!(cpu.contains("72°C") && !cpu.contains("45°C"), "{cpu}");
        let time = shown.row(1);
        assert!(time.contains('–') && time.contains("Esc now"), "{time}");
    }

    /// Before the first bars were recorded nothing is drawn as if it were a
    /// low value.
    #[test]
    fn a_time_without_readings_is_marked_as_one() {
        let shown = screen(system_view(), PANE);
        let part = shown.row_of("SoC").unwrap()..shown.row_of("Wi-Fi").unwrap();
        let foot = shown.row(part.end - 1);
        let marks = foot.chars().filter(|it| *it == '┈').count();
        // The hour of the history does not fill the plot either.
        let recorded = (60 - NOTHING_YET) / 2;
        let plot = usize::from(system_plot_columns(PANE.0));
        assert_eq!(marks, plot - recorded, "{foot}");
    }

    /// The panels do not move when the first rates come in.
    #[test]
    fn what_is_not_read_yet_has_its_row_already() {
        let mut system = system_view();
        for rate in [
            &mut system.kernel.interrupts,
            &mut system.kernel.context_switches,
        ] {
            *rate = MetricCell::missing(Unit::CountPerSecond, CellState::Unavailable);
        }
        let (early, late) = (screen(system, WIDE), screen(system_view(), WIDE));
        for name in ["interrupts", "switches", "sockets", "Machine ·"] {
            assert_eq!(early.place_of(name), late.place_of(name), "{name}");
        }
        assert!(
            early
                .row(early.row_of("interrupts").unwrap())
                .contains(" – ")
        );
    }

    /// What a machine does not tell has no row, no panel and no word.
    #[test]
    fn nothing_is_said_of_what_nobody_tells() {
        let nothing = MetricCell::missing(Unit::Count, CellState::Unsupported);
        let mut system = system_view();
        system.memory_parts.clear();
        system.temperatures.clear();
        for fan in &mut system.fans {
            fan.rpm = MetricCell::missing(Unit::Rpm, CellState::Unavailable);
        }
        system.kernel.tasks_blocked = nothing.clone();
        system.kernel.cpus_held_back = nothing;
        system.kernel.throttle_time = vec![LabeledCell {
            label: "package 0".into(),
            cell: ok(61_500.0, Unit::Milliseconds),
        }];
        let shown = screen(system, PANE);
        for text in [
            "■",
            "Temperature",
            "Fans",
            "blocked",
            "held back",
            "not supported",
        ] {
            assert!(!shown.contains(text), "{text} in\n{}", shown.text());
        }
        assert!(shown.contains("heat slowed"), "{}", shown.text());
        assert!(shown.contains("since boot"), "{}", shown.text());
        let (mut model, ui) = on(Tab::System);
        model.modules.system = None;
        let empty = drawn(&model, &ui, PANE, crate::modules::system::draw);
        assert!(empty.contains(NOT_READ), "{}", empty.text());
    }
}
