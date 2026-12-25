//! `--import-legacy`: takes the settings of dgxtop 1 over, whose file was a
//! flat list of names and values.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use dgxtop_core::config::{FileContents, Settings};
use dgxtop_store::settings::{Previous, SettingsFile};
use serde_json::{Map, Value};

use crate::cli::{Cli, interval_seconds_to_ms};
use crate::modes::{EXIT_FAILURE, fail, print_stdout};
use crate::startup;

const INTERVAL: &str = "update_interval_secs";
/// The settings of dgxtop 1 that are still there: name, section and name now.
const TAKEN_OVER: [(&str, &str, &str); 4] = [
    (INTERVAL, "sampling", "interval_ms"),
    ("gpu_enabled", "sampling", "gpu_enabled"),
    ("color_theme", "viewer", "theme"),
    ("network_max_visible", "viewer", "network_max_visible"),
];

/// `--import-legacy <path> --dry-run|--apply`.
pub fn import(cli: &Cli, legacy: &Path) -> ExitCode {
    match take_over(cli, legacy) {
        Ok(report) => print_stdout(&report),
        Err(message) => fail(EXIT_FAILURE, &message),
    }
}

fn take_over(cli: &Cli, legacy: &Path) -> Result<String, String> {
    let paths = startup::resolve_paths(cli, None).map_err(|error| error.to_string())?;
    let file = paths.config_file;
    let read = fs::read_to_string(legacy).and_then(|text| Ok(translated(&text)?));
    let (contents, mut report) = read.map_err(|error| format!("{}: {error}", legacy.display()))?;
    for ignored in &contents.ignored {
        writeln!(report, "note: {ignored}").unwrap_or_default();
    }
    if cli.apply {
        if fs::symlink_metadata(&file).is_ok() {
            return Err(format!("{} exists and is not replaced", file.display()));
        }
        SettingsFile::new(file.clone(), Previous::Replaceable)
            .save(&contents.settings)
            .map_err(|error: io::Error| format!("{}: {error}", file.display()))?;
        writeln!(report, "written: {}", file.display()).unwrap_or_default();
    } else {
        report.push_str("dry run: nothing was written; --apply writes the settings\n");
    }
    Ok(report)
}

/// The settings that say the same as the file of dgxtop 1, and a line for
/// each of its values: where it went.
fn translated(text: &str) -> Result<(FileContents, String), serde_json::Error> {
    let legacy: Map<String, Value> = serde_json::from_str(text)?;
    let mut document = Map::new();
    let mut report = String::new();
    for (name, value) in &legacy {
        let now = TAKEN_OVER.iter().find(|(earlier, ..)| earlier == name);
        let Some((_, section, key)) = now else {
            writeln!(report, "{name} = {value} -> no such setting any more").unwrap_or_default();
            continue;
        };
        let milliseconds = (*name == INTERVAL)
            .then(|| interval_seconds_to_ms(value.as_f64()?).ok())
            .flatten();
        let translated = milliseconds.map_or_else(|| value.clone(), Value::from);
        writeln!(report, "{name} = {value} -> {section}.{key} = {translated}").unwrap_or_default();
        let section = document
            .entry(*section)
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(section) = section {
            section.insert((*key).to_owned(), translated);
        }
    }
    let contents = Settings::from_json(&Value::Object(document).to_string())?;
    Ok((contents, report))
}

#[cfg(test)]
mod tests {
    use dgxtop_core::config::Theme;

    use super::*;

    #[test]
    fn what_is_still_there_is_taken_over_and_the_rest_is_told() {
        let (contents, report) = translated(
            r#"{"update_interval_secs": 0.5, "color_theme": "green", "gpu_enabled": false,
                "redline_threshold": 85.0, "network_max_visible": 40}"#,
        )
        .unwrap();
        assert_eq!(
            contents.settings,
            Settings {
                interval_ms: 500,
                theme: Theme::Green,
                gpu_enabled: false,
                ..Settings::default()
            }
        );
        assert_eq!(contents.ignored.len(), 1, "forty rows are too many");
        for line in [
            "update_interval_secs = 0.5 -> sampling.interval_ms = 500",
            "color_theme = \"green\" -> viewer.theme = \"green\"",
            "redline_threshold = 85.0 -> no such setting any more",
        ] {
            assert!(report.lines().any(|told| told == line), "{report}");
        }
        assert!(translated("[]").is_err());
    }
}
