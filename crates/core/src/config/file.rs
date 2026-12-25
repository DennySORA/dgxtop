//! The settings as they stand in `config.json`.
//!
//! The table `KEYS` alone knows it: the name of a setting, what it accepts,
//! how it is read and written. A setting the file does not name has its
//! default. A name nobody knows, one an earlier dgxtop wrote among them, is
//! skipped without a word. A value that does not fit is told, and its default
//! holds.

use std::fmt;
use std::ops::RangeInclusive;

use serde_json::{Map, Value};

use super::{INTERVAL_MS, Motion, NETWORK_ROWS, OverviewPanel, Settings, Theme, foldable};
use crate::action::Stopping;
use crate::text::sanitize_display;

/// Longest value repeated in a notice about it.
const MAX_VALUE_CHARS: usize = 60;

/// What a settings file says; by default nothing, as without one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileContents {
    pub settings: Settings,
    /// The values that do not fit, each with what holds instead.
    pub ignored: Vec<String>,
    /// An earlier dgxtop wrote the file: it names more than a save would.
    pub older: bool,
}

impl Settings {
    /// Reads a settings file.
    ///
    /// # Errors
    ///
    /// Returns the parser's error, which names the line and the column, when
    /// `text` is not a JSON object.
    pub fn from_json(text: &str) -> Result<FileContents, serde_json::Error> {
        let document: Map<String, Value> = serde_json::from_str(text)?;
        let mut settings = Self::default();
        let mut ignored = Vec::new();
        for key in &KEYS {
            let Some(value) = key.find(&document) else {
                continue;
            };
            if (key.read)(value, &mut settings).is_none() {
                ignored.push(format!(
                    "{key}: {} is not {}, so {} holds",
                    sanitize_display(&value.to_string(), MAX_VALUE_CHARS),
                    key.accepts,
                    in_words(&(key.write)(&settings)),
                ));
            }
        }
        Ok(FileContents {
            settings,
            ignored,
            older: document
                .iter()
                .any(|(section, keys)| holds_unknown(section, keys)),
        })
    }

    /// The file that keeps these settings.
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut document = Map::new();
        for key in &KEYS {
            let section = document
                .entry(key.section)
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(section) = section {
                section.insert(key.name.to_owned(), (key.write)(self));
            }
        }
        format!("{:#}\n", Value::Object(document))
    }

    /// Every setting by its name in the file, with its value in words.
    pub fn entries(&self) -> impl Iterator<Item = (String, String)> {
        KEYS.iter()
            .map(|key| (key.to_string(), in_words(&(key.write)(self))))
    }
}

/// How one setting stands in the file.
struct Key {
    section: &'static str,
    name: &'static str,
    /// What it takes, for the notice about a value that is something else.
    accepts: &'static str,
    /// Takes a value over; `None` when it does not fit, and nothing changes.
    read: fn(&Value, &mut Settings) -> Option<()>,
    write: fn(&Settings) -> Value,
}

const SWITCH: &str = "true or false";

static KEYS: [Key; 11] = [
    Key {
        section: "sampling",
        name: "interval_ms",
        accepts: "a number from 100 to 60000",
        read: |value, settings| {
            settings.interval_ms = number(value, &INTERVAL_MS)?;
            Some(())
        },
        write: |settings| settings.interval_ms.into(),
    },
    Key {
        section: "sampling",
        name: "gpu_enabled",
        accepts: SWITCH,
        read: |value, settings| {
            settings.gpu_enabled = value.as_bool()?;
            Some(())
        },
        write: |settings| settings.gpu_enabled.into(),
    },
    Key {
        section: "store",
        name: "archive_enabled",
        accepts: SWITCH,
        read: |value, settings| {
            settings.archive_enabled = value.as_bool()?;
            Some(())
        },
        write: |settings| settings.archive_enabled.into(),
    },
    // The file has three switches for the one answer of `Stopping`; read in
    // this order, one that forbids has the last word.
    Key {
        section: "actions",
        name: "allow_force",
        accepts: SWITCH,
        read: |value, settings| {
            settings.stopping = if value.as_bool()? {
                Stopping::Force
            } else {
                Stopping::Ask
            };
            Some(())
        },
        write: |settings| (settings.stopping == Stopping::Force).into(),
    },
    Key {
        section: "actions",
        name: "enabled",
        accepts: SWITCH,
        read: |value, settings| {
            if !value.as_bool()? {
                settings.stopping = Stopping::Never;
            }
            Some(())
        },
        write: |settings| (settings.stopping != Stopping::Never).into(),
    },
    Key {
        section: "actions",
        name: "read_only",
        accepts: SWITCH,
        read: |value, settings| {
            if value.as_bool()? {
                settings.stopping = Stopping::Never;
            }
            Some(())
        },
        write: |settings| (settings.stopping == Stopping::Never).into(),
    },
    Key {
        section: "viewer",
        name: "theme",
        accepts: "dark, cyan, green or amber",
        read: |value, settings| {
            settings.theme = Theme::parse(value.as_str()?)?;
            Some(())
        },
        write: |settings| settings.theme.name().into(),
    },
    Key {
        section: "viewer",
        name: "motion",
        accepts: "full, calm or off",
        read: |value, settings| {
            settings.motion = Motion::parse(value.as_str()?)?;
            Some(())
        },
        write: |settings| settings.motion.name().into(),
    },
    Key {
        section: "viewer",
        name: "enabled_modules",
        accepts: "a list of the Overview's panels",
        read: |value, settings| {
            let given = names(value)?;
            settings.panels = OverviewPanel::ALL
                .into_iter()
                .filter(|panel| given.contains(&panel.name()))
                .collect();
            Some(())
        },
        write: |settings| {
            let names = settings.panels.iter().map(|panel| panel.name());
            names.collect()
        },
    },
    Key {
        section: "viewer",
        name: "folded",
        accepts: "a list of panel names",
        read: |value, settings| {
            let given = names(value)?;
            settings.folded = foldable(|name| given.contains(&name));
            Some(())
        },
        write: |settings| settings.folded.clone().into(),
    },
    Key {
        section: "viewer",
        name: "network_max_visible",
        accepts: "a number from 1 to 20",
        read: |value, settings| {
            settings.network_max_visible = number(value, &NETWORK_ROWS)?;
            Some(())
        },
        write: |settings| settings.network_max_visible.into(),
    },
];

impl Key {
    /// Its value in `document`. Something other than a section in the place
    /// of its section is read as no value, which fits no key.
    fn find<'a>(&self, document: &'a Map<String, Value>) -> Option<&'a Value> {
        match document.get(self.section)? {
            Value::Object(section) => section.get(self.name),
            _ => Some(&Value::Null),
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.section, self.name)
    }
}

/// Whether `keys`, found as `section`, holds a name no setting has.
fn holds_unknown(section: &str, keys: &Value) -> bool {
    let known = |name: &String| {
        KEYS.iter()
            .any(|key| key.section == section && key.name == name)
    };
    keys.as_object().is_none_or(|keys| !keys.keys().all(known))
}

fn number(value: &Value, range: &RangeInclusive<u32>) -> Option<u32> {
    let number = u32::try_from(value.as_u64()?).ok()?;
    range.contains(&number).then_some(number)
}

fn names(value: &Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}

/// A value as a person writes it: `dark`, `cpu, gpu`, `none` for an empty
/// list.
fn in_words(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) if items.is_empty() => "none".to_owned(),
        Value::Array(items) => items.iter().map(in_words).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kind of file the earlier dgxtop wrote for the owner: every
    /// section it had, the values that differ from the defaults, modules
    /// and panels that are gone since.
    const EARLIER: &str = r#"{
        "schema_version": 2,
        "revision": 41,
        "sampling": {"interval_ms": 2000, "gpu_enabled": true, "read_deadline_ms": 500},
        "quality": {"switch_successes": 3, "excluded_sources": []},
        "store": {
            "raw_history_seconds": 300, "archive_enabled": true, "archive_retention_days": 14,
            "audit_retention_days": 30
        },
        "actions": {
            "enabled": true, "read_only": false, "same_uid_only": true, "allow_force": true,
            "confirmation_ttl_ms": 10000
        },
        "viewer": {
            "fps": 4, "max_sessions": 2, "theme": "amber",
            "enabled_modules": ["cpu", "gpu", "memory", "processes", "history", "sources",
                "settings", "actions"],
            "network_max_visible": 5,
            "folded": ["history.memory_pressure", "history.host_temperature", "history.power"]
        },
        "queues": {"commands": 128},
        "privacy": {"persist_full_command_line": false},
        "runtime": {"compute_workers": 2}
    }"#;

    #[test]
    fn an_earlier_file_keeps_its_values() {
        let read = Settings::from_json(EARLIER).unwrap();
        assert_eq!(read.ignored, [] as [String; 0]);
        assert!(read.older);
        assert_eq!(
            read.settings,
            Settings {
                interval_ms: 2000,
                theme: Theme::Amber,
                panels: vec![
                    OverviewPanel::Cpu,
                    OverviewPanel::Gpu,
                    OverviewPanel::Memory,
                    OverviewPanel::Processes,
                ],
                folded: vec!["history.memory_pressure", "history.host_temperature"],
                network_max_visible: 5,
                ..Settings::default()
            }
        );
        // What is saved from it says the same and holds nothing else.
        let saved = Settings::from_json(&read.settings.to_json()).unwrap();
        assert_eq!(saved.settings, read.settings);
        assert!(!saved.older && saved.ignored.is_empty());
    }

    #[test]
    fn what_a_file_does_not_name_has_its_default() {
        let read = Settings::from_json(r#"{"viewer": {"folded": []}}"#).unwrap();
        assert_eq!(
            read.settings,
            Settings {
                folded: Vec::new(),
                ..Settings::default()
            },
            "an empty list folds nothing"
        );
        assert!(!read.older && read.ignored.is_empty());
        assert_eq!(
            Settings::from_json("{}").unwrap().settings,
            Settings::default()
        );
    }

    /// Whatever forbids has the last word, as it had when each was a
    /// setting of its own.
    #[test]
    fn three_switches_of_the_file_say_how_a_process_may_be_ended() {
        for (enabled, read_only, allow_force, expected) in [
            (true, false, true, Stopping::Force),
            (true, false, false, Stopping::Ask),
            (true, true, true, Stopping::Never),
            (false, false, true, Stopping::Never),
        ] {
            let file = serde_json::json!({"actions": {
                "enabled": enabled, "read_only": read_only, "allow_force": allow_force,
            }});
            let read = Settings::from_json(&file.to_string()).unwrap();
            assert_eq!(read.settings.stopping, expected, "{file}");
            let saved = Settings::from_json(&read.settings.to_json()).unwrap();
            assert_eq!(saved.settings.stopping, expected);
        }
    }

    #[test]
    fn a_value_that_does_not_fit_is_told_and_its_default_holds() {
        let read = Settings::from_json(
            r#"{
                "sampling": {"interval_ms": 50, "gpu_enabled": "no"},
                "store": 7,
                "viewer": {"theme": "neon", "motion": "calm", "enabled_modules": [1],
                    "network_max_visible": 21}
            }"#,
        )
        .unwrap();
        assert_eq!(
            read.settings,
            Settings {
                motion: Motion::Calm,
                ..Settings::default()
            }
        );
        assert_eq!(
            read.ignored,
            [
                "sampling.interval_ms: 50 is not a number from 100 to 60000, so 1000 holds",
                "sampling.gpu_enabled: \"no\" is not true or false, so true holds",
                "store.archive_enabled: null is not true or false, so true holds",
                "viewer.theme: \"neon\" is not dark, cyan, green or amber, so dark holds",
                "viewer.enabled_modules: [1] is not a list of the Overview's panels, so cpu, gpu, \
                 memory, disk, network, processes holds",
                "viewer.network_max_visible: 21 is not a number from 1 to 20, so 3 holds",
            ]
        );
    }

    #[test]
    fn a_broken_file_is_an_error_with_its_place() {
        let error = Settings::from_json("{\n  \"viewer\": {,}\n}").unwrap_err();
        assert_eq!((error.line(), error.column()), (2, 14));
        assert!(Settings::from_json("[]").is_err());
    }

    #[test]
    fn every_setting_has_its_name_and_its_value_in_words() {
        let entries: Vec<String> = Settings::default()
            .entries()
            .map(|(name, value)| format!("{name} = {value}"))
            .collect();
        assert_eq!(
            entries,
            [
                "sampling.interval_ms = 1000",
                "sampling.gpu_enabled = true",
                "store.archive_enabled = true",
                "actions.allow_force = true",
                "actions.enabled = true",
                "actions.read_only = false",
                "viewer.theme = dark",
                "viewer.motion = full",
                "viewer.enabled_modules = cpu, gpu, memory, disk, network, processes",
                "viewer.folded = history.memory_pressure",
                "viewer.network_max_visible = 3",
            ]
        );
    }
}
