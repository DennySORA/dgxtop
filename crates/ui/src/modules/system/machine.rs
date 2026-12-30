//! The Machine page (D-187): what the machine is and how it bears its load.
//! At the left over the time chosen how warm each part is and how fast each
//! fan turns; at the right in words what the kernel does all the time, what
//! slowed the CPUs down, and what the machine is made of and runs.
//! What another page shows is not here: neither how busy the machine is, nor
//! what went wrong, nor how a GPU does.

use dgxtop_core::entity::attributes;
use dgxtop_core::view::{CellState, FanView, HistoryChartKind, MetricCell};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;

use super::facts::Facts;
use super::readings::{Named, Page, Readings};
use super::strips::{Columns, Group, Scale, Strip};
use crate::format::{clean, format_duration_ms};
use crate::modules::Show;
use crate::modules::entries::{dotted, reading, reading_in, words};
use crate::scene::Canvas;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{BlockRow, Tail};

/// The machine's own fans are drawn against so many turns at least, so one
/// that idles does not look like one at its limit.
const FAN_SCALE_RPM: f64 = 2_000.0;
/// Seldom more than this many tasks wait for a drive.
const MANY_BLOCKED: f64 = 20.0;

const PAGE: Page = Page {
    title: "Machine",
    columns: Columns::SYSTEM,
    charts: |readings| {
        let groups = [readings.temperatures(), readings.fans()];
        groups.into_iter().flatten().collect()
    },
    words: |readings| {
        let theme = readings.theme;
        let panels = [
            Facts::of(("Kernel", Subject::Kernel), readings.kernel(), theme),
            Facts::of(("Machine", Subject::Board), readings.machine(), theme)
                .map(|panel| panel.noted(readings.product(), theme)),
        ];
        panels.into_iter().flatten().collect()
    },
};

/// Draws the page into `area`; what there is to say of its other parts.
pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) -> Vec<Tail> {
    PAGE.draw(canvas, area, show)
}

impl Readings<'_> {
    fn temperatures(&self) -> Option<Group> {
        let parts = &self.system.temperatures;
        let strips = parts.iter().map(|part| {
            let recorded = self.recorded(HistoryChartKind::PartTemperature, &part.label);
            let named = Named::part(&part.label, self.theme);
            self.strip(named, &part.cell, recorded, Scale::TEMPERATURE)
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
            let named = Named::part(&fan.label, self.theme);
            Strip {
                turns: fan.rpm.value_f64(),
                ..self.strip(named, &fan.rpm, recorded, scale)
            }
        });
        let cells = fans.iter().map(|fan| (fan.label.as_str(), &fan.rpm));
        self.group(("Fans", Subject::Cooling), strips.collect(), {
            self.highest("fastest", cells, Scale::default())
        })
    }

    /// What the kernel does all the time, and what slows the CPUs down.
    fn kernel(&self) -> Vec<Option<BlockRow>> {
        let theme = self.theme;
        let kernel = &self.system.kernel;
        let waiting = kernel
            .tasks_blocked
            .value_f64()
            .filter(|count| *count > 0.0);
        let waiting = waiting.map(|count| theme.level_color(0.5 + count / MANY_BLOCKED / 2.0));
        let waiting = waiting.map_or_else(|| theme.text_style(), |color| Style::new().fg(color));
        let mut rows = vec![
            reading_in("tasks blocked", &kernel.tasks_blocked, waiting, theme),
            counted("tasks started", &kernel.tasks_started, theme),
            counted("interrupts", &kernel.interrupts, theme),
            counted("switches", &kernel.context_switches, theme),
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

    /// What the machine is and what it runs.
    fn machine(&self) -> Vec<Option<BlockRow>> {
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
            self.kernel
                .map(|kernel| words("Linux", clean(kernel), theme)),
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
    use dgxtop_core::metric::Unit;
    use dgxtop_core::view::{HistoryView, LabeledCell, SystemView, system_plot_columns};

    use super::*;
    use crate::modules::figures::NOT_READ;
    use crate::scene::Hit;
    use crate::stage::Screen;
    use crate::state::SystemPage;
    use crate::test_fixtures::{
        NOTHING_YET, drawn, earlier_system_history, every_page, is_shade, ok, on, system_history,
        system_page, system_view, temperature_color,
    };
    use crate::views::Tab;

    const PANE: (u16, u16) = (136, 38);
    const WIDE: (u16, u16) = (213, 41);
    const SMALL: (u16, u16) = (88, 28);

    fn screen_of(readings: (SystemView, HistoryView), size: (u16, u16)) -> Screen {
        system_page(SystemPage::Machine, readings, size)
    }

    fn screen(system: SystemView, size: (u16, u16)) -> Screen {
        screen_of((system, system_history()), size)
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
        let (model, mut ui) = on(Tab::System);
        ui.system.page = SystemPage::Machine;
        for size in [PANE, WIDE, SMALL, (60, 20)] {
            let told = every_page(&model, &ui, size);
            for text in [
                "2142 rpm",
                "SoC",
                "3810/s",
                "4350/s",
                "Ubuntu 24.04.5 LTS",
                "NVIDIA DGX Spark",
            ] {
                assert!(told.contains(text), "{text} at {size:?} in\n{told}");
            }
        }
    }

    /// How busy the machine is stands on the Load page, how it bears that
    /// here (D-192); what went wrong is on the pages beside them and what
    /// the GPUs do in views of their own, and only there.
    #[test]
    fn neither_page_repeats_what_another_tells() {
        let load = [
            "CPU busy",
            "programs",
            "tasks wait",
            "nvme0n1 read",
            "enp1s0",
            "TCP",
            "ACME",
        ];
        let machine = [
            "Temperature",
            "Fans",
            "SoC",
            "interrupts",
            "held back",
            "Ubuntu",
        ];
        for (page, own, others) in [
            (SystemPage::Load, &load[..], &machine[..]),
            (SystemPage::Machine, &machine[..], &load[..]),
        ] {
            let shown = system_page(page, (system_view(), system_history()), WIDE);
            let text = shown.text();
            for word in own {
                assert!(text.contains(word), "{word} in\n{text}");
            }
            let troubles = ["sudden stop", "standstill", "suspect", "GPU 0"];
            for word in others.iter().chain(&troubles) {
                assert!(!text.contains(word), "{word} in\n{text}");
            }
            let hits = shown.scene.hits.iter();
            let troubles = hits.filter(|(_, hit)| matches!(hit, Hit::Event(_)));
            assert_eq!(troubles.count(), 0, "{text}");
        }
    }

    /// An earlier time has its own last values, and says that it is one.
    #[test]
    fn the_charts_go_back_in_time() {
        let shown = screen_of((system_view(), earlier_system_history()), PANE);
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
        for name in ["interrupts", "switches", "held back", "Machine ·"] {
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
        let (mut model, mut ui) = on(Tab::System);
        model.modules.system = None;
        for page in [SystemPage::Load, SystemPage::Machine] {
            ui.system.page = page;
            let empty = drawn(&model, &ui, PANE, crate::modules::system::draw);
            assert!(empty.contains(NOT_READ), "{}", empty.text());
        }
    }
}
