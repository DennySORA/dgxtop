//! The Load page (D-192): when the machine was busy, and with what. At the
//! left over the time chosen how busy its CPUs are, who holds the RAM and how
//! long tasks waited for it, what all of it draws, how busy each drive is and
//! what the busiest one and the busiest interface carry; at the right in
//! words what else is counted of the memory, and what every drive and every
//! interface is and does.
//! What a GPU does has views of its own, and what each part of the machine
//! draws the Power page.

use dgxtop_core::bars::SPARE_BARS;
use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{
    DriveView, HistoryChartKind, HistoryChartView, InterfaceView, MemoryHolder, MetricCell,
    PowerPart,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

use super::facts::{Fact, Facts};
use super::power::called;
use super::readings::{Named, Page, Readings, device};
use super::strips::{Columns, Group, Scale, Stack, Strip};
use crate::color::Rgb;
use crate::format::{clean, format_energy, format_link_speed, format_value, value_text};
use crate::modules::Show;
use crate::modules::entries::{dotted, part_of, reading, reading_in};
use crate::modules::figures::swatch;
use crate::scene::{Canvas, Curve};
use crate::theme::Subject;
use crate::widgets::{BlockRow, Chart, Tail};

/// The top of a stall pressure's chart at least (D-135): its peak, but a
/// stall of a hundredth of a percent must not fill its rows.
const LEAST_PRESSURE_SCALE: f64 = 1.0;
/// The top of two rates' charts at least, so none is drawn as a full one.
const LEAST_RATE: f64 = 1.0;
/// How the kernel calls an interface that no cable or network is on.
const DOWN: &str = "down";
const UP: &str = "up";

const PAGE: Page = Page {
    title: "Load",
    columns: Columns::RATES,
    charts: |readings| {
        let groups = [
            readings.cpu(),
            readings.memory_charts(),
            readings.power(),
            readings.drives(),
            readings.network(),
        ];
        groups.into_iter().flatten().collect()
    },
    words: |readings| {
        let theme = readings.theme;
        let drives = readings.system.drives.iter();
        let drives = drives.flat_map(|drive| readings.drive(drive));
        let panels = [
            Facts::of(
                ("Memory in detail", Subject::Memory),
                readings.memory(),
                theme,
            ),
            Facts::of(("Drives", Subject::Drive), drives, theme),
            Facts::of(("Network", Subject::Network), readings.links(), theme),
        ];
        panels.into_iter().flatten().collect()
    },
};

/// Draws the page into `area`; what there is to say of its other parts.
pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) -> Vec<Tail> {
    PAGE.draw(canvas, area, show)
}

/// One direction of what a device carries.
struct Rate<'a> {
    word: &'static str,
    kind: HistoryChartKind,
    cell: &'a MetricCell,
    color: Color,
}

impl Readings<'_> {
    fn cpu(&self) -> Option<Group> {
        let cell = &self.system.cpu;
        let recorded = self.recorded(HistoryChartKind::CpuUtilization, "");
        let named = Named::of_part("CPU", "busy", self.theme);
        let strip = || self.strip(named, cell, recorded, Scale::PERCENT);
        let strips = cell.is_reported().then(strip).into_iter().collect();
        Group::of(("CPU", Subject::Cpu), strips)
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
            let named = Named {
                name: vec![Span::styled(
                    name,
                    self.theme.subject_style(Subject::Memory),
                )],
                color: self.theme.subject_color(Subject::Memory),
            };
            Some(self.strip(named, now, recorded, scale))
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

    /// What all of the machine draws, and the energy that comes to in the
    /// time shown. Where nobody tells that the CPU stands for it, else each
    /// GPU: a part is not the whole, and its row says whose it is (D-106).
    fn power(&self) -> Option<Group> {
        use HistoryChartKind as Kind;
        let told = |kind| -> Vec<(&PowerPart, Option<&HistoryChartView>)> {
            let parts = self.system.power.iter().filter(|part| part.kind == kind);
            let parts = parts.map(|part| (part, self.recorded(kind, &part.name)));
            let is_told = |(part, recorded): &(&PowerPart, Option<&HistoryChartView>)| {
                let is_known = recorded.is_some_and(|chart| chart.peak.is_some());
                is_known || (part.cell.value.is_some() && !self.is_earlier())
            };
            parts.filter(is_told).collect()
        };
        let kinds = [Kind::TotalPower, Kind::CpuPower, Kind::GpuPower];
        let parts = kinds
            .into_iter()
            .map(told)
            .find(|parts| !parts.is_empty())?;
        let strips = parts.iter().map(|(part, recorded)| {
            let peak = recorded.and_then(|chart| chart.peak).unwrap_or(0.0);
            let limit = recorded.and_then(|chart| chart.scale_max);
            let scale = limit.map_or_else(Scale::default, |limit| Scale::of_limit(limit, peak));
            let named = Named::part(&called(&part.name), self.theme);
            self.strip(named, &part.cell, *recorded, scale)
        });
        let group = Group::of(("Power", Subject::Power), strips.collect())?;
        let joules = parts
            .iter()
            .filter_map(|(_, recorded)| recorded.as_ref()?.energy());
        let fact = joules.reduce(|joules, more| joules + more).map(|joules| {
            vec![
                self.theme.value(format_energy(joules)),
                self.theme.aside(" in this time"),
            ]
        });
        Some(Group {
            fact: fact.unwrap_or_default(),
            ..group
        })
    }

    /// How busy each drive is, then what the one with the charts carries.
    fn drives(&self) -> Option<Group> {
        use HistoryChartKind as Kind;
        let theme = self.theme;
        let drives = self.system.drives.iter();
        let drives: Vec<&DriveView> = drives.filter(|drive| drive.busy.is_reported()).collect();
        let busy = drives.iter().map(|drive| {
            let recorded = self.recorded(Kind::DriveBusy, &drive.name);
            let named = Named::of_part(&drive.name, "busy", theme);
            self.strip(named, &drive.busy, recorded, Scale::PERCENT)
        });
        let mut strips: Vec<Strip> = busy.collect();
        let charted = self.charted(Kind::DiskRead, &self.system.drives, |drive| &drive.name);
        strips.extend(charted.map_or_default(|drive| {
            let rates = [
                Rate {
                    word: "read",
                    kind: Kind::DiskRead,
                    cell: &drive.read_bps,
                    color: theme.success,
                },
                Rate {
                    word: "write",
                    kind: Kind::DiskWrite,
                    cell: &drive.write_bps,
                    color: theme.warning,
                },
            ];
            self.rates(&drive.name, &rates)
        }));
        let cells = drives
            .iter()
            .map(|drive| (drive.name.as_str(), &drive.busy));
        self.group(("Drives", Subject::Drive), strips, {
            self.highest("busiest", cells, Scale::PERCENT)
        })
    }

    /// What the interface with the charts receives and sends.
    fn network(&self) -> Option<Group> {
        use HistoryChartKind as Kind;
        let interfaces = &self.system.interfaces;
        let interface = self.charted(Kind::NetworkReceive, interfaces, |it| &it.name)?;
        let rates = [
            Rate {
                word: "rx",
                kind: Kind::NetworkReceive,
                cell: &interface.rx_bps,
                color: self.theme.success,
            },
            Rate {
                word: "tx",
                kind: Kind::NetworkTransmit,
                cell: &interface.tx_bps,
                color: self.theme.accent,
            },
        ];
        let strips = self.rates(&interface.name, &rates);
        Group::of(("Network", Subject::Network), strips)
    }

    /// The device whose rates are recorded as `kind` for this page: the
    /// Manager picks the busiest one and stays with it. The first of `all`
    /// until something is.
    fn charted<'d, T>(
        &self,
        kind: HistoryChartKind,
        all: &'d [T],
        name: fn(&T) -> &String,
    ) -> Option<&'d T> {
        let mut charts = self.history.into_iter().flat_map(|it| &it.charts);
        let Some(chart) = charts.find(|chart| chart.kind == kind) else {
            return all.first();
        };
        all.iter().find(|device| *name(device) == chart.subject)
    }

    /// The rates of the device `name` over one scale, so they compare: the
    /// tallest bar of them all is its top (D-57), not the peak of a second.
    fn rates(&self, name: &str, rates: &[Rate<'_>]) -> Vec<Strip> {
        let recorded = |rate: &Rate<'_>| self.recorded(rate.kind, name);
        let charts = rates.iter().filter_map(recorded);
        let bars = charts.flat_map(|chart| chart.means.iter().skip(SPARE_BARS));
        let tallest = bars.copied().flatten().fold(LEAST_RATE, f64::max);
        let scale = Scale {
            top: Some(tallest),
            ..Scale::default()
        };
        let told = rates.iter().filter(|rate| rate.cell.is_reported());
        let strips = told.map(|rate| {
            let named = Named::flow(name, (rate.word, rate.color), self.theme);
            self.strip(named, rate.cell, recorded(rate), scale)
        });
        strips.collect()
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
        let what = what.map(|part| theme.value(clean(part)));
        let wait = drive.await_ms.value;
        let wait = wait.map(|_| theme.value(format!("wait {}", value_text(&drive.await_ms))));
        let does = [
            rate("r", &drive.read_bps, theme.success),
            rate("w", &drive.write_bps, theme.warning),
            wait,
        ];
        let does = dotted(does.into_iter().flatten(), theme);
        device(name, dotted(what, theme), does)
    }

    /// The interfaces, then the connections of the whole machine.
    fn links(&self) -> Vec<Option<Fact>> {
        let theme = self.theme;
        let connections = &self.system.connections;
        let again = &connections.tcp_retransmits;
        let color = if again.value_f64().is_some_and(|rate| rate >= 1.0) {
            theme.warning
        } else {
            theme.text
        };
        let interfaces = self.system.interfaces.iter();
        let interfaces = interfaces.flat_map(|interface| self.interface(interface));
        let rows = [
            reading("TCP", &connections.tcp, theme),
            reading_in("sent again", again, Style::new().fg(color), theme),
            reading("sockets", &connections.sockets, theme),
        ];
        interfaces
            .chain(rows.map(|row| row.map(Fact::from)))
            .collect()
    }

    /// Whether an interface has a link, then what it carries now: one that
    /// is down carries nothing.
    fn interface(&self, interface: &InterfaceView) -> [Option<Fact>; 2] {
        let theme = self.theme;
        let name = clean(&interface.name);
        let name = Span::styled(name, theme.subject_style(Subject::Network));
        let state = interface.state.as_deref();
        let style = if state == Some(UP) {
            Style::new().fg(theme.success)
        } else {
            theme.muted_style()
        };
        let link = [
            state.map(|state| Span::styled(clean(state), style)),
            interface
                .link_speed
                .map(|speed| theme.value(format_link_speed(speed))),
        ];
        let carries = [
            rate("rx", &interface.rx_bps, theme.success),
            rate("tx", &interface.tx_bps, theme.accent),
        ];
        let carries = carries.into_iter().flatten();
        let carries = dotted(carries.filter(|_| state != Some(DOWN)), theme);
        device(name, dotted(link.into_iter().flatten(), theme), carries)
    }
}

/// `r 1.2 MiB/s`, in the color that this direction has in its chart.
fn rate(mark: &str, cell: &MetricCell, color: Color) -> Option<Span<'static>> {
    cell.value?;
    let text = format!("{mark} {}", value_text(cell));
    Some(Span::styled(text, Style::new().fg(color)))
}

#[cfg(test)]
mod tests {
    use dgxtop_core::view::{CellState, HistoryView, SystemView, system_plot_columns};

    use super::*;
    use crate::stage::Screen;
    use crate::state::SystemPage;
    use crate::test_fixtures::{
        MIB, earlier_system_history, every_page, is_shade, ok, on, system_history, system_page,
        system_view,
    };
    use crate::theme::ThemePalette;
    use crate::views::Tab;

    const PANE: (u16, u16) = (136, 38);
    const WIDE: (u16, u16) = (213, 41);
    const SMALL: (u16, u16) = (88, 28);
    /// Where the plots begin: behind the border, the names and what is now.
    const PLOT: u16 = 1 + Columns::RATES.name + Columns::RATES.now;

    fn screen_of(readings: (SystemView, HistoryView), size: (u16, u16)) -> Screen {
        system_page(SystemPage::Load, readings, size)
    }

    fn screen(system: SystemView, size: (u16, u16)) -> Screen {
        screen_of((system, system_history()), size)
    }

    /// The upper border of the panel of charts called `title`.
    fn head(shown: &Screen, title: &str) -> String {
        let mut rows = shown.rows().into_iter();
        let head = rows.find(|row| row.starts_with(&format!("╭ {title} ")));
        head.unwrap_or_else(|| panic!("no {title} in\n{}", shown.text()))
    }

    fn row(shown: &Screen, name: &str) -> String {
        let y = shown.row_of(name);
        y.map_or_else(
            || panic!("no {name} in\n{}", shown.text()),
            |y| shown.row(y),
        )
    }

    /// The color of the last bar in the `rows` rows from the one of `name`
    /// on, and how much of its scale it reaches.
    fn last_bar(shown: &Screen, name: &str, rows: u16) -> (Color, f64) {
        const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let x = PLOT + system_plot_columns(shown.cells.area.width) - 1;
        let y = shown.row_of(name).unwrap();
        let empty = shown[(x, y)].bg;
        let eighths = (y..y + rows).map(|y| {
            let cell = &shown[(x, y)];
            // Two shades of one bar fill a cell.
            if cell.bg != empty {
                return 8;
            }
            let eighths = EIGHTHS.iter().position(|known| *known == cell.symbol());
            eighths.unwrap_or_else(|| panic!("{cell:?} in\n{}", shown.text()))
        });
        // A full bar ends a quarter of a row under the next strip.
        let full = f64::from(rows) * 8.0 - 2.0;
        let height = eighths.sum::<usize>().to_f64_lossy() / full;
        (shown[(x, y + rows - 1)].fg, height)
    }

    /// All that told in a tab of its own when the machine was busy stands on
    /// the first page (D-192), on the owner's terminals at once and in the
    /// order of the kinds of work.
    #[test]
    fn the_page_tells_when_the_machine_was_busy_and_with_what() {
        for size in [PANE, WIDE] {
            let shown = screen(system_view(), size);
            let text = shown.text();
            assert!(!text.contains("page 1 of"), "{size:?}\n{text}");
            let rows = [
                ("CPU busy", "12.5%", "50.0%"),
                ("■ programs", "4.0 GiB", "5.0 GiB"),
                ("some tasks wait", "0.4%", "3.0%"),
                ("machine ", "190 W", "225 W"),
                ("nvme0n1 busy", "1.8%", "3.8%"),
                ("nvme0n1 read", "1.2 MiB/s", "60.0 MiB/s"),
                ("nvme0n1 write", "0 B/s", "15.0 MiB/s"),
                ("enp1s0 rx", "2.5 MiB/s", "2.5 MiB/s"),
                ("enp1s0 tx", "512 B/s", "640 KiB/s"),
            ];
            for (name, now, most) in rows {
                let row = row(&shown, name);
                assert!(row.contains(now) && row.contains(most), "{name}: {row}");
            }
            let places = rows.map(|(name, ..)| shown.row_of(name));
            assert!(places.is_sorted(), "{places:?}\n{text}");
        }
    }

    /// The two rates of a device have one scale, so they compare: its top is
    /// the tallest bar of both, not the peak of a second in one (D-57). Each
    /// direction has a color of its own, in words too.
    #[test]
    fn the_rates_of_a_device_compare() {
        let theme = ThemePalette::dark();
        let shown = screen(system_view(), PANE);
        let place = |name| shown.row_of(name).unwrap();
        let rows = place("nvme0n1 write") - place("nvme0n1 read");
        let (read, write) = (theme.success, theme.warning);
        for (name, color, height) in [("nvme0n1 read", read, 1.0), ("nvme0n1 write", write, 0.25)] {
            let (drawn, share) = last_bar(&shown, name, rows);
            let is_its_own = is_shade(drawn, color, theme.surface);
            assert!(is_its_own, "{name}\n{}", shown.text());
            assert!((share - height).abs() < 0.07, "{name}: {share} of its rows");
        }
        for (words, color) in [
            ("r 1.2 MiB/s", theme.success),
            ("w 0 B/s", theme.warning),
            ("rx 2.5 MiB/s", theme.success),
            ("tx 512 B/s", theme.accent),
        ] {
            let place = shown.place_of(words);
            let place = place.unwrap_or_else(|| panic!("no {words} in\n{}", shown.text()));
            assert_eq!(shown[place].fg, color, "{words}");
        }
    }

    /// No rate is cut or stands against its chart, however long it is
    /// written, and its mean is told in fewer characters.
    #[test]
    fn the_longest_rate_has_its_place() {
        let mut system = system_view();
        let mut history = system_history();
        let longest = 99.9 * MIB;
        system.drives[0].read_bps = ok(longest, Unit::BytesPerSecond);
        let mut charts = history.charts.iter_mut();
        let read = charts.find(|chart| chart.kind == HistoryChartKind::DiskRead);
        let read = read.unwrap();
        (read.mean, read.peak) = (Some(1_023.0 * 1024.0), Some(longest));
        let shown = screen_of((system, history), PANE);
        let row = row(&shown, "nvme0n1 read");
        assert_eq!(row.matches(" 99.9 MiB/s").count(), 2, "{row}");
        let y = shown.row_of("nvme0n1 read").unwrap();
        assert_eq!(shown[(PLOT - 1, y)].symbol(), " ", "{row}");
        assert_eq!(shown[(PLOT + system_plot_columns(PANE.0), y)].symbol(), " ");
        assert!(shown.contains("avg 1023K/s"), "{}", shown.text());
    }

    /// The rates are of the drive whose charts the Manager keeps, wherever
    /// it stands in the list; every drive tells how busy it is.
    #[test]
    fn the_rates_are_of_the_drive_that_is_charted() {
        let mut system = system_view();
        let mut second = system.drives[0].clone();
        second.name = "sda".into();
        system.drives.insert(0, second);
        let shown = screen(system.clone(), PANE);
        for name in ["sda busy", "nvme0n1 busy", "nvme0n1 read"] {
            assert!(shown.contains(name), "{name} in\n{}", shown.text());
        }
        assert!(!shown.contains("sda read"), "{}", shown.text());
        let mut history = system_history();
        history.charts.clear();
        assert!(screen_of((system, history), PANE).contains("sda read"));
    }

    /// What all of the machine draws is one row, with the energy that comes
    /// to; its parts are on the Power page. Where nobody tells the sum a part
    /// stands for it, and its name says which (D-106).
    #[test]
    fn the_power_is_the_machines_where_somebody_tells_it() {
        use HistoryChartKind as Kind;
        // 180 W for fifty minutes.
        let shown = screen(system_view(), PANE);
        let energy = head(&shown, "Power");
        assert!(energy.contains(" 150 Wh in this time "), "{energy}");
        assert!(!shown.contains("GPU 0 ·"), "{}", shown.text());

        let mut system = system_view();
        let mut history = system_history();
        system.power.remove(0);
        history
            .charts
            .retain(|chart| chart.kind != Kind::TotalPower);
        let shown = screen_of((system.clone(), history.clone()), PANE);
        let gpu = row(&shown, "GPU 0 · GB10");
        assert!(gpu.contains("125 W") && gpu.contains("150 W"), "{gpu}");
        let energy = head(&shown, "Power");
        assert!(energy.contains(" 100 Wh in this time "), "{energy}");

        for (name, watts) in [("CPU 0", 45.0), ("CPU 1", 40.0)] {
            system.power.push(PowerPart {
                kind: Kind::CpuPower,
                name: name.to_owned(),
                cell: ok(watts, Unit::Watts),
            });
        }
        let shown = screen_of((system, history), PANE);
        let (first, second) = (row(&shown, "CPU  "), row(&shown, "CPU 1 "));
        assert!(first.contains("45.0 W"), "{first}");
        assert!(second.contains("40.0 W"), "{second}");
        assert!(!shown.contains("GPU 0 ·"), "{}", shown.text());
    }

    /// Of a time in which nobody told the sum, what is told of it now does
    /// not stand there either.
    #[test]
    fn a_time_without_the_sum_has_a_part_of_it() {
        let mut history = earlier_system_history();
        let mut charts = history.charts.iter_mut();
        let total = charts.find(|chart| chart.kind == HistoryChartKind::TotalPower);
        let total = total.unwrap();
        total.means.fill(None);
        (total.mean, total.peak) = (None, None);
        let shown = screen_of((system_view(), history), PANE);
        assert!(shown.contains("GPU 0 · GB10"), "{}", shown.text());
        assert!(!shown.contains("machine "), "{}", shown.text());
    }

    /// An interface tells its link and what it carries; one that is down
    /// carries nothing and says no more than that.
    #[test]
    fn an_interface_that_is_down_says_only_that() {
        let theme = ThemePalette::dark();
        let shown = screen(system_view(), PANE);
        let up = shown.place_of("up · 1 Gb/s").unwrap();
        assert_eq!(shown[up].fg, theme.success);
        assert!(shown.row(up.1).contains("enp1s0"), "{}", shown.text());
        let carries = shown.row(up.1 + 1);
        assert!(carries.contains("rx 2.5 MiB/s · tx 512 B/s"), "{carries}");
        let down = shown.row_of("wlan0").unwrap();
        assert!(shown.row(down).contains(" down "), "{}", shown.text());
        assert_eq!(shown.text().matches("rx 2.5 MiB/s").count(), 1);
    }

    /// Whatever the size, no figure is left out: what does not fit is on
    /// the next page.
    #[test]
    fn every_size_tells_everything() {
        let (model, ui) = on(Tab::System);
        for size in [PANE, WIDE, SMALL, (60, 20)] {
            let told = every_page(&model, &ui, size);
            for text in [
                "CPU busy",
                "■ cache",
                "all tasks wait",
                "machine",
                "nvme0n1 busy",
                "nvme0n1 write",
                "enp1s0 tx",
                "6.0 GiB of 161 GiB",
                "ACME 4T · Gen5 x4",
                "r 1.2 MiB/s · w 0 B/s",
                "up · 1 Gb/s",
                "207",
            ] {
                assert!(told.contains(text), "{text} at {size:?} in\n{told}");
            }
        }
    }

    /// An earlier time has its own last values and its own energy, and says
    /// nothing of what is the busiest now.
    #[test]
    fn the_charts_go_back_in_time() {
        let mut system = system_view();
        let mut second = system.drives[0].clone();
        second.name = "sda".into();
        system.drives.push(second);
        let now = screen(system.clone(), PANE);
        assert!(head(&now, "Drives").contains("busiest"), "{}", now.text());
        let shown = screen_of((system, earlier_system_history()), PANE);
        let cpu = row(&shown, "CPU busy");
        assert!(cpu.contains("40.0%") && !cpu.contains("12.5%"), "{cpu}");
        assert!(!head(&shown, "Drives").contains("busiest"));
        assert!(head(&shown, "Power").contains("150 Wh in this time"));
        assert!(shown.row(1).contains("Esc now"), "{}", shown.row(1));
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
        let end = PLOT + system_plot_columns(PANE.0) - 1;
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
        let now = head(&screen(system_view(), PANE), "Memory");
        assert!(now.contains(" 95.0 GiB of 128 GiB in use "), "{now}");
        let shown = screen_of((system_view(), earlier_system_history()), PANE);
        let earlier = head(&shown, "Memory");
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
            let plot = PLOT..PLOT + system_plot_columns(PANE.0);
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

    /// What a machine does not tell has no row, no panel and no word.
    #[test]
    fn nothing_is_said_of_what_nobody_tells() {
        let nothing = |unit| MetricCell::missing(unit, CellState::Unsupported);
        let mut system = system_view();
        system.cpu = nothing(Unit::Percent);
        system.power.clear();
        system.drives[0].busy = nothing(Unit::Percent);
        system.drives[0].write_bps = nothing(Unit::BytesPerSecond);
        system.interfaces.clear();
        system.connections.sockets = nothing(Unit::Count);
        let mut history = system_history();
        history.charts.retain(|chart| {
            matches!(
                chart.kind,
                HistoryChartKind::MemoryHeld(_) | HistoryChartKind::DiskRead
            )
        });
        let shown = screen_of((system, history), PANE);
        for text in [
            "╭ CPU",
            "╭ Power",
            "busy",
            "nvme0n1 write",
            " rx ",
            "sockets",
            "not supported",
        ] {
            assert!(!shown.contains(text), "{text} in\n{}", shown.text());
        }
        for text in ["nvme0n1 read", "TCP"] {
            assert!(shown.contains(text), "{text} in\n{}", shown.text());
        }
    }
}
