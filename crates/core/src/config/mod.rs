//! What somebody can set. [`Settings`] is all of it, and `file` knows how it
//! stands in `config.json`.

use std::ops::RangeInclusive;

use serde::Serialize;

use crate::action::Stopping;
use crate::commands::Setting;

mod file;

pub use file::FileContents;

/// The panels that can be folded away (D-114).
///
/// The Overview's two that stand side by side, the Overview History's, the
/// memory panel's stall pressure strips among them (D-144), and the GPU
/// History's (D-148).
pub const FOLDABLE_PANELS: [&str; 13] = [
    "disk",
    "network",
    "history.cpu",
    "history.memory",
    "history.memory_pressure",
    "history.host_temperature",
    "history.host_power",
    "history.disk",
    "history.network",
    "history.gpu_utilization",
    "history.gpu_memory",
    "history.gpu_thermal",
    "history.gpu_power",
];

/// Milliseconds between two readings.
pub const INTERVAL_MS: RangeInclusive<u32> = 100..=60_000;
/// Network interfaces shown at most.
pub const NETWORK_ROWS: RangeInclusive<u32> = 1..=20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Cyan,
    Green,
    Amber,
}

impl Theme {
    pub const ALL: [Self; 4] = [Self::Dark, Self::Cyan, Self::Green, Self::Amber];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Cyan => "cyan",
            Self::Green => "green",
            Self::Amber => "amber",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| theme.name() == name)
    }
}

/// A panel of the Overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverviewPanel {
    Cpu,
    Gpu,
    Memory,
    Disk,
    Network,
    Processes,
}

impl OverviewPanel {
    pub const ALL: [Self; 6] = [
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Disk,
        Self::Network,
        Self::Processes,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Memory => "memory",
            Self::Disk => "disk",
            Self::Network => "network",
            Self::Processes => "processes",
        }
    }
}

/// How much moves on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Full,
    /// What tells something moves, what decorates does not.
    Calm,
    Off,
}

impl Motion {
    pub const ALL: [Self; 3] = [Self::Full, Self::Calm, Self::Off];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Calm => "calm",
            Self::Off => "off",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|motion| motion.name() == name)
    }
}

/// Everything somebody can set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Settings {
    /// Milliseconds between two readings.
    pub interval_ms: u32,
    /// The GPUs are read.
    pub gpu_enabled: bool,
    /// The histories are kept on disk.
    pub archive_enabled: bool,
    pub stopping: Stopping,
    pub theme: Theme,
    pub motion: Motion,
    /// The panels the Overview shows, in the order of
    /// [`OverviewPanel::ALL`].
    pub panels: Vec<OverviewPanel>,
    /// The panels folded away: names of [`FOLDABLE_PANELS`], in their order.
    pub folded: Vec<&'static str>,
    /// Network interfaces shown at most.
    pub network_max_visible: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_ms: 1000,
            gpu_enabled: true,
            archive_enabled: true,
            stopping: Stopping::Force,
            theme: Theme::Dark,
            motion: Motion::Full,
            panels: OverviewPanel::ALL.to_vec(),
            // Flat lines on a host with memory to spare, a key away.
            folded: vec!["history.memory_pressure"],
            network_max_visible: 3,
        }
    }
}

impl Settings {
    /// Whether the Overview shows `panel`.
    #[must_use]
    pub fn shows(&self, panel: OverviewPanel) -> bool {
        self.panels.contains(&panel)
    }

    /// Whether the panel `name` is folded away.
    #[must_use]
    pub fn folds(&self, name: &str) -> bool {
        self.folded.contains(&name)
    }

    /// Changes one setting. A number beyond its range stops at the end of
    /// it, and a name nobody knows changes nothing.
    pub fn set(&mut self, setting: &Setting) {
        match setting {
            Setting::Interval(interval_ms) => {
                self.interval_ms = within(*interval_ms, &INTERVAL_MS);
            }
            Setting::GpuEnabled(enabled) => self.gpu_enabled = *enabled,
            Setting::ArchiveEnabled(enabled) => self.archive_enabled = *enabled,
            Setting::Stopping(stopping) => self.stopping = *stopping,
            Setting::Theme(theme) => self.theme = *theme,
            Setting::Motion(motion) => self.motion = *motion,
            Setting::Panel(changed, on) => {
                let mut panels = OverviewPanel::ALL.to_vec();
                panels.retain(|panel| {
                    if panel == changed {
                        *on
                    } else {
                        self.shows(*panel)
                    }
                });
                self.panels = panels;
            }
            Setting::Folded(panels) => {
                self.folded = foldable(|name| panels.contains(&name));
            }
            Setting::NetworkRows(rows) => {
                self.network_max_visible = within(*rows, &NETWORK_ROWS);
            }
        }
    }
}

/// The settings the command line holds for this run. They count instead of
/// the saved ones and are never saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is a switch of the command line"
)]
pub struct HeldByCommandLine {
    pub interval_ms: bool,
    pub gpu_enabled: bool,
    pub theme: bool,
    pub network_max_visible: bool,
    pub stopping: bool,
    /// Signals reach every user's processes: a choice of the run that no
    /// file keeps.
    pub any_user: bool,
}

impl HeldByCommandLine {
    /// The flag of `setting`, when an option exists for it.
    pub const fn flag(&mut self, setting: &Setting) -> Option<&mut bool> {
        match setting {
            Setting::Interval(_) => Some(&mut self.interval_ms),
            Setting::GpuEnabled(_) => Some(&mut self.gpu_enabled),
            Setting::Theme(_) => Some(&mut self.theme),
            Setting::NetworkRows(_) => Some(&mut self.network_max_visible),
            Setting::Stopping(_) => Some(&mut self.stopping),
            Setting::ArchiveEnabled(_)
            | Setting::Motion(_)
            | Setting::Panel(..)
            | Setting::Folded(_) => None,
        }
    }
}

fn within(number: u32, range: &RangeInclusive<u32>) -> u32 {
    number.clamp(*range.start(), *range.end())
}

/// The `wanted` ones of [`FOLDABLE_PANELS`], in their order.
fn foldable(wanted: impl Fn(&str) -> bool) -> Vec<&'static str> {
    let panels = FOLDABLE_PANELS.into_iter();
    panels.filter(|name| wanted(name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_setting_stays_in_its_range_and_its_list_in_order() {
        let mut settings = Settings::default();
        for setting in [
            Setting::Interval(10),
            Setting::NetworkRows(0),
            Setting::GpuEnabled(false),
            Setting::ArchiveEnabled(false),
            Setting::Stopping(Stopping::Ask),
            Setting::Theme(Theme::Green),
            Setting::Motion(Motion::Off),
            Setting::Folded(vec!["network", "disk", "acme"]),
            Setting::Panel(OverviewPanel::Gpu, false),
            Setting::Panel(OverviewPanel::Cpu, false),
            Setting::Panel(OverviewPanel::Cpu, true),
        ] {
            settings.set(&setting);
        }
        assert_eq!(
            settings,
            Settings {
                interval_ms: 100,
                gpu_enabled: false,
                archive_enabled: false,
                stopping: Stopping::Ask,
                theme: Theme::Green,
                motion: Motion::Off,
                panels: vec![
                    OverviewPanel::Cpu,
                    OverviewPanel::Memory,
                    OverviewPanel::Disk,
                    OverviewPanel::Network,
                    OverviewPanel::Processes,
                ],
                folded: vec!["disk", "network"],
                network_max_visible: 1,
            }
        );
    }
}
