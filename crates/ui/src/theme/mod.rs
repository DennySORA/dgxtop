//! The colors and styles of a theme. Color only adds to what a text says: a
//! missing, old or doubtful value names its state in words, so nothing is
//! lost without colors.

mod colors;
mod levels;
mod palettes;
mod subjects;

use std::borrow::Cow;
use std::sync::LazyLock;

use dgxtop_core::config::Theme;
use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{MemoryHolder, MetricCell, Severity};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::color::{Ramp, Rgb, mix_oklab};
use crate::format::{CellTone, cell_tone, gpu_number};
pub(crate) use colors::MemoryRow;
pub(crate) use levels::LevelScale;
pub(crate) use subjects::Subject;

/// The number `color` has on a terminal of sixteen colors, where it names
/// something that must not be mistaken for something else there.
pub(crate) fn color_of_sixteen(color: Rgb) -> Option<u8> {
    let programs = colors::PROCESSES.iter().zip(colors::PROCESSES_OF_SIXTEEN);
    let gpus = colors::GPUS.iter().zip(colors::GPUS_OF_SIXTEEN);
    let (cache, gray) = &colors::CACHE_OF_SIXTEEN;
    let mut named = programs.chain(gpus).chain([(cache, *gray)]);
    let found = named.find(|(its, _)| **its == Color::from(color));
    found.map(|(_, number)| number)
}

/// Everything a theme colors.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThemePalette {
    /// The screen behind everything.
    pub ground: Rgb,
    /// A panel on it.
    pub surface: Rgb,
    /// What stands above a panel: a key, a message, a question.
    pub raised: Rgb,
    /// The empty part of a bar.
    pub track: Rgb,
    pub border: Color,
    pub text: Color,
    pub text_dim: Color,
    pub text_muted: Color,
    pub primary: Color,
    pub secondary: Color,
    /// The keys named in titles and in the footer.
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    /// The brand's gradient, left to right across `DGXTOP` (D-129).
    pub brand: [Rgb; 3],
    levels: Ramp,
}

impl ThemePalette {
    pub(crate) fn for_theme(theme: Theme) -> &'static Self {
        static DARK: LazyLock<ThemePalette> = LazyLock::new(|| palettes::build(Theme::Dark));
        static CYAN: LazyLock<ThemePalette> = LazyLock::new(|| palettes::build(Theme::Cyan));
        static GREEN: LazyLock<ThemePalette> = LazyLock::new(|| palettes::build(Theme::Green));
        static AMBER: LazyLock<ThemePalette> = LazyLock::new(|| palettes::build(Theme::Amber));
        match theme {
            Theme::Dark => &DARK,
            Theme::Cyan => &CYAN,
            Theme::Green => &GREEN,
            Theme::Amber => &AMBER,
        }
    }

    #[cfg(test)]
    pub(crate) fn dark() -> &'static Self {
        Self::for_theme(Theme::Dark)
    }

    /// The color of a fill of `ratio`, 0 to 1 (D-104): one of a hundred
    /// steps from the theme's green over its amber at the half to its red.
    pub(crate) fn level(&self, ratio: f64) -> Rgb {
        self.levels.at(ratio)
    }

    /// The level colors as the values of `scale` take them.
    pub(crate) fn ramp(&self, scale: LevelScale) -> Ramp {
        scale.colors(&self.levels)
    }

    pub(crate) fn level_color(&self, ratio: f64) -> Color {
        self.level(ratio).into()
    }

    /// The color at `position` (0 the first letter, 1 the last) of the
    /// brand's gradient (D-129).
    pub(crate) fn brand_color(&self, position: f64) -> Rgb {
        let [first, middle, last] = self.brand;
        if position <= 0.5 {
            mix_oklab(first, middle, position * 2.0)
        } else {
            mix_oklab(middle, last, (position - 0.5) * 2.0)
        }
    }

    /// The style a temperature's value is written in (D-104, D-126): its
    /// level color, green up to 50 °C and red at 100 °C, when it is read as
    /// it should be, else the tone that says it is a fallback, stale or
    /// missing.
    pub(crate) fn temperature_style(&self, cell: &MetricCell) -> Style {
        self.level_style(cell, LevelScale::TEMPERATURE)
    }

    /// The style a percentage's value is written in (D-125): the level
    /// color of its share of 100 % when it is read as it should be, else
    /// the tone that says otherwise, like [`Self::temperature_style`].
    pub(crate) fn percent_style(&self, cell: &MetricCell) -> Style {
        self.level_style(cell, LevelScale::PERCENT)
    }

    /// The style a fan speed is written in (D-126): green up to 50 %, then
    /// the gradient to red at 100 % ([`LevelScale::FAN`]), else its tone.
    pub(crate) fn fan_style(&self, cell: &MetricCell) -> Style {
        // How fast it turns says nothing without how fast it could.
        if cell.unit == Unit::Percent {
            self.level_style(cell, LevelScale::FAN)
        } else {
            self.cell_style(cell)
        }
    }

    /// The style a load average is written in (D-143): the level color of
    /// that many of the host's `cpus` busy, as the utilization bar above it
    /// would be colored, red from a load of every CPU on; its tone where
    /// it is not read as it should be or the CPUs are not counted.
    pub(crate) fn load_style(&self, cell: &MetricCell, cpus: usize) -> Style {
        if cpus == 0 {
            return self.cell_style(cell);
        }
        let scale = LevelScale::share_of(cpus.to_f64_lossy());
        self.level_style(cell, scale)
    }

    /// The label style of a row of the memory panel (D-143).
    pub(crate) fn memory_row_style(&self, row: MemoryRow) -> Style {
        colors::MEMORY_ROWS
            .iter()
            .find(|(of, _)| *of == row)
            .map_or_else(|| self.label_style(), |(_, color)| Style::new().fg(*color))
    }

    /// The color of what `holder` has of the RAM; the free part is the track
    /// of its bar.
    pub(crate) fn memory_holder_color(&self, holder: MemoryHolder) -> Color {
        let colors = &mut colors::MEMORY_HOLDERS.iter();
        let color = colors.find(|(of, _)| *of == holder);
        color.map_or_else(|| self.track.into(), |(_, color)| *color)
    }

    /// The style a stall pressure is written in (D-135): green up to 1 %,
    /// then the gradient to red at 20 % ([`LevelScale::PRESSURE`]), else
    /// its tone.
    pub(crate) fn pressure_style(&self, cell: &MetricCell) -> Style {
        self.level_style(cell, LevelScale::PRESSURE)
    }

    /// The style a reading is written in where no level color tells more:
    /// the tone that says whether it was read as it should be.
    pub(crate) const fn cell_style(&self, cell: &MetricCell) -> Style {
        self.tone_style(cell_tone(cell))
    }

    fn level_style(&self, cell: &MetricCell, scale: LevelScale) -> Style {
        let style = self.cell_style(cell);
        match (cell_tone(cell), cell.value_f64()) {
            (CellTone::Normal, Some(value)) => style.fg(self.level_color(scale.level(value))),
            _ => style,
        }
    }

    /// Color of tracked GPU process `slot` (D-64).
    pub(crate) fn process_color(&self, slot: u8) -> Color {
        colors::PROCESSES
            .get(usize::from(slot))
            .copied()
            .unwrap_or_else(|| self.other_processes_color())
    }

    /// Color of GPU `number`, its NVML index (D-123).
    #[expect(
        clippy::unused_self,
        reason = "every color is asked of the theme, so no caller knows which ones the themes share"
    )]
    pub(crate) fn gpu_color(&self, number: u32) -> Color {
        let slot = usize::try_from(number).unwrap_or(usize::MAX) % colors::GPUS.len();
        colors::GPUS[slot]
    }

    /// Color of the GPU a text names (`GPU 0`, `GPU 0 · RTX 5080`); none for
    /// a GPU labelled by its UUID, which has no number.
    pub(crate) fn gpu_label_color(&self, label: &str) -> Option<Color> {
        gpu_number(label).map(|number| self.gpu_color(number))
    }

    /// `style` in the color of the GPU labelled `label`, when it has one.
    pub(crate) fn gpu_style(&self, label: &str, style: Style) -> Style {
        self.gpu_label_color(label)
            .map_or(style, |color| style.fg(color))
    }

    /// `text` in parts, each GPU it lists in its color (D-123): `GPU 0 ·
    /// RTX 5080, GPU 1 · RTX 3060`.
    pub(crate) fn gpu_parts(&self, text: &str) -> Vec<(String, Option<Color>)> {
        let mut parts = Vec::new();
        for name in text.split(", ") {
            if !parts.is_empty() {
                parts.push((", ".to_owned(), None));
            }
            parts.push((name.to_owned(), self.gpu_label_color(name)));
        }
        parts
    }

    /// `text` in `style`, each GPU it lists in its color.
    pub(crate) fn gpu_spans(&self, text: &str, style: Style) -> Vec<Span<'static>> {
        let parts = self.gpu_parts(text).into_iter();
        parts
            .map(|(part, color)| Span::styled(part, color.map_or(style, |color| style.fg(color))))
            .collect()
    }

    /// The color of a process that holds `slot`, or none of its own.
    pub(crate) fn job_color(&self, slot: Option<u8>) -> Color {
        slot.map_or_else(
            || self.other_processes_color(),
            |slot| self.process_color(slot),
        )
    }

    /// GPU processes without a color of their own.
    pub(crate) const fn other_processes_color(&self) -> Color {
        self.text_dim
    }

    /// What the system itself holds of a RAM shared with a GPU (D-69): a
    /// green, the same in every theme, at least `OKLab` ΔE 17.1 from every
    /// process color, the track and the gray (10.1 under protanopia and
    /// deuteranopia); a shared RAM's bar has no level colors to mistake it
    /// for.
    #[expect(
        clippy::unused_self,
        reason = "every color is asked of the theme, so no caller knows which ones the themes share"
    )]
    pub(crate) const fn os_memory_color(&self) -> Color {
        colors::OS_MEMORY
    }

    /// Style of a formatted cell; the tone text itself carries the meaning.
    pub(crate) const fn tone_style(&self, tone: CellTone) -> Style {
        match tone {
            CellTone::Normal => Style::new().fg(self.text),
            CellTone::Fallback | CellTone::Stale => Style::new().fg(self.warning),
            // Dim only: tmux with a `screen` terminal shows italic as
            // reverse video, a gray block over the padded cell.
            CellTone::Missing => Style::new().fg(self.text_dim),
        }
    }

    /// The color a message of `severity` is marked with.
    pub(crate) const fn severity_color(&self, severity: Severity) -> Color {
        match severity {
            Severity::Info => self.primary,
            Severity::Warning => self.warning,
            Severity::Error => self.danger,
        }
    }

    /// The title style of a panel or chart named `title`: its resource's
    /// fixed bright color (D-74), told by the title's first words (`GPU
    /// memory · GPU 0` is a GPU's); the theme's title style otherwise.
    pub(crate) fn section_title_style(&self, title: &str) -> Style {
        let title = title.trim_start();
        colors::SECTIONS
            .iter()
            .find(|(section, _)| {
                title
                    .strip_prefix(section)
                    .is_some_and(|rest| rest.is_empty() || !rest.starts_with(char::is_alphanumeric))
            })
            .map_or_else(
                || self.title_style(),
                |(_, color)| self.title_style().fg(*color),
            )
    }

    /// `text` as a value is written.
    pub(crate) fn value(&self, text: impl Into<Cow<'static, str>>) -> Span<'static> {
        Span::styled(text, self.text_style())
    }

    /// `text` set back, beside a value.
    pub(crate) fn aside(&self, text: impl Into<Cow<'static, str>>) -> Span<'static> {
        Span::styled(text, self.muted_style())
    }

    pub(crate) const fn title_style(&self) -> Style {
        Style::new().fg(self.primary).add_modifier(Modifier::BOLD)
    }

    pub(crate) const fn label_style(&self) -> Style {
        Style::new().fg(self.text_dim)
    }

    pub(crate) const fn muted_style(&self) -> Style {
        Style::new().fg(self.text_muted)
    }

    pub(crate) const fn text_style(&self) -> Style {
        Style::new().fg(self.text)
    }

    /// What was killed, and what cannot be undone.
    pub(crate) const fn danger_style(&self) -> Style {
        Style::new().fg(self.danger).add_modifier(Modifier::BOLD)
    }

    /// The text of a chosen row, on the light behind it.
    pub(crate) const fn chosen_style(&self) -> Style {
        self.text_style().add_modifier(Modifier::BOLD)
    }

    pub(crate) const fn header_style(&self) -> Style {
        Style::new().fg(self.text_dim).add_modifier(Modifier::BOLD)
    }

    pub(crate) const fn border_style(&self) -> Style {
        Style::new().fg(self.border)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::oklab;
    use crate::test_fixtures;

    #[test]
    fn a_missing_value_is_dim_never_italic() {
        // tmux with a `screen` terminal shows italic as reverse video: an
        // italic `n/a` padded to its column became a gray block.
        for theme in [Theme::Dark, Theme::Cyan, Theme::Green, Theme::Amber] {
            let palette = ThemePalette::for_theme(theme);
            let style = palette.tone_style(CellTone::Missing);
            assert_eq!(style.fg, Some(palette.text_dim));
            assert!(!style.add_modifier.contains(Modifier::ITALIC));
            assert!(!style.add_modifier.contains(Modifier::REVERSED));
        }
    }

    fn rgb(color: Color) -> [u8; 3] {
        let Rgb(red, green, blue) = color.into();
        [red, green, blue]
    }

    const THEMES: [Theme; 4] = [Theme::Dark, Theme::Cyan, Theme::Green, Theme::Amber];

    /// D-104: green at 0 %, amber at 50 %, red only at 100 %, in every
    /// theme; nothing turns fully red earlier.
    #[test]
    fn level_colors_run_from_green_through_amber_to_red_at_full() {
        for theme in THEMES {
            let palette = ThemePalette::for_theme(theme);
            assert_eq!(palette.level_color(0.0), palette.success);
            assert_eq!(palette.level_color(0.5), palette.warning);
            assert_eq!(palette.level_color(1.0), palette.danger);
            for ratio in [0.1, 0.25, 0.49, 0.51, 0.8, 0.99] {
                let color = palette.level_color(ratio);
                assert!(
                    ![palette.success, palette.warning, palette.danger].contains(&color),
                    "{theme:?} at {ratio} is a blend, not a band"
                );
            }
            assert_eq!(palette.level_color(-0.3), palette.success);
            assert_eq!(palette.level_color(f64::NAN), palette.success);
            assert_eq!(palette.level_color(1.5), palette.danger);
            assert_eq!(palette.level_color(f64::INFINITY), palette.danger);
        }
        let dark = ThemePalette::for_theme(Theme::Dark);
        assert_eq!(rgb(dark.success), [90, 200, 120]);
        assert_eq!(rgb(dark.warning), [230, 180, 60]);
        assert_eq!(rgb(dark.danger), [225, 70, 70]);
        // A quarter is a yellow green, 80 % an orange red.
        assert_eq!(rgb(dark.level_color(0.25)), [172, 192, 95]);
        assert_eq!(rgb(dark.level_color(0.8)), [230, 119, 69]);
    }

    /// The rows of the memory panel are named in four colors (D-143), the
    /// same in every theme, each apart from the others and from the grays
    /// of labels and text.
    #[test]
    fn the_memory_rows_have_fixed_colors_of_their_own() {
        let rows = [
            MemoryRow::Ram,
            MemoryRow::Gpu,
            MemoryRow::Available,
            MemoryRow::Swap,
        ];
        let dark = ThemePalette::for_theme(Theme::Dark);
        for theme in THEMES {
            let palette = ThemePalette::for_theme(theme);
            for row in rows {
                let style = palette.memory_row_style(row);
                assert_eq!(style, dark.memory_row_style(row), "{theme:?} {row:?}");
                let color = style.fg.unwrap();
                assert!(
                    delta_e(color, palette.text_dim) >= 10.0,
                    "{theme:?} {row:?}"
                );
                assert!(contrast(color, palette.raised.into()) >= 4.5);
            }
            for (index, first) in rows.iter().enumerate() {
                for second in &rows[index + 1..] {
                    let (first, second) = (
                        palette.memory_row_style(*first).fg.unwrap(),
                        palette.memory_row_style(*second).fg.unwrap(),
                    );
                    assert!(delta_e(first, second) >= 10.0, "{first:?} {second:?}");
                }
            }
        }
        assert_eq!(
            rgb(dark.memory_row_style(MemoryRow::Swap).fg.unwrap()),
            [0xbb, 0x9a, 0xf7]
        );
    }

    /// A load average takes the level color of that many CPUs busy
    /// (D-143); without a count of the CPUs it keeps its tone.
    #[test]
    fn a_load_is_colored_by_the_cpus_it_keeps_busy() {
        let palette = ThemePalette::for_theme(Theme::Dark);
        let load = |value: f64| test_fixtures::ok(value, Unit::Count);
        assert_eq!(
            palette.load_style(&load(10.0), 20).fg,
            Some(palette.warning)
        );
        assert_eq!(palette.load_style(&load(25.0), 20).fg, Some(palette.danger));
        assert_eq!(palette.load_style(&load(0.0), 20).fg, Some(palette.success));
        assert_eq!(palette.load_style(&load(3.0), 0).fg, Some(palette.text));
    }

    /// One hundred steps: a fill takes its whole percent's color, and
    /// every step from 0 % to 100 % has a color of its own.
    #[test]
    fn the_gradient_has_a_color_for_every_whole_percent() {
        for theme in THEMES {
            let palette = ThemePalette::for_theme(theme);
            assert_eq!(palette.level_color(0.504), palette.level_color(0.50));
            assert_eq!(palette.level_color(0.006), palette.level_color(0.01));
            assert_ne!(palette.level_color(0.506), palette.level_color(0.50));
            let steps: std::collections::BTreeSet<[u8; 3]> = (0..=10_000)
                .map(|tenth_of_a_permille| {
                    rgb(palette.level_color(f64::from(tenth_of_a_permille) / 10_000.0))
                })
                .collect();
            assert_eq!(steps.len(), 101, "{theme:?}");
        }
    }

    /// From green to amber every step moves away from the green and toward
    /// the amber; from amber to red away from the amber and toward the red.
    #[test]
    fn the_gradient_is_monotonic() {
        let distance = |a: [f64; 3], b: [f64; 3]| {
            a.iter()
                .zip(b)
                .map(|(x, y)| (x - y).powi(2))
                .sum::<f64>()
                .sqrt()
        };
        for theme in THEMES {
            let palette = ThemePalette::for_theme(theme);
            for (from, to, start) in [
                (palette.success, palette.warning, 0.0),
                (palette.warning, palette.danger, 0.5),
            ] {
                let (from, to) = (oklab(from.into()), oklab(to.into()));
                let mut previous = (0.0, distance(from, to));
                for step in 0..=50 {
                    let ratio = start + f64::from(step) / 100.0;
                    let color = oklab(palette.level(ratio));
                    let now = (distance(from, color), distance(color, to));
                    // One 8-bit step of rounding is allowed.
                    assert!(now.0 + 0.005 >= previous.0, "{theme:?} at {ratio}");
                    assert!(now.1 <= previous.1 + 0.005, "{theme:?} at {ratio}");
                    previous = now;
                }
            }
        }
    }

    /// Temperatures and fan speeds stay green up to 50 and turn from there
    /// to red at 100 (D-126); a percentage turns from 0 (D-125).
    #[test]
    fn temperatures_and_fans_turn_only_past_fifty() {
        let palette = ThemePalette::dark();
        for celsius in [-5.0, 0.0, 32.0, 50.0] {
            assert_eq!(test_fixtures::temperature_color(celsius), palette.success);
        }
        assert_eq!(test_fixtures::temperature_color(75.0), palette.warning);
        assert_eq!(test_fixtures::temperature_color(100.0), palette.danger);
        assert_eq!(
            test_fixtures::temperature_color(71.0),
            palette.level_color(0.42)
        );
        assert_ne!(test_fixtures::temperature_color(95.0), palette.danger);
        assert_eq!(test_fixtures::temperature_color(120.0), palette.danger);
        let fan = |percent: f64| {
            palette
                .fan_style(&test_fixtures::ok(percent, Unit::Percent))
                .fg
        };
        assert_eq!(fan(45.0), Some(palette.success));
        assert_eq!(fan(75.0), Some(palette.warning));
        assert_eq!(fan(100.0), Some(palette.danger));
        assert_eq!(LevelScale::share_of(100.0).level(50.0), 0.5);
        // A stall pressure (D-135): green up to 1 %, red from 20 %.
        let pressure = |percent: f64| {
            palette
                .pressure_style(&test_fixtures::ok(percent, Unit::Percent))
                .fg
        };
        assert_eq!(pressure(0.0), Some(palette.success));
        assert_eq!(pressure(1.0), Some(palette.success));
        assert_eq!(pressure(10.5), Some(palette.warning));
        assert_eq!(pressure(20.0), Some(palette.danger));
        assert_eq!(pressure(80.0), Some(palette.danger));
    }

    /// A resource's titles share one fixed bright color on every page and
    /// in every theme (D-74).
    #[test]
    fn a_resources_titles_share_a_fixed_color() {
        let color = |theme: Theme, title: &str| {
            ThemePalette::for_theme(theme).section_title_style(title).fg
        };
        for theme in [Theme::Dark, Theme::Cyan, Theme::Green, Theme::Amber] {
            assert_eq!(
                color(theme, "GPUs  1x"),
                color(Theme::Dark, "GPU memory · GPU 0")
            );
            assert_eq!(
                color(theme, "GPU 0 · NVIDIA GB10"),
                color(Theme::Dark, "GPU utilization")
            );
            assert_eq!(
                color(theme, "CPU ▸ Grace"),
                color(Theme::Dark, "CPU utilization")
            );
            assert_eq!(
                color(theme, "Memory · shared with GPU"),
                color(Theme::Dark, "Memory used")
            );
            assert_eq!(
                color(theme, "Disk I/O [nvme0n1]"),
                color(Theme::Dark, "Disk · nvme0n1")
            );
        }
        let titles = [
            "CPU",
            "Memory",
            "GPUs",
            "Disk",
            "Network",
            "GPU Processes",
            "History",
            "Settings",
            "Power",
        ];
        let colors: std::collections::BTreeSet<_> = titles
            .iter()
            .map(|title| format!("{:?}", color(Theme::Dark, title)))
            .collect();
        assert_eq!(colors.len(), titles.len(), "every resource its own color");
        assert_ne!(
            color(Theme::Dark, "GPU Processes"),
            color(Theme::Dark, "GPUs")
        );
        // A word that only begins like a resource is no resource.
        let palette = ThemePalette::for_theme(Theme::Dark);
        assert_eq!(
            palette.section_title_style("CPUs-ish"),
            palette.title_style()
        );
    }

    /// A process keeps one color in every theme; a slot past the palette
    /// is drawn like the other processes, never as a level color.
    #[test]
    fn process_colors_are_fixed_and_never_a_level() {
        for theme in [Theme::Dark, Theme::Cyan, Theme::Green, Theme::Amber] {
            let palette = ThemePalette::for_theme(theme);
            let slots = u8::try_from(colors::PROCESSES.len()).unwrap();
            let colors: Vec<Color> = (0..slots).map(|slot| palette.process_color(slot)).collect();
            assert_eq!(colors, colors::PROCESSES.to_vec());
            assert_eq!(
                palette.process_color(slots),
                palette.other_processes_color()
            );
            for color in colors {
                assert!(![palette.success, palette.warning, palette.danger].contains(&color));
            }
        }
    }

    /// WCAG contrast of two colors.
    fn contrast(first: Color, second: Color) -> f64 {
        let luminance = |color: Color| {
            let [r, g, b] = rgb(color).map(|channel| {
                let value = f64::from(channel) / 255.0;
                if value <= 0.040_45 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    /// `OKLab` ΔE of two colors, in hundredths.
    fn delta_e(first: Color, second: Color) -> f64 {
        let (first, second) = (oklab(first.into()), oklab(second.into()));
        100.0
            * first
                .iter()
                .zip(second)
                .map(|(x, y)| (x - y).powi(2))
                .sum::<f64>()
                .sqrt()
    }

    /// D-123: a GPU keeps one color in every theme, picked by its number
    /// and taken again by a ninth GPU; the colors stay apart, the first
    /// ones the most, and never read as a level, a gray or a process; a
    /// GPU labelled by its UUID keeps the style it is given.
    #[test]
    fn gpu_colors_are_fixed_apart_and_never_a_level() {
        let pairs = |count: usize| {
            (0..count).flat_map(move |first| (first + 1..count).map(move |second| (first, second)))
        };
        let nearest = |count: usize| {
            pairs(count)
                .map(|(first, second)| delta_e(colors::GPUS[first], colors::GPUS[second]))
                .fold(f64::INFINITY, f64::min)
        };
        assert!(nearest(2) >= 25.0);
        assert!(nearest(4) >= 18.0);
        assert!(nearest(colors::GPUS.len()) >= 12.0);
        for theme in THEMES {
            let palette = ThemePalette::for_theme(theme);
            let colors: Vec<Color> = (0..8).map(|number| palette.gpu_color(number)).collect();
            assert_eq!(colors, colors::GPUS.to_vec());
            assert_eq!(palette.gpu_color(9), palette.gpu_color(1));
            assert_eq!(palette.gpu_color(u32::MAX), colors::GPUS[7]);
            for (number, color) in colors.into_iter().enumerate() {
                let levels = (0..=100).map(|step| palette.level_color(f64::from(step) / 100.0));
                let level = levels
                    .map(|level| delta_e(color, level))
                    .fold(f64::INFINITY, f64::min);
                assert!(
                    level >= if number < 4 { 16.0 } else { 10.0 },
                    "GPU {number}"
                );
                for gray in [palette.text, palette.text_dim] {
                    assert!(delta_e(color, gray) >= 12.0, "GPU {number}");
                }
                for process in colors::PROCESSES {
                    assert!(delta_e(color, process) >= 8.5, "GPU {number}");
                }
                for background in [palette.raised, palette.surface, palette.ground] {
                    assert!(contrast(color, background.into()) >= 4.5, "GPU {number}");
                }
            }
            let style = palette.label_style();
            assert_eq!(palette.gpu_style("GPU 1", style).fg, Some(colors::GPUS[1]));
            assert_eq!(palette.gpu_style("GPU 1a2b3c4d", style), style);
            assert_eq!(palette.gpu_label_color("GPU 10"), Some(colors::GPUS[2]));
        }
    }
}
