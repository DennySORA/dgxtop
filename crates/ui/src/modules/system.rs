//! The System view (D-167, D-182): what went wrong with the machine in the
//! last days, and the machine itself. On top stay one bar of who holds its
//! RAM and one for the temperature of each of its parts; under the divider
//! its fans, its kernel, its memory, its network, its drives and what it is,
//! in blocks. On a screen too short for that all of it is blocks.

use dgxtop_core::entity::attributes;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{
    DriveView, InterfaceView, MemoryHolder, MemoryPart, MetricCell, SystemView,
    TEMPERATURE_SCALE_C, Trend,
};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

use super::Show;
use super::entries::{dotted, fan, part_of, reading, reading_in, share, words};
use super::figures::{NOT_READ, named, swatch};
use super::{events, power, timeline};
use crate::color::Rgb;
use crate::format::{clean, format_bytes, format_duration_ms, format_link_speed, value_text};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Curve, Hit};
use crate::state::SystemPage;
use crate::theme::{LevelScale, ThemePalette};
use crate::widgets::{
    ARROWS_TURN, Block, BlockRow, Chart, Choice, Lead, Meter, PAGE_KEYS_TURN, RowCursor, Segment,
    blocks_height, crowds_out_the_pages, draw_blocks, draw_blocks_alone, draw_choices,
    draw_empty_panel, draw_panel, split_columns,
};

/// The keys where nothing is listed.
const EMPTY_KEYS: &[&str] = &[
    "h/l/←/→ page · p power · t timeline · e export",
    "h/l page · p power · t timeline · e export",
    "←/→ page · p power",
    "←/→ page",
];
/// Columns before the RAM's names and its bar.
const RAM_WIDTH: u16 = 4;
/// The most rows of the chart under its bar.
const MOST_RAM_ROWS: u16 = 16;
/// The narrowest place of a part's temperature: its name, its bar, its
/// value.
const LEAST_PART: u16 = 36;
const MOST_PARTS_BESIDE: u16 = 6;
/// The most rows of the chart under a part's bar: a part that is well leaves
/// more than half of them blank.
const MOST_CHART_ROWS: u16 = 3;
/// Columns between two parts.
const PART_GAP: u16 = 3;
/// `100°C`.
const TEMPERATURE_WIDTH: u16 = 5;
/// The narrowest place of a name and a size in the RAM's legend.
const LEAST_HOLDER: u16 = 20;

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let state = &show.ui.system;
    let Some(system) = show.model.modules.system.as_deref() else {
        draw_empty_panel(canvas, area, "System", NOT_READ, theme);
        return;
    };
    let view = Machine { system, theme };
    let product = view.attribute(attributes::PRODUCT);
    let title = product
        .filter(|_| !state.is_timeline() && area.width >= 80)
        .map_or_else(
            || "System".to_owned(),
            |product| format!("System · {product}"),
        );
    let listed = events::listed(show.model, state.page);
    let has_events = !listed.is_empty();
    let is_open = state.is_open && has_events;
    let recorded = state
        .row_in(&listed)
        .and_then(|index| show.model.events.latest(listed[index]))
        .is_some_and(|logged| {
            logged
                .event
                .power
                .as_ref()
                .is_some_and(|power| !power.frames.is_empty())
        });
    let keys = match state.page {
        _ if show.ui.power.is_some() => power::INSPECT_KEYS,
        SystemPage::Power => power::keys(show),
        SystemPage::Timeline => timeline::keys(&show.ui.replay),
        _ if is_open && recorded => events::POWER_OPENED_KEYS,
        _ if is_open => events::OPENED_KEYS,
        SystemPage::Machine if has_events => events::MACHINE_KEYS,
        _ if recorded => events::POWER_LIST_KEYS,
        _ if has_events => events::LIST_KEYS,
        _ => EMPTY_KEYS,
    };
    let mut inner = draw_panel(canvas, area, &title, keys, theme);
    if inner.height > 0 {
        let row = Rect { height: 1, ..inner };
        draw_choices(canvas, row, "system", pages(show), theme);
        inner.y += 1;
        inner.height -= 1;
    }
    if show.ui.power.is_some() || state.page == SystemPage::Power {
        power::draw(canvas, inner, show);
        return;
    }
    if state.is_timeline() {
        timeline::draw(canvas, inner, show);
        return;
    }
    if state.page != SystemPage::Machine || is_open {
        events::draw(canvas, inner, show);
        return;
    }
    let mut rows = RowCursor::new(inner);
    events::draw_findings(canvas, &mut rows, show);
    let Some(inner) = rows.rest() else { return };
    let turn = if has_events {
        PAGE_KEYS_TURN
    } else {
        ARROWS_TURN
    };
    let page = (show.ui.page(), turn);
    let blocks = view.blocks(show.model.header.kernel.as_deref());
    let grid = grid(saturate_u16(system.temperatures.len()), inner.width);
    let top = view.memory_height(inner.width) + grid.1;
    let under = (inner.width, inner.height.saturating_sub(top));
    let for_blocks = blocks_height(&blocks, under);
    if crowds_out_the_pages(top, for_blocks, inner.height) {
        let mut all = view.top_blocks();
        all.extend(blocks);
        draw_blocks_alone(canvas, inner, &all, page, theme);
        return;
    }
    // What the figures leave goes to the charts: a few rows for each part,
    // whose one row alone would tell nothing, and the rest for the RAM.
    let spare = inner.height.saturating_sub(top + for_blocks);
    let of_a_part = (spare / (grid.1 + 2)).min(MOST_CHART_ROWS);
    let of_a_part = if of_a_part < 2 { 0 } else { of_a_part };
    let of_the_ram = (spare - of_a_part * grid.1).min(MOST_RAM_ROWS);
    let mut rows = RowCursor::new(inner);
    view.draw_memory(canvas, &mut rows, of_the_ram);
    view.draw_temperatures(canvas, &mut rows, grid, of_a_part);
    // No more rows than they need: they stand beside each other then.
    if let Some(rest) = rows.take(rows.remaining().min(for_blocks)) {
        draw_blocks(canvas, rest, &blocks, page, theme);
    }
}

/// The pages of the view and how many troubles each holds.
fn pages(show: &Show<'_>) -> impl Iterator<Item = Choice> {
    SystemPage::ALL.into_iter().map(|page| Choice {
        text: events::page_name(page, show.model),
        chosen: page == show.ui.system.page,
        color: None,
        hit: Hit::SystemPage(page),
    })
}

/// What the view is drawn from.
#[derive(Debug, Clone, Copy)]
struct Machine<'a> {
    system: &'a SystemView,
    theme: &'a ThemePalette,
}

impl Machine<'_> {
    fn attribute(&self, name: &str) -> Option<String> {
        let mut attributes = self.system.attributes.iter();
        let (_, value) = attributes.find(|(key, _)| key == name)?;
        Some(clean(value)).filter(|value| !value.is_empty())
    }

    /// The name of a part, a GPU's in its color.
    fn name(&self, label: &str) -> Span<'static> {
        let label = clean(label);
        let style = self.theme.gpu_style(&label, self.theme.label_style());
        Span::styled(label, style)
    }

    /// Who holds the RAM: by name, on one bar under the names, and lately, on
    /// so many `chart_rows` under the bar.
    fn draw_memory(&self, canvas: &mut Canvas<'_>, rows: &mut RowCursor, chart_rows: u16) {
        let (theme, parts) = (self.theme, &self.system.memory_parts);
        let total = self.system.memory_total.value_f64();
        let Some(total) = total.filter(|total| *total > 0.0 && !parts.is_empty()) else {
            return;
        };
        let beside = self.holders_beside(rows.width());
        for (index, parts) in parts.chunks(usize::from(beside)).enumerate() {
            let Some(row) = rows.next_row() else { return };
            let (label, names) = split_columns(row, RAM_WIDTH - 1);
            if index == 0 {
                canvas.write(label, "RAM", theme.label_style());
            }
            for (place, part) in places(names, beside, 0).zip(parts) {
                let entry = [
                    swatch(theme.memory_holder_color(part.holder)),
                    named(self.holder(part.holder), theme),
                    theme.value(format_bytes(part.bytes)),
                ];
                canvas.line(place, &entry.into_iter().collect());
            }
        }
        let color = |part: &MemoryPart| theme.memory_holder_color(part.holder);
        let held = parts
            .iter()
            .filter(|part| part.holder != MemoryHolder::Free);
        let segments = held.clone().map(|part| Segment {
            fraction: part.bytes.to_f64_lossy() / total,
            color: color(part),
        });
        // What programs share is as thin as a line there, and would come and
        // go: the chart counts it to the cache above it, as the kernel does.
        let together = together(held.clone().map(|part| &part.trend));
        let below =
            held.filter(|part| !matches!(part.holder, MemoryHolder::Shared | MemoryHolder::Cache));
        let layers = below.map(|part| (Curve::from(&part.trend), color(part).into()));
        let cache = theme.memory_holder_color(MemoryHolder::Cache);
        let history = Chart::new(&together, Rgb::from(cache))
            .max(Some(total))
            .parts(layers.collect());
        if let Some(area) = rows.take(1 + chart_rows) {
            Meter::new(
                Span::default(),
                &value_text(&self.system.memory_total),
                None,
            )
            .indent(RAM_WIDTH)
            .shares(Some(segments.collect()))
            .history(Some(history))
            .draw(canvas, area, theme);
        }
    }

    /// How many holders of the RAM stand beside each other.
    fn holders_beside(&self, width: u16) -> u16 {
        let count = saturate_u16(self.system.memory_parts.len()).max(1);
        (width.saturating_sub(RAM_WIDTH) / LEAST_HOLDER).clamp(1, count)
    }

    /// The rows of the RAM without its chart.
    fn memory_height(&self, width: u16) -> u16 {
        let count = saturate_u16(self.system.memory_parts.len());
        match count.div_ceil(self.holders_beside(width)) {
            0 => 0,
            names => names + 1,
        }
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

    /// How warm each part is, on bars of one scale that stand `beside` and
    /// `under` each other, and how warm it was lately, on so many
    /// `chart_rows` under each bar.
    fn draw_temperatures(
        &self,
        canvas: &mut Canvas<'_>,
        rows: &mut RowCursor,
        (beside, under): (u16, u16),
        chart_rows: u16,
    ) {
        let theme = self.theme;
        let parts = &self.system.temperatures;
        let names: Vec<Span<'_>> = parts.iter().map(|part| self.name(&part.label)).collect();
        let name_width = names.iter().map(Span::width).max().unwrap_or(0) + 1;
        let height = 1 + chart_rows;
        let Some(area) = rows.take(under * height) else {
            return;
        };
        let columns: Vec<Rect> = places(area, beside, PART_GAP).collect();
        for (index, (part, name)) in (0..).zip(parts.iter().zip(names)) {
            let Some(column) = columns.get(usize::from(index / under)) else {
                break;
            };
            let place = Rect {
                y: area.y + index % under * height,
                height,
                ..*column
            };
            let celsius = part.cell.value_f64();
            let level = celsius.map(|celsius| LevelScale::TEMPERATURE.level(celsius));
            let share = celsius.map(|celsius| celsius / TEMPERATURE_SCALE_C);
            let chart = Chart::new(&part.trend, theme.ramp(LevelScale::TEMPERATURE))
                .max(Some(TEMPERATURE_SCALE_C))
                .fading(theme.surface);
            Meter::new(name, &value_text(&part.cell), share)
                .indent(saturate_u16(name_width))
                .level(level)
                .value_end(TEMPERATURE_WIDTH)
                .history(Some(chart))
                .draw(canvas, place.intersection(area), theme);
        }
    }

    /// The RAM and the temperatures as blocks.
    fn top_blocks(&self) -> Vec<Block> {
        let theme = self.theme;
        let total = self.system.memory_total.value_f64();
        let total = total.filter(|total| *total > 0.0);
        let holders = self.system.memory_parts.iter().map(|part| {
            let style = match part.holder {
                // Its color is that of an empty bar.
                MemoryHolder::Free => theme.muted_style(),
                holder => Style::new().fg(theme.memory_holder_color(holder)),
            };
            let held = Span::styled(format_bytes(part.bytes), style);
            let share = total.map(|total| part.bytes.to_f64_lossy() / total);
            let row = BlockRow::new(self.holder(part.holder), vec![held]);
            Some(row.led_by(share.map(Lead::Bar)))
        });
        let temperatures = self.system.temperatures.iter().map(|part| {
            let share = part.cell.value_f64();
            let share = share.map(|celsius| celsius / TEMPERATURE_SCALE_C);
            let style = theme.temperature_style(&part.cell);
            let row = reading_in(self.name(&part.label), &part.cell, style, theme)?;
            Some(row.led_by(share.map(Lead::Bar)))
        });
        [
            Block::of("RAM", holders),
            Block::of("Temperatures", temperatures),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn blocks(&self, kernel: Option<&str>) -> Vec<Block> {
        let blocks = [
            Block::of(
                "Fans",
                self.system
                    .fans
                    .iter()
                    .map(|one| fan(self.name(&one.label), one, self.theme)),
            ),
            Block::of(
                "Voltages",
                self.system
                    .voltages
                    .iter()
                    .map(|(name, cell)| reading(clean(name), cell, self.theme)),
            ),
            Block::of("Kernel", self.kernel()),
            Block::of("Memory", self.memory()),
            Block::of("Network", self.network()),
            Block::of(
                "Drives",
                self.system
                    .drives
                    .iter()
                    .flat_map(|drive| self.drive(drive)),
            ),
            Block::of("Machine", self.machine(kernel)),
        ];
        blocks.into_iter().flatten().collect()
    }

    /// What the kernel does all the time, and what holds the CPUs back.
    fn kernel(&self) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let kernel = &self.system.kernel;
        let count = |cell: &MetricCell, noun: &'static str| {
            cell.value.map(|_| format!("{} {noun}", value_text(cell)))
        };
        let tasks = [
            count(&kernel.tasks_total, "in all"),
            count(&kernel.tasks_running, "running"),
            count(&kernel.tasks_blocked, "blocked"),
        ];
        let tasks = tasks.into_iter().flatten().map(|part| theme.value(part));
        let tasks = dotted(tasks, theme);
        let mut rows = vec![
            (!tasks.is_empty()).then(|| BlockRow::new("tasks", tasks)),
            reading("tasks started", &kernel.tasks_started, theme),
            reading("context switches", &kernel.context_switches, theme),
            reading("interrupts", &kernel.interrupts, theme),
        ];
        let is_only = kernel.throttle_time.len() == 1;
        rows.extend(kernel.throttle_time.iter().map(|package| {
            let time = package.cell.value_f64()?;
            let key = if is_only {
                "slowed by heat".to_owned()
            } else {
                format!("{} slowed by heat", clean(&package.label))
            };
            let value = [
                theme.value(format_duration_ms(time)),
                theme.aside(" since boot"),
            ];
            Some(BlockRow::new(key, value.into()))
        }));
        rows.push(reading("CPUs held back", &kernel.cpus_held_back, theme));
        rows
    }

    /// What the kernel counts of the RAM beside who holds it.
    fn memory(&self) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let memory = &self.system.memory;
        vec![
            part_of("committed", &memory.committed, &memory.commit_limit, theme),
            reading("huge pages", &memory.huge_pages, theme),
            reading("dirty", &memory.dirty, theme),
            reading("writeback", &memory.writeback, theme),
            reading("major faults", &memory.major_faults, theme),
        ]
    }

    /// `eno2  1 Gb/s · ↓ 1.2 MiB/s · ↑ 88.0 KiB/s` for each link, then the
    /// connections of the host.
    fn network(&self) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let connections = &self.system.connections;
        let link = |link: &InterfaceView| {
            let speed = link.link_speed.map(format_link_speed);
            let rate = |mark: &str, cell: &MetricCell| {
                cell.value.map(|_| format!("{mark} {}", value_text(cell)))
            };
            let parts = [speed, rate("↓", &link.rx_bps), rate("↑", &link.tx_bps)];
            let parts = parts.into_iter().flatten().map(|part| theme.value(part));
            Some(BlockRow::new(clean(&link.name), dotted(parts, theme)))
        };
        let mut rows: Vec<Option<BlockRow>> = self.system.links.iter().map(link).collect();
        rows.extend([
            reading("TCP connections", &connections.tcp, theme),
            reading("TCP sent again", &connections.tcp_retransmits, theme),
            reading("open sockets", &connections.sockets, theme),
        ]);
        rows
    }

    /// What a drive is, how busy it is, and what waits for it.
    fn drive(&self, drive: &DriveView) -> [Option<BlockRow>; 3] {
        let theme = self.theme;
        let what = [&drive.model, &drive.link];
        let what = what
            .into_iter()
            .flatten()
            .map(|part| theme.value(clean(part)));
        let requests = |cell: &MetricCell, note: &str| {
            cell.value.map(|_| format!("{}{note}", value_text(cell)))
        };
        let waiting = [
            requests(&drive.queue, " waiting"),
            requests(&drive.await_ms, " each"),
        ];
        let waiting = waiting.into_iter().flatten().map(|part| theme.value(part));
        let waiting = dotted(waiting, theme);
        [
            Some(BlockRow::new(clean(&drive.name), dotted(what, theme))),
            share("  busy", &drive.busy, theme),
            (!waiting.is_empty()).then(|| BlockRow::new("  requests", waiting)),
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
            BlockRow::new(
                "restart",
                vec![Span::styled("an update asks for one", asked)],
            )
        });
        vec![
            told("product", attributes::PRODUCT),
            told("CPU", attributes::CPU_MODEL),
            told("firmware", attributes::FIRMWARE),
            told("system", attributes::OPERATING_SYSTEM),
            told("DGX release", attributes::DGX_RELEASE),
            kernel.map(|kernel| words("Linux kernel", clean(kernel), theme)),
            (!clocks.is_empty()).then(|| BlockRow::new("CPU clocks", clocks)),
            restart,
        ]
    }
}

/// What `trends`, which all end at one moment, make up together.
fn together<'a>(trends: impl Iterator<Item = &'a Trend>) -> Trend {
    let mut together = Trend::default();
    for trend in trends {
        let mut steps = std::mem::take(&mut together.steps);
        steps.resize(steps.len().max(trend.steps.len()), None);
        for (sum, step) in steps.iter_mut().zip(trend.steps.iter().rev()) {
            if let Some(step) = step {
                *sum = Some(sum.unwrap_or(0.0) + step);
            }
        }
        together = Trend { steps, ..*trend };
    }
    together.steps.reverse();
    together
}

/// The columns and rows for `count` parts in `width` columns: few rows, and
/// few places left blank.
fn grid(count: u16, width: u16) -> (u16, u16) {
    let most = ((width + PART_GAP) / (LEAST_PART + PART_GAP)).clamp(1, MOST_PARTS_BESIDE);
    let rows = |columns: &u16| count.div_ceil(*columns);
    let cost = |columns: &u16| rows(columns) + (rows(columns) * columns - count);
    let columns = (1..=most).rev().min_by_key(cost).unwrap_or(1);
    (columns, rows(&columns))
}

/// `count` places beside each other, `gap` columns apart, all of them as
/// wide as the rest allows.
fn places(area: Rect, count: u16, gap: u16) -> impl Iterator<Item = Rect> {
    let count = count.max(1);
    let room = area.width.saturating_sub(gap * (count - 1));
    (0..count).map(move |index| {
        let edge = |index: u16| room / count * index + (room % count).min(index);
        Rect {
            x: area.x + edge(index) + gap * index,
            width: edge(index + 1) - edge(index),
            ..area
        }
    })
}

#[cfg(test)]
mod tests {
    use dgxtop_core::event::EventsView;
    use dgxtop_core::metric::Unit;
    use dgxtop_core::view::{CellState, LabeledCell};

    use super::*;
    use crate::stage::Screen;
    use crate::test_fixtures::{drawn, ok, on, system_view};
    use crate::views::Tab;

    /// The machine itself, with nothing found on it.
    fn screen(system: SystemView, size: (u16, u16)) -> Screen {
        let (mut model, ui) = on(Tab::System);
        model.events = EventsView::new(Vec::new(), None, true).into();
        model.modules.system = Some(system.into());
        drawn(&model, &ui, size, draw)
    }

    /// The bar shows who holds the RAM in the colors of the names under it;
    /// what is free is the bar's track. A GPU without a memory of its own is
    /// named as the holder it is.
    #[test]
    fn the_ram_is_drawn_by_who_holds_it() {
        let theme = ThemePalette::dark();
        let shown = screen(system_view(), (136, 38));
        for (holder, name) in [
            (MemoryHolder::Programs, "■ programs 4.0 GiB"),
            (MemoryHolder::Devices, "■ GPU 90.0 GiB"),
            (MemoryHolder::Shared, "■ shared 1.0 GiB"),
            (MemoryHolder::Kernel, "■ kernel 1.0 GiB"),
            (MemoryHolder::Cache, "■ cache 28.0 GiB"),
        ] {
            let color = theme.memory_holder_color(holder);
            let named = shown.place_of(name).unwrap();
            assert_eq!(shown[named].fg, color, "{name}");
            let is_there = (0..136).any(|x| shown[(x, 4)].fg == color);
            assert!(is_there, "{name} has a part of the bar");
        }
        // Under the bar the last minutes, the kernel's part at the foot.
        let foot = shown.place_of("CPU 0p").unwrap().1 - 1;
        let gpu = theme.memory_holder_color(MemoryHolder::Devices);
        let kernel = theme.memory_holder_color(MemoryHolder::Kernel);
        assert_eq!((shown[(50, foot)].fg, shown[(50, foot)].bg), (kernel, gpu));
        assert!(shown.row(4).ends_with(" 128 GiB│"), "{}", shown.row(4));

        let of_its_own = SystemView {
            unified_memory: false,
            ..system_view()
        };
        assert!(screen(of_its_own, (136, 38)).contains("■ drivers 90.0 GiB"));
    }

    /// Every part has the same scale: its bar, and its last minutes in the
    /// rows the blocks leave.
    #[test]
    fn each_part_shows_how_warm_it_is_and_was() {
        let shown = screen(system_view(), (136, 42));
        let place = |name| shown.place_of(name).unwrap();
        assert_eq!(place("CPU 0p").1, place("GPU 0 · GB10").1);
        assert_eq!(place("SoC").1, place("nvme0n1  ").1);
        let gpu = place("GPU 0 · GB10");
        let theme = ThemePalette::dark();
        assert_eq!(shown[gpu].fg, theme.gpu_color(0));
        let chart = place("SoC").1 - 1;
        assert!(shown.row(chart).contains("▄▄"), "{}", shown.text());

        // A low screen keeps the bars and gives the blocks the rest.
        let low = screen(system_view(), (136, 25));
        assert!(!low.contains("▄") && low.contains("SoC") && low.contains("Machine ─"));
    }

    /// In a small window the figures keep the colors that say something, and
    /// what is free can be read.
    #[test]
    fn a_small_window_keeps_the_colors() {
        let theme = ThemePalette::dark();
        let system = system_view();
        let shown = screen(system.clone(), (78, 16));
        let hot = &system.temperatures[0].cell;
        let warmth = theme.temperature_style(hot).fg.unwrap();
        let (x, y) = shown.place_of("CPU 0p").unwrap();
        let told = (x..80).any(|x| shown[(x, y)].fg == warmth);
        assert!(told, "{}", shown.text());
        let (x, y) = shown.place_of("free").unwrap();
        let track = theme.memory_holder_color(MemoryHolder::Free);
        let mut value = (x + 5..x + 38).filter(|x| shown[(*x, y)].symbol() == "G");
        let unit = value.next().map(|x| shown[(x, y)].fg);
        assert!(unit.is_some_and(|color| color != track), "{}", shown.text());
    }

    /// The blocks stand beside each other, however many rows there are.
    #[test]
    fn the_blocks_use_the_whole_width() {
        let shown = screen(system_view(), (136, 60));
        assert_eq!(shown.row_of("Fans ─"), shown.row_of("Network ─"));
        for text in [
            "2142 rpm",
            "912 in all · 2 running · 0 blocked",
            "6.0 GiB of 161 GiB",
            "1 Gb/s · ↓ 2.5 MiB/s · ↑ 512 B/s",
            "ACME 4T · Gen5 x4",
            "0.10 waiting · 0.4 ms each",
            "Ubuntu 24.04.5 LTS",
        ] {
            assert!(shown.contains(text), "{text} in\n{}", shown.text());
        }
        assert_eq!(shown.scene.wheels.len(), 2, "both fans turn");
    }

    /// What a machine does not tell has no row, no block and no word.
    #[test]
    fn nothing_is_said_of_what_nobody_tells() {
        let nothing = MetricCell::missing(Unit::Count, CellState::Unsupported);
        let mut system = system_view();
        system.memory_parts.clear();
        system.temperatures.clear();
        system.fans.clear();
        system.kernel.tasks_blocked = nothing.clone();
        system.kernel.cpus_held_back = nothing;
        system.kernel.throttle_time = vec![LabeledCell {
            label: "package 0".into(),
            cell: ok(61_500.0, Unit::Milliseconds),
        }];
        let shown = screen(system, (136, 38));
        for text in ["RAM", "°C", "Fans", "blocked", "held back", "not supported"] {
            assert!(!shown.contains(text), "{text} in\n{}", shown.text());
        }
        assert!(shown.contains("912 in all · 2 running "));
        assert!(shown.contains("slowed by heat"));
        assert!(shown.contains("since boot"));
    }

    /// Few rows, and few places left blank in them.
    #[test]
    fn parts_stand_in_a_full_grid() {
        assert_eq!(
            [1, 4, 6, 9].map(|count| grid(count, 134)),
            [(1, 1), (2, 2), (3, 2), (3, 3)]
        );
        assert_eq!(
            [4, 9, 10].map(|count| grid(count, 211)),
            [(4, 1), (5, 2), (5, 2)]
        );
        assert_eq!(grid(3, 60), (1, 3));
    }
}
