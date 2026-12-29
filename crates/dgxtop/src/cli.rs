//! Command line.

use std::path::PathBuf;

use clap::Parser;
use dgxtop_core::action::Stopping;
use dgxtop_core::commands::Setting;
use dgxtop_core::config::{INTERVAL_MS, NETWORK_ROWS, Theme};
use thiserror::Error;

/// Terminal GPU monitor for NVIDIA DGX Spark and Linux machines with NVIDIA GPUs.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "dgxtop",
    about,
    disable_version_flag = true,
    after_help = "In a pipe, into a file or with TERM=dumb the Overview is printed once, as plain text."
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is a switch of the command line"
)]
pub struct Cli {
    /// Sampling interval in seconds (0.1-60); overrides the saved value for this run only.
    #[arg(short = 'i', long, value_name = "SECONDS")]
    pub interval: Option<f64>,

    /// Leave the GPUs out of this run.
    #[arg(long)]
    pub no_gpu: bool,

    /// Colour theme for this run: dark, cyan, green or amber.
    #[arg(short = 't', long, value_name = "NAME")]
    pub theme: Option<String>,

    /// Maximum network interfaces shown (1-20); display only.
    #[arg(long, value_name = "N")]
    pub net_max: Option<u32>,

    /// Disable all process actions for this run.
    #[arg(long)]
    pub read_only: bool,

    /// Let K/F9 reach every user's processes for this run, as far as the OS allows (in a root session any process, like htop); PID 1 and dgxtop's own processes stay protected.
    #[arg(long)]
    pub any_user: bool,

    /// Absolute path of the v2 configuration file.
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    pub config: Option<PathBuf>,

    /// Absolute path of the state directory (history, log, lock).
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    pub state_dir: Option<PathBuf>,

    /// Print every setting with its value, and what in the configuration file does not fit; samples nothing, writes nothing.
    #[arg(long)]
    pub check_config: bool,

    /// Print as JSON which dgxtop this is, where its files are and what each source offers here.
    #[arg(long)]
    pub diagnostics_json: bool,

    /// Print every current metric and the GPU processes as one JSON document and exit. Reads twice within a moment, so rates have a value. It keeps nothing and runs beside a running dgxtop.
    #[arg(
        long,
        conflicts_with_all = [
            "state_dir",
            "check_config",
            "diagnostics_json",
            "version",
            "any_user",
        ]
    )]
    pub snapshot_json: bool,

    /// Print as one JSON document what went wrong with this machine (sudden stops, kernel, hardware and GPU errors, programs out of memory), with its last minutes before each and the parts to suspect, and exit. It explains itself, for a language model too, and runs beside a running dgxtop. It holds the system's own log lines: read it before you share it.
    #[arg(
        long,
        conflicts_with_all = [
            "check_config",
            "diagnostics_json",
            "snapshot_json",
            "replay",
            "version",
            "any_user",
        ]
    )]
    pub events_json: bool,

    /// Print the latest local high-frequency power readings for this boot. Does not start a recorder.
    #[arg(long, conflicts_with_all = ["check_config","diagnostics_json","events_json","incident_json","export_report","snapshot_json","replay","version","any_user"])]
    pub power_json: bool,

    /// Stream a stored problem and all available readings from six hours before through six hours after it as JSON. Use the event number from --events-json. May include private log and program details.
    #[arg(
        long,
        value_name = "NUMBER",
        conflicts_with_all = [
            "check_config",
            "diagnostics_json",
            "events_json",
            "snapshot_json",
            "replay",
            "version",
            "any_user",
        ]
    )]
    pub incident_json: Option<i64>,

    /// Write everything about this machine's errors into one package and print its path: each trouble with the system's log and dgxtop's readings around it, for a person or a language model that looks for the cause. The same as Settings, Report; it runs beside a running dgxtop.
    #[arg(
        long,
        conflicts_with_all = [
            "check_config",
            "diagnostics_json",
            "events_json",
            "incident_json",
            "snapshot_json",
            "replay",
            "version",
            "any_user",
        ]
    )]
    pub export_report: bool,

    /// With --snapshot-json: leave out what names the host, its hardware and its users, so the document can be shared: the host's name, GPU UUIDs and serial numbers, mount points and other paths, interface names, and the names and owners' login names of the GPU processes.
    #[arg(long, requires = "snapshot_json")]
    pub redact: bool,

    /// Show a recording instead of this host: simulated data, read-only, and nothing is kept.
    #[arg(long, value_name = "RECORDING")]
    pub replay: Option<PathBuf>,

    /// Print version information (add --verbose for build and runtime details).
    #[arg(short = 'V', long)]
    pub version: bool,

    /// With --version: include commit, toolchain, target, profile and SQLite runtime.
    #[arg(long, requires = "version")]
    pub verbose: bool,

    /// Internal: the child process that runs one adapter for the dgxtop that started it.
    #[arg(long, hide = true, value_name = "ADAPTER_ID")]
    pub adapter_host: Option<String>,

    /// There is no terminal to draw a screen on, so the Overview is printed
    /// once (D-185): found out, never asked for.
    #[arg(skip)]
    pub prints_a_page: bool,
}

/// Invalid command line values (reported before anything starts).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliError {
    #[error("--interval must be a finite number of seconds within 0.1..=60 (got {0})")]
    Interval(String),
    #[error("--theme must be one of dark, cyan, green, amber (got {0})")]
    Theme(String),
    #[error("--net-max must be within 1..=20 (got {0})")]
    NetMax(u32),
}

impl Cli {
    /// What the command line sets for this run, instead of the saved
    /// settings.
    ///
    /// # Errors
    ///
    /// Returns a `CliError` when a value is out of its range or not of its
    /// form.
    pub fn overrides(&self) -> Result<Vec<Setting>, CliError> {
        let mut overrides = Vec::new();
        if let Some(seconds) = self.interval {
            overrides.push(Setting::Interval(interval_seconds_to_ms(seconds)?));
        }
        if self.no_gpu {
            overrides.push(Setting::GpuEnabled(false));
        }
        if let Some(name) = &self.theme {
            let theme = Theme::parse(name).ok_or_else(|| CliError::Theme(name.clone()))?;
            overrides.push(Setting::Theme(theme));
        }
        if let Some(rows) = self.net_max {
            if !NETWORK_ROWS.contains(&rows) {
                return Err(CliError::NetMax(rows));
            }
            overrides.push(Setting::NetworkRows(rows));
        }
        if self.read_only || self.keeps_nothing() {
            overrides.push(Setting::Stopping(Stopping::Never));
        }
        if self.keeps_nothing() {
            overrides.push(Setting::ArchiveEnabled(false));
        }
        Ok(overrides)
    }

    /// Whether this run leaves nothing behind and may end no process: a
    /// recording is simulated data, and a snapshot or a printed page runs
    /// beside the monitor (D-140).
    #[must_use]
    pub const fn keeps_nothing(&self) -> bool {
        self.replay.is_some() || self.snapshot_json || self.prints_a_page
    }
}

/// An interval in whole milliseconds, when it is within its range.
fn interval_seconds_to_ms(seconds: f64) -> Result<u32, CliError> {
    let milliseconds = (seconds * 1000.0).round();
    let range = f64::from(*INTERVAL_MS.start())..=f64::from(*INTERVAL_MS.end());
    // Nothing compares with a value that is no number.
    if !range.contains(&milliseconds) {
        return Err(CliError::Interval(seconds.to_string()));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "range-checked above, so the conversion is exact"
    )]
    Ok(milliseconds as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Cli {
        let mut full = vec!["dgxtop"];
        full.extend_from_slice(arguments);
        Cli::try_parse_from(full).unwrap()
    }

    #[test]
    fn only_what_is_given_overrides_a_setting() {
        assert_eq!(parse(&[]).overrides().unwrap(), []);
        // Whom a signal may reach is the run's choice alone.
        assert!(parse(&["--any-user"]).any_user && !parse(&[]).any_user);
        assert_eq!(parse(&["--any-user"]).overrides().unwrap(), []);
        let given = parse(&[
            "--interval",
            "0.25",
            "--no-gpu",
            "--theme",
            "amber",
            "--net-max",
            "5",
            "--read-only",
        ]);
        assert_eq!(
            given.overrides().unwrap(),
            [
                Setting::Interval(250),
                Setting::GpuEnabled(false),
                Setting::Theme(Theme::Amber),
                Setting::NetworkRows(5),
                Setting::Stopping(Stopping::Never),
            ]
        );
    }

    #[test]
    fn invalid_values_are_rejected() {
        for seconds in ["0.01", "NaN", "inf", "61"] {
            assert_eq!(
                parse(&["--interval", seconds]).overrides(),
                Err(CliError::Interval(seconds.to_owned()))
            );
        }
        assert_eq!(
            parse(&["--theme", "neon"]).overrides(),
            Err(CliError::Theme("neon".to_owned()))
        );
        for rows in [0, 21] {
            assert_eq!(
                parse(&["--net-max", &rows.to_string()]).overrides(),
                Err(CliError::NetMax(rows))
            );
        }
    }

    /// Simulated data ends no process and is not kept.
    #[test]
    fn a_recording_is_read_only_and_keeps_nothing() {
        let replay = parse(&["--replay", "/tmp/recording.json"]);
        assert!(replay.keeps_nothing() && !parse(&[]).keeps_nothing());
        assert_eq!(
            replay.overrides().unwrap(),
            [
                Setting::Stopping(Stopping::Never),
                Setting::ArchiveEnabled(false),
            ]
        );
    }

    /// A snapshot takes the options for what is read and a recording, and
    /// none of another short answer's or of what is kept (D-140).
    #[test]
    fn a_snapshot_is_told_what_to_read_and_nothing_else() {
        let snapshot = parse(&["--snapshot-json", "--interval", "0.5", "--no-gpu"]);
        assert!(snapshot.keeps_nothing() && !snapshot.redact);
        assert_eq!(snapshot.overrides().unwrap()[0], Setting::Interval(500));
        for with in [
            vec!["--replay", "/tmp/recording.json"],
            vec!["--config", "/abs/config.json"],
            vec!["--redact"],
        ] {
            assert!(parse(&[&["--snapshot-json"], &with[..]].concat()).snapshot_json);
        }
        for other in [
            vec!["--state-dir", "/abs/state"],
            vec!["--check-config"],
            vec!["--diagnostics-json"],
            vec!["--version"],
            vec!["--any-user"],
        ] {
            let arguments = [&["dgxtop", "--snapshot-json"], &other[..]].concat();
            assert!(Cli::try_parse_from(arguments).is_err(), "{other:?}");
        }
        // Only its document can be made fit to share (D-145).
        assert!(Cli::try_parse_from(["dgxtop", "--redact"]).is_err());
    }

    /// The readers start this program with the option by its name.
    #[test]
    fn the_process_of_an_adapter_is_started_with_an_option_of_ours() {
        let child = parse(&[dgxtop_runtime::readers::CHILD_OPTION, "nvml"]);
        assert_eq!(child.adapter_host.as_deref(), Some("nvml"));
    }
}
