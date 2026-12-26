//! What can be set, in plain words: every setting with the values it takes
//! and what the one it has does.

use dgxtop_core::action::Stopping;
use dgxtop_core::commands::Setting;
use dgxtop_core::config::{
    HeldByCommandLine, Motion, NETWORK_ROWS, OverviewPanel, Settings, Theme,
};
use ratatui::style::Color;

use crate::format::format_interval_ms;
use crate::theme::ThemePalette;
use crate::views::panel_title;

/// How often readings may be taken, in milliseconds.
const INTERVALS_MS: [u32; 11] = [
    100, 200, 250, 500, 1000, 2000, 3000, 5000, 10_000, 30_000, 60_000,
];

/// A setting of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Theme,
    Motion,
    Interval,
    Gpus,
    History,
    Stopping,
    Panel(OverviewPanel),
    NetworkRows,
}

/// A row of the form: a setting, or something that is done from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    Field(Field),
    /// Writes the package about the machine's errors (D-184).
    Export,
}

impl Entry {
    /// Every row, in the order of the form.
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        let fields = Field::all().map(Self::Field);
        fields.chain(std::iter::once(Self::Export))
    }
}

/// The settings that belong together, under a heading.
pub(super) struct Group {
    pub heading: &'static str,
    pub fields: &'static [Field],
}

/// The form from its top to its end.
pub(super) const GROUPS: [Group; 4] = [
    Group {
        heading: "Screen",
        fields: &[Field::Theme, Field::Motion],
    },
    Group {
        heading: "Readings",
        fields: &[Field::Interval, Field::Gpus, Field::History],
    },
    Group {
        heading: "Processes",
        fields: &[Field::Stopping],
    },
    Group {
        heading: "Overview",
        fields: &[
            Field::Panel(OverviewPanel::Cpu),
            Field::Panel(OverviewPanel::Memory),
            Field::Panel(OverviewPanel::Gpu),
            Field::Panel(OverviewPanel::Disk),
            Field::Panel(OverviewPanel::Network),
            Field::NetworkRows,
            Field::Panel(OverviewPanel::Processes),
        ],
    },
];

/// One of the values a setting takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Value {
    pub text: String,
    pub sets: Setting,
    /// The setting has it.
    pub chosen: bool,
    /// A color of its own.
    pub color: Option<Color>,
}

impl Value {
    fn new(text: impl Into<String>, sets: Setting, chosen: bool) -> Self {
        Self {
            text: text.into(),
            sets,
            chosen,
            color: None,
        }
    }
}

/// `yes` and `no`, the values of a switch that is `on` or not.
fn switch([yes, no]: [&str; 2], on: bool, sets: impl Fn(bool) -> Setting) -> Vec<Value> {
    vec![
        Value::new(yes, sets(true), on),
        Value::new(no, sets(false), !on),
    ]
}

impl Field {
    /// Every setting, in the order of the form.
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        GROUPS.iter().flat_map(|group| group.fields).copied()
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::Motion => "Motion",
            Self::Interval => "Read every",
            Self::Gpus => "GPUs",
            Self::History => "History on disk",
            Self::Stopping => "End processes",
            Self::Panel(panel) => panel_title(panel),
            Self::NetworkRows => "Interfaces",
        }
    }

    /// The light behind its value: no two settings share one.
    pub(super) const fn light(self) -> &'static str {
        match self {
            Self::Panel(panel) => panel.name(),
            _ => self.name(),
        }
    }

    /// Whether its values are steps of a scale rather than names to choose
    /// from.
    pub(super) const fn is_scale(self) -> bool {
        matches!(self, Self::Interval | Self::NetworkRows)
    }

    /// The values it takes, in order.
    pub(super) fn values(self, settings: &Settings) -> Vec<Value> {
        match self {
            Self::Theme => Theme::ALL
                .map(|theme| Value {
                    color: Some(ThemePalette::for_theme(theme).primary),
                    ..Value::new(theme.name(), Setting::Theme(theme), theme == settings.theme)
                })
                .to_vec(),
            Self::Motion => Motion::ALL
                .map(|motion| {
                    let chosen = motion == settings.motion;
                    Value::new(motion.name(), Setting::Motion(motion), chosen)
                })
                .to_vec(),
            Self::Interval => INTERVALS_MS
                .map(|interval| {
                    let chosen = interval == settings.interval_ms;
                    Value::new(
                        format_interval_ms(interval),
                        Setting::Interval(interval),
                        chosen,
                    )
                })
                .to_vec(),
            Self::Gpus => switch(["on", "off"], settings.gpu_enabled, Setting::GpuEnabled),
            Self::History => switch(
                ["on", "off"],
                settings.archive_enabled,
                Setting::ArchiveEnabled,
            ),
            Self::Stopping => [
                ("never", Stopping::Never),
                ("ask", Stopping::Ask),
                ("force", Stopping::Force),
            ]
            .map(|(name, stopping)| {
                let chosen = stopping == settings.stopping;
                Value::new(name, Setting::Stopping(stopping), chosen)
            })
            .to_vec(),
            Self::Panel(panel) => switch(["shown", "hidden"], settings.shows(panel), |shown| {
                Setting::Panel(panel, shown)
            }),
            Self::NetworkRows => NETWORK_ROWS
                .map(|rows| {
                    let chosen = rows == settings.network_max_visible;
                    Value::new(rows.to_string(), Setting::NetworkRows(rows), chosen)
                })
                .collect(),
        }
    }

    /// The value it has, in words.
    pub(super) fn value(self, settings: &Settings) -> String {
        if self == Self::Interval {
            // The file may name one between two steps.
            return format_interval_ms(settings.interval_ms);
        }
        let values = self.values(settings).into_iter();
        let mut chosen = values.filter(|value| value.chosen);
        chosen.next().map_or_else(String::new, |value| value.text)
    }

    /// The value beside the one it has; none beyond the ends.
    pub(crate) fn beside(self, settings: &Settings, forward: bool) -> Option<Setting> {
        if self == Self::Interval {
            let now = settings.interval_ms;
            let mut steps = INTERVALS_MS.into_iter();
            let step = if forward {
                steps.find(|step| *step > now)
            } else {
                steps.rfind(|step| *step < now)
            };
            return step.map(Setting::Interval);
        }
        let mut values = self.values(settings);
        let at = values.iter().position(|value| value.chosen)?;
        let next = if forward { at + 1 } else { at.checked_sub(1)? };
        (next < values.len()).then(|| values.swap_remove(next).sets)
    }

    /// The value after the one it has, the first after the last.
    pub(crate) fn next(self, settings: &Settings) -> Option<Setting> {
        let next = self.beside(settings, true);
        next.or_else(|| {
            let first = self.values(settings).into_iter().next();
            first.map(|value| value.sets)
        })
    }

    /// Whether an option of the command line set it for this run.
    pub(super) const fn is_held(self, held: HeldByCommandLine) -> bool {
        match self {
            Self::Theme => held.theme,
            Self::Interval => held.interval_ms,
            Self::Gpus => held.gpu_enabled,
            Self::Stopping => held.stopping,
            Self::NetworkRows => held.network_max_visible,
            Self::Motion | Self::History | Self::Panel(_) => false,
        }
    }

    /// What the value it has does.
    pub(super) const fn tells(self, settings: &Settings) -> &'static str {
        match self {
            Self::Theme => "the colors of the whole screen",
            Self::Motion => match settings.motion {
                Motion::Full => "values glide to their place, lights drift while you watch",
                Motion::Calm => "values glide, lights stand still: less to draw and to send",
                Motion::Off => "nothing moves: every reading stands at its place at once",
            },
            Self::Interval => "how often everything is read; a shorter time takes more CPU",
            Self::Gpus => {
                if settings.gpu_enabled {
                    "read through NVIDIA's driver"
                } else {
                    "the driver is left alone: no GPU values, no GPU processes"
                }
            }
            Self::History => {
                if settings.archive_enabled {
                    "the histories outlive this run; a change counts from the next start"
                } else {
                    "the histories end with their run; a change counts from the next start"
                }
            }
            Self::Stopping => match settings.stopping {
                Stopping::Never => "read-only: K and F9 end nothing",
                Stopping::Ask => "K asks a process to end (SIGTERM), F9 does nothing",
                Stopping::Force => "K asks a process to end (SIGTERM), F9 ends it (SIGKILL)",
            },
            Self::Panel(panel) => match panel {
                OverviewPanel::Cpu => {
                    "load, clock, temperature and stall pressure; c opens the cores"
                }
                OverviewPanel::Gpu => "utilization, memory, temperature and power of every GPU",
                OverviewPanel::Memory => "RAM and swap, and what the GPU processes hold of it",
                OverviewPanel::Disk => "rates and room of every disk that holds a filesystem",
                OverviewPanel::Network => "rates and errors of the interfaces",
                OverviewPanel::Processes => "the processes that use a GPU, which K and F9 end",
            },
            Self::NetworkRows => "at most this many in the Network panel, the busiest first",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever is set, each setting has exactly one value, and going on
    /// from it reaches every other.
    #[test]
    fn every_value_can_be_reached() {
        for field in Field::all() {
            let mut settings = Settings::default();
            let count = field.values(&settings).len();
            let mut seen = Vec::new();
            for _ in 0..count {
                let values = field.values(&settings);
                let chosen: Vec<&Value> = values.iter().filter(|value| value.chosen).collect();
                assert_eq!(chosen.len(), 1, "{field:?}: {values:?}");
                assert_eq!(chosen[0].text, field.value(&settings));
                assert_ne!(field.tells(&settings), "");
                assert!(!seen.contains(&chosen[0].text), "{field:?}: {seen:?}");
                seen.push(chosen[0].text.clone());
                settings.set(&field.next(&settings).unwrap());
            }
            assert_eq!(seen.len(), count);
        }
    }

    #[test]
    fn a_scale_ends_at_both_ends() {
        let at = |interval_ms| Settings {
            interval_ms,
            ..Settings::default()
        };
        let beside = |interval_ms, forward| Field::Interval.beside(&at(interval_ms), forward);
        assert_eq!(beside(1000, false), Some(Setting::Interval(500)));
        // One the file names between two steps leads to either.
        assert_eq!(beside(1500, false), Some(Setting::Interval(1000)));
        assert_eq!(beside(1500, true), Some(Setting::Interval(2000)));
        assert_eq!(Field::Interval.value(&at(1500)), "1.5 s");
        assert_eq!(beside(100, false), None);
        assert_eq!(beside(60_000, true), None);
        assert_eq!(
            Field::Interval.next(&at(60_000)),
            Some(Setting::Interval(100))
        );
    }

    #[test]
    fn every_panel_has_a_row_and_every_row_a_light_of_its_own() {
        for panel in OverviewPanel::ALL {
            assert!(Field::all().any(|field| field == Field::Panel(panel)));
        }
        let mut lights: Vec<&str> = Field::all().map(Field::light).collect();
        lights.sort_unstable();
        lights.dedup();
        assert_eq!(lights.len(), Field::all().count());
    }
}
