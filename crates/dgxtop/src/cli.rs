//! Command line.

use std::path::PathBuf;

use clap::{ArgGroup, Parser};
use dgxtop_core::action::Stopping;
use dgxtop_core::commands::Setting;
use dgxtop_core::config::{INTERVAL_MS, NETWORK_ROWS, Theme};
use thiserror::Error;

/// Terminal GPU monitor for NVIDIA DGX Spark and Linux machines with NVIDIA GPUs.
#[derive(Debug, Clone, Parser)]
#[command(name = "dgxtop", about, disable_version_flag = true)]
#[command(group(ArgGroup::new("import_mode").args(["dry_run", "apply"]).multiple(false)))]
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

    /// Print version, dependency, SQLite, capability and bounded health information as JSON.
    #[arg(long)]
    pub diagnostics_json: bool,

    /// Print every current metric and the GPU processes as one JSON document and exit. Reads for two sampling intervals so rates have a value, in a private temporary state: it runs beside a running dgxtop, starts no process action and keeps nothing.
    #[arg(
        long,
        conflicts_with_all = [
            "state_dir",
            "check_config",
            "diagnostics_json",
            "import_legacy",
            "version",
            "any_user",
        ]
    )]
    pub snapshot_json: bool,

    /// With --snapshot-json: leave out what names the host, its hardware and its users, so the document can be shared: the host's name, GPU UUIDs and serial numbers, mount points and other paths, interface names, and the names and owners' login names of the GPU processes.
    #[arg(long, requires = "snapshot_json")]
    pub redact: bool,

    /// Import a legacy (v1) configuration file; requires --dry-run or --apply.
    #[arg(long, value_name = "PATH", requires = "import_mode")]
    pub import_legacy: Option<PathBuf>,

    /// With --import-legacy: show the complete mapping without writing.
    #[arg(long, requires = "import_legacy")]
    pub dry_run: bool,

    /// With --import-legacy: write the mapped v2 configuration (refuses to overwrite an existing v2 file).
    #[arg(long, requires = "import_legacy")]
    pub apply: bool,

    /// Run against a replay fixture (simulated data only, read-only, separate temporary state).
    #[arg(long, value_name = "FIXTURE")]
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
        if self.read_only || self.keeps_private_state() {
            overrides.push(Setting::Stopping(Stopping::Never));
        }
        Ok(overrides)
    }

    /// Whether this run keeps its state in a private temporary root and
    /// may start no process action: a replay's data is simulated, and a
    /// snapshot runs beside the monitor and keeps nothing (D-140).
    #[must_use]
    pub const fn keeps_private_state(&self) -> bool {
        self.replay.is_some() || self.snapshot_json
    }
}

/// An interval in whole milliseconds, when it is within its range.
pub(crate) fn interval_seconds_to_ms(seconds: f64) -> Result<u32, CliError> {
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

    #[test]
    fn the_removed_log_level_flag_is_refused() {
        // D-93: the log file has no level filter, so the flag is gone.
        for level in ["warn", "debug", "trace"] {
            assert!(Cli::try_parse_from(["dgxtop", "--log-level", level]).is_err());
        }
    }

    #[test]
    fn replay_forces_read_only() {
        let replay = parse(&["--replay", "/tmp/fixture.json"]);
        assert_eq!(
            replay.overrides().unwrap(),
            [Setting::Stopping(Stopping::Never)]
        );
    }

    /// A snapshot starts no process action and keeps a state of its own
    /// (D-140); it takes the sampling flags and a replay's fixture, and
    /// none of the flags of another one-shot mode or of a kept state.
    #[test]
    fn a_snapshot_is_read_only_in_a_private_state() {
        let snapshot = parse(&["--snapshot-json", "--interval", "0.5", "--no-gpu"]);
        assert!(snapshot.snapshot_json && snapshot.keeps_private_state());
        assert_eq!(
            snapshot.overrides().unwrap(),
            [
                Setting::Interval(500),
                Setting::GpuEnabled(false),
                Setting::Stopping(Stopping::Never),
            ]
        );
        assert!(parse(&["--snapshot-json", "--replay", "/tmp/fixture.json"]).snapshot_json);
        assert!(parse(&["--snapshot-json", "--config", "/abs/config.json"]).snapshot_json);
        assert!(!parse(&[]).keeps_private_state());
        // A redacted document is a snapshot's (D-145): the flag alone is
        // refused.
        assert!(!snapshot.redact);
        assert!(parse(&["--snapshot-json", "--redact"]).redact);
        assert!(Cli::try_parse_from(["dgxtop", "--redact"]).is_err());
        for other in [
            vec!["--state-dir", "/abs/state"],
            vec!["--check-config"],
            vec!["--diagnostics-json"],
            vec!["--version"],
            vec!["--any-user"],
            vec!["--import-legacy", "/abs/legacy.json", "--dry-run"],
        ] {
            let mut arguments = vec!["dgxtop", "--snapshot-json"];
            arguments.extend(&other);
            assert!(Cli::try_parse_from(arguments).is_err(), "{other:?}");
        }
    }
}
