//! What somebody can set. [`Settings`] is all of it, and `file` knows how it
//! stands in `config.json`.

use std::ops::RangeInclusive;

use serde::Serialize;

use crate::action::ActionRules;
use crate::commands::Setting;
use crate::view::FOLDABLE_PANELS;

mod file;

pub use file::FileContents;

/// The modules of the screen, in their order.
pub const BUILTIN_MODULES: [&str; 8] = [
    "cpu",
    "gpu",
    "memory",
    "disk",
    "network",
    "processes",
    "history",
    "settings",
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
    pub actions: ActionRules,
    pub theme: Theme,
    pub motion: Motion,
    /// The modules that show: names of [`BUILTIN_MODULES`], in their order.
    pub enabled_modules: Vec<String>,
    /// The panels folded away: names of [`FOLDABLE_PANELS`], in their order.
    pub folded: Vec<String>,
    /// Network interfaces shown at most.
    pub network_max_visible: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_ms: 1000,
            gpu_enabled: true,
            archive_enabled: true,
            actions: ActionRules {
                enabled: true,
                read_only: false,
                allow_force: true,
            },
            theme: Theme::Dark,
            motion: Motion::Full,
            enabled_modules: BUILTIN_MODULES.map(str::to_owned).to_vec(),
            // Flat lines on a host with memory to spare, a key away.
            folded: vec!["history.memory_pressure".to_owned()],
            network_max_visible: 3,
        }
    }
}

impl Settings {
    /// Whether the module `name` shows.
    #[must_use]
    pub fn shows(&self, name: &str) -> bool {
        self.enabled_modules.iter().any(|module| module == name)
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
            Setting::ActionsEnabled(enabled) => self.actions.enabled = *enabled,
            Setting::ReadOnly(read_only) => self.actions.read_only = *read_only,
            Setting::AllowForce(allowed) => self.actions.allow_force = *allowed,
            Setting::Theme(theme) => self.theme = *theme,
            Setting::Motion(motion) => self.motion = *motion,
            Setting::Module { id, shown } => {
                self.enabled_modules = known_names(&BUILTIN_MODULES, |name| {
                    if name == id.as_str() {
                        *shown
                    } else {
                        self.shows(name)
                    }
                });
            }
            Setting::Folded(panels) => {
                self.folded = known_names(&FOLDABLE_PANELS, |name| {
                    panels.iter().any(|panel| panel == name)
                });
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
    pub read_only: bool,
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
            Setting::ReadOnly(_) => Some(&mut self.read_only),
            Setting::ArchiveEnabled(_)
            | Setting::ActionsEnabled(_)
            | Setting::AllowForce(_)
            | Setting::Motion(_)
            | Setting::Module { .. }
            | Setting::Folded(_) => None,
        }
    }
}

fn within(number: u32, range: &RangeInclusive<u32>) -> u32 {
    number.clamp(*range.start(), *range.end())
}

/// The `wanted` ones of `known`, in the order of `known`.
fn known_names(known: &[&str], wanted: impl Fn(&str) -> bool) -> Vec<String> {
    known
        .iter()
        .filter(|name| wanted(name))
        .map(|name| (*name).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::ModuleId;

    #[test]
    fn a_changed_setting_stays_in_its_range_and_its_list_in_order() {
        let module = |id: &str, shown| Setting::Module {
            id: ModuleId::new(id).unwrap(),
            shown,
        };
        let mut settings = Settings::default();
        for setting in [
            Setting::Interval(10),
            Setting::NetworkRows(0),
            Setting::GpuEnabled(false),
            Setting::ArchiveEnabled(false),
            Setting::ActionsEnabled(false),
            Setting::ReadOnly(true),
            Setting::AllowForce(false),
            Setting::Theme(Theme::Green),
            Setting::Motion(Motion::Off),
            Setting::Folded(vec!["network".into(), "disk".into(), "acme".into()]),
            module("gpu", false),
            module("cpu", false),
            module("cpu", true),
            module("acme", true),
        ] {
            settings.set(&setting);
        }
        assert_eq!(
            settings,
            Settings {
                interval_ms: 100,
                gpu_enabled: false,
                archive_enabled: false,
                actions: ActionRules {
                    enabled: false,
                    read_only: true,
                    allow_force: false,
                },
                theme: Theme::Green,
                motion: Motion::Off,
                enabled_modules: [
                    "cpu",
                    "memory",
                    "disk",
                    "network",
                    "processes",
                    "history",
                    "settings"
                ]
                .map(str::to_owned)
                .to_vec(),
                folded: vec!["disk".to_owned(), "network".to_owned()],
                network_max_visible: 1,
            }
        );
    }
}
