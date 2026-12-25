//! Complete v2 configuration (`contracts/config.schema.json`) and its semantic
//! validation.
//!
//! Every field is required and unknown keys are rejected, except the
//! retired keys ([`RETIRED_KEYS`]) an earlier version wrote: those are
//! accepted with any value, ignored and never written back (D-88, D-90).
//! The REF workload's configuration, `contracts/examples/config.reference.json`,
//! is embedded verbatim ([`Config::reference`]). The built-in defaults are
//! that document with the owner's decisions applied ([`Config::defaults`]:
//! the history archive on, D-51; SIGKILL allowed, D-71).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::budget::{MIB, Partition, PartitionLimits};
use crate::identity::{MetricKey, SourceId};
use crate::num::ToF64Lossy;

/// The embedded configuration document of the REF workload.
pub const REFERENCE_CONFIG_JSON: &str =
    include_str!("../../../contracts/examples/config.reference.json");

/// Current configuration schema version.
pub const CONFIG_SCHEMA_VERSION: u32 = 2;

/// Upper bound of `revision` (schema maximum); reaching it requires migration.
pub const MAX_CONFIG_REVISION: u32 = 2_147_483_647;

/// Command payload limit (also bounds a full `ReplaceConfig` candidate).
pub const MAX_COMMAND_BYTES: u64 = 64 * 1024;

/// Smallest acceptable effective per-command cap (fits a full config candidate).
pub const MIN_COMMAND_BYTES: u64 = 8 * 1024;

/// The built-in display modules, in registration order.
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

/// A configuration key an earlier version wrote that this one ignores,
/// with the decision that retired it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetiredConfigKey {
    pub path: &'static str,
    pub decision: &'static str,
}

/// Configuration keys an earlier version wrote that this one ignores.
pub const RETIRED_KEYS: [RetiredConfigKey; 4] = [
    // Nothing retains raw candidates since D-84.
    RetiredConfigKey {
        path: "store.raw_candidate_seconds",
        decision: "D-88",
    },
    // The bounded query engine they capped is removed.
    RetiredConfigKey {
        path: "store.max_query_scan_records",
        decision: "D-90",
    },
    RetiredConfigKey {
        path: "runtime.max_history_result_bytes",
        decision: "D-90",
    },
    // Level colors run from green at 0 % to red at 100 % since D-104.
    RetiredConfigKey {
        path: "viewer.redline_threshold_percent",
        decision: "D-105",
    },
];

/// The decision that retired `path`, if it is a retired key.
#[must_use]
pub fn retired_by(path: &str) -> Option<&'static str> {
    RETIRED_KEYS
        .iter()
        .find(|retired| retired.path == path)
        .map(|retired| retired.decision)
}

/// Module ids of removed views a configuration may still enable (the REF
/// configuration does): accepted and ignored, never listed
/// or toggled (D-91).
pub const RETIRED_MODULES: [&str; 2] = ["sources", "actions"];

/// Whether `module` may appear in `viewer.enabled_modules`: a built-in or
/// a retired module (D-91).
#[must_use]
pub fn is_known_module(module: &str) -> bool {
    BUILTIN_MODULES.contains(&module) || RETIRED_MODULES.contains(&module)
}

/// Removes the retired keys ([`RETIRED_KEYS`]) from a configuration
/// document, so it compares with what this version writes (D-88).
pub fn remove_retired_keys(document: &mut serde_json::Value) {
    for retired in RETIRED_KEYS {
        let Some((section, key)) = retired.path.split_once('.') else {
            continue;
        };
        if let Some(section) = document
            .get_mut(section)
            .and_then(serde_json::Value::as_object_mut)
        {
            section.remove(key);
        }
    }
}

/// A retired key's slot in its section.
///
/// Whatever value a document holds is read and dropped, only that it was
/// there is kept, so a configuration equals itself with or without it and
/// saving leaves it out (D-88).
#[derive(Debug, Clone, Copy, Default)]
pub struct RetiredKey {
    present: bool,
}

impl PartialEq for RetiredKey {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for RetiredKey {}

impl<'de> Deserialize<'de> for RetiredKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(deserializer)?;
        Ok(Self { present: true })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub revision: u32,
    pub sampling: SamplingConfig,
    pub quality: QualityConfig,
    pub store: StoreConfig,
    pub actions: ActionsConfig,
    pub viewer: ViewerConfig,
    pub queues: QueuesConfig,
    pub privacy: PrivacyConfig,
    pub runtime: RuntimeConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplingConfig {
    pub interval_ms: u32,
    pub discovery_interval_ms: u32,
    pub read_deadline_ms: u32,
    pub stale_factor: u32,
    pub max_adapters: u32,
    pub failure_threshold: u32,
    pub max_backoff_ms: u32,
    pub gpu_enabled: bool,
    pub capacity_interval_ms: u32,
    pub slow_health_interval_ms: u32,
    pub unsupported_probe_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityConfig {
    pub switch_successes: u32,
    pub switch_min_hold_ms: u32,
    pub temperature_disagreement_deg_c: f64,
    pub alignment_tolerance_ms: u32,
    pub allow_suspect_as_canonical: bool,
    pub excluded_sources: Vec<SourceId>,
    pub pinned_sources: Vec<PinnedSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedSource {
    pub key: MetricKey,
    pub source_id: SourceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreConfig {
    /// Retired (D-88): nothing retains raw candidates since D-84.
    #[serde(default, rename = "raw_candidate_seconds", skip_serializing)]
    retired_raw_candidate_seconds: RetiredKey,
    pub raw_history_seconds: u32,
    pub aggregate_seconds: u32,
    pub aggregate_retention_hours: u32,
    pub memory_limit_mib: u32,
    pub max_series: u32,
    pub max_sources: u32,
    pub max_candidates_per_series: u32,
    pub max_history_points: u32,
    pub archive_enabled: bool,
    /// Whether the Process History is kept on disk (D-80, a contract
    /// extension); unset follows `archive_enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_history_enabled: Option<bool>,
    pub archive_retention_days: u32,
    pub archive_limit_mib: u32,
    pub audit_retention_days: u32,
    pub audit_limit_mib: u32,
    pub max_processes: u32,
    pub max_process_gpu_links: u32,
    /// Retired (D-90): the query engine it bounded is removed.
    #[serde(default, rename = "max_query_scan_records", skip_serializing)]
    retired_max_query_scan_records: RetiredKey,
}

impl StoreConfig {
    /// Whether the Process History is kept on disk: as set, else as the
    /// history archive (D-80).
    #[must_use]
    pub fn process_history_on_disk(&self) -> bool {
        self.process_history_enabled.unwrap_or(self.archive_enabled)
    }

    /// `raw_history_seconds` in nanoseconds (at least one second).
    #[must_use]
    pub fn raw_history_ns(&self) -> u64 {
        u64::from(self.raw_history_seconds.max(1)).saturating_mul(crate::clock::NANOS_PER_SECOND)
    }

    /// `aggregate_retention_hours` in nanoseconds (at least one hour).
    #[must_use]
    pub fn aggregate_retention_ns(&self) -> u64 {
        u64::from(self.aggregate_retention_hours.max(1))
            .saturating_mul(crate::clock::NANOS_PER_SECOND)
            .saturating_mul(3600)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is a key of the configuration file"
)]
pub struct ActionsConfig {
    pub enabled: bool,
    pub read_only: bool,
    pub same_uid_only: bool,
    pub allow_force: bool,
    pub confirmation_ttl_ms: u32,
    pub max_pending_confirmations: u32,
    pub deny_root_session: bool,
}

impl ActionsConfig {
    #[must_use]
    pub const fn rules(&self) -> crate::action::ActionRules {
        crate::action::ActionRules {
            enabled: self.enabled,
            read_only: self.read_only,
            allow_force: self.allow_force,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Cyan,
    Green,
    Amber,
}

impl Theme {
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
        match name {
            "dark" => Some(Self::Dark),
            "cyan" => Some(Self::Cyan),
            "green" => Some(Self::Green),
            "amber" => Some(Self::Amber),
            _ => None,
        }
    }
}

/// The folds of a configuration that names none (D-146).
fn default_folded() -> Vec<String> {
    crate::view::DEFAULT_FOLDED_PANELS
        .iter()
        .map(|panel| (*panel).to_owned())
        .collect()
}

/// The saved folds without the ones of panels that are gone
/// (`view::RETIRED_FOLDS`, D-148): a configuration an earlier dgxtop saved
/// still reads, and the next save writes it without them.
fn folded_without_retired<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut panels = Vec::<String>::deserialize(deserializer)?;
    panels.retain(|panel| !crate::view::RETIRED_FOLDS.contains(&panel.as_str()));
    Ok(panels)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewerConfig {
    pub fps: u32,
    pub max_sessions: u32,
    pub theme: Theme,
    pub enabled_modules: Vec<String>,
    pub network_max_visible: u32,
    /// The panels folded away (D-114). A file without it has the default
    /// ones folded (`view::DEFAULT_FOLDED_PANELS`, D-146); an empty list
    /// says none is, so it is always written. Folds of panels that are
    /// gone are dropped as it is read (D-148).
    #[serde(
        default = "default_folded",
        deserialize_with = "folded_without_retired"
    )]
    pub folded: Vec<String>,
    /// Retired (D-105): level colors run from green at 0 % to red at
    /// 100 % (D-104), so no fill turns them red early.
    #[serde(default, rename = "redline_threshold_percent", skip_serializing)]
    retired_redline_threshold_percent: RetiredKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuesConfig {
    pub commands: u32,
    pub collection_batches: u32,
    pub max_batch_bytes: u32,
    pub ingress_bytes: u32,
    pub max_decoded_batch_bytes: u32,
    pub max_records_per_batch: u32,
    pub collector_jobs: u32,
    pub history_requests: u32,
    pub archive_bytes: u32,
    pub log_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivacyConfig {
    pub persist_full_command_line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    pub compute_workers: u32,
    pub history_workers: u32,
    pub control_slice_ms: u32,
    pub history_deadline_ms: u32,
    pub audit_intent_deadline_ms: u32,
    pub child_grace_ms: u32,
    pub child_term_ms: u32,
    pub child_reap_ms: u32,
    pub max_pending_requests: u32,
    pub result_cache_entries: u32,
    pub result_cache_ttl_ms: u32,
    pub max_projection_bytes: u32,
    /// Retired (D-90): the query engine whose results it bounded is removed.
    #[serde(default, rename = "max_history_result_bytes", skip_serializing)]
    retired_max_history_result_bytes: RetiredKey,
    pub adaptive_enabled: bool,
    pub pressure_samples: u32,
    pub recovery_ms: u32,
}

/// One validation finding with its JSON path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub path: String,
    pub message: String,
}

/// Configuration parse/validation failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("config JSON is invalid at line {line}, column {column}: {message}")]
    Parse {
        line: usize,
        column: usize,
        message: String,
    },
    #[error("config validation failed: {}", format_issues(.0))]
    Invalid(Vec<ValidationIssue>),
}

fn format_issues(issues: &[ValidationIssue]) -> String {
    issues
        .iter()
        .map(|issue| format!("{}: {}", issue.path, issue.message))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What a validation found so far.
#[derive(Debug, Default)]
struct Issues(Vec<ValidationIssue>);

impl Issues {
    /// Notes `message` about the field at `path` unless `ok`.
    fn check(&mut self, ok: bool, path: &str, message: &str) {
        if !ok {
            self.0.push(ValidationIssue {
                path: path.to_owned(),
                message: message.to_owned(),
            });
        }
    }

    /// Every issue found, or `Ok` when there is none.
    fn into_result(self) -> Result<(), Vec<ValidationIssue>> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(self.0)
        }
    }
}

/// Whether `value` is within `min..=max`.
fn range(value: u32, min: u32, max: u32) -> bool {
    (min..=max).contains(&value)
}

impl Config {
    /// Parses and fully validates a configuration document.
    ///
    /// # Errors
    ///
    /// Returns a `ConfigError` when the document does not parse or holds an
    /// invalid value.
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_json::from_str(text).map_err(|error| ConfigError::Parse {
            line: error.line(),
            column: error.column(),
            message: crate::text::sanitize_message(&error.to_string()),
        })?;
        config.validate().map_err(ConfigError::Invalid)?;
        Ok(config)
    }

    /// The REF workload's configuration document. The
    /// embedded document is validated by tests, so a failure here is a build
    /// defect, reported as a parse error.
    ///
    /// # Errors
    ///
    /// Returns a `ConfigError` when the document does not parse or holds an
    /// invalid value.
    pub fn reference() -> Result<Self, ConfigError> {
        Self::from_json(REFERENCE_CONFIG_JSON)
    }

    /// The built-in defaults: the REF document with the owner's
    /// decisions: the history archive on, so the history view keeps earlier
    /// runs and boots (D-51), and SIGKILL allowed, so F9 force-kills after
    /// its confirmation (D-71). REF runs use [`Config::reference`].
    ///
    /// # Errors
    ///
    /// Returns a `ConfigError` when the document does not parse or holds an
    /// invalid value.
    pub fn defaults() -> Result<Self, ConfigError> {
        let mut config = Self::reference()?;
        config.store.archive_enabled = true;
        config.actions.allow_force = true;
        config.validate().map_err(ConfigError::Invalid)?;
        Ok(config)
    }

    /// The retired keys ([`RETIRED_KEYS`]) the parsed document carried:
    /// ignored now and left out when the configuration is saved (D-88).
    #[must_use]
    pub fn retired_keys_present(&self) -> Vec<&'static str> {
        // In the order of `RETIRED_KEYS`.
        let slots = [
            self.store.retired_raw_candidate_seconds,
            self.store.retired_max_query_scan_records,
            self.runtime.retired_max_history_result_bytes,
            self.viewer.retired_redline_threshold_percent,
        ];
        RETIRED_KEYS
            .iter()
            .zip(slots)
            .filter(|(_, slot)| slot.present)
            .map(|(retired, _)| retired.path)
            .collect()
    }

    /// Pretty JSON with a trailing newline (persisted form).
    ///
    /// # Errors
    ///
    /// Returns a `serde_json::Error` when the value cannot be written as, or
    /// read from, JSON.
    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// Schema ranges, safety constants and cross-field capacity rules.
    ///
    /// # Errors
    ///
    /// Returns every `ValidationIssue` found, each with the path of the field
    /// it is about.
    pub fn validate(&self) -> Result<(), Vec<ValidationIssue>> {
        let mut issues = Issues::default();
        self.validate_schema(&mut issues);
        self.validate_sampling(&mut issues);
        self.validate_quality(&mut issues);
        self.validate_store(&mut issues);
        self.validate_actions(&mut issues);
        self.validate_viewer(&mut issues);
        self.validate_queues(&mut issues);
        self.validate_runtime(&mut issues);
        self.validate_capacity(&mut issues);
        issues.into_result()
    }

    /// The schema version and the revision.
    fn validate_schema(&self, issues: &mut Issues) {
        issues.check(
            self.schema_version == CONFIG_SCHEMA_VERSION,
            "schema_version",
            "must be 2",
        );
        issues.check(
            range(self.revision, 1, MAX_CONFIG_REVISION),
            "revision",
            "must be 1..=2147483647",
        );
    }

    /// `sampling`: the intervals and the read deadline.
    fn validate_sampling(&self, issues: &mut Issues) {
        let sampling = &self.sampling;
        issues.check(
            range(sampling.interval_ms, 100, 60_000),
            "sampling.interval_ms",
            "must be 100..=60000",
        );
        issues.check(
            range(sampling.discovery_interval_ms, 1000, 300_000),
            "sampling.discovery_interval_ms",
            "must be 1000..=300000",
        );
        issues.check(
            range(sampling.read_deadline_ms, 50, 10_000),
            "sampling.read_deadline_ms",
            "must be 50..=10000",
        );
        issues.check(
            range(sampling.stale_factor, 2, 10),
            "sampling.stale_factor",
            "must be 2..=10",
        );
        issues.check(
            range(sampling.max_adapters, 1, 8),
            "sampling.max_adapters",
            "must be 1..=8",
        );
        issues.check(
            range(sampling.failure_threshold, 1, 10),
            "sampling.failure_threshold",
            "must be 1..=10",
        );
        issues.check(
            range(sampling.max_backoff_ms, 1000, 300_000),
            "sampling.max_backoff_ms",
            "must be 1000..=300000",
        );
        issues.check(
            range(sampling.capacity_interval_ms, 1000, 60_000),
            "sampling.capacity_interval_ms",
            "must be 1000..=60000",
        );
        issues.check(
            range(sampling.slow_health_interval_ms, 1000, 60_000),
            "sampling.slow_health_interval_ms",
            "must be 1000..=60000",
        );
        issues.check(
            range(sampling.unsupported_probe_ms, 10_000, 300_000),
            "sampling.unsupported_probe_ms",
            "must be 10000..=300000",
        );
    }

    /// `quality`: the tolerances, the pinned and the excluded sources.
    fn validate_quality(&self, issues: &mut Issues) {
        let quality = &self.quality;
        issues.check(
            range(quality.switch_successes, 1, 10),
            "quality.switch_successes",
            "must be 1..=10",
        );
        issues.check(
            quality.switch_min_hold_ms <= 60_000,
            "quality.switch_min_hold_ms",
            "must be 0..=60000",
        );
        issues.check(
            quality.temperature_disagreement_deg_c.is_finite()
                && (0.1..=50.0).contains(&quality.temperature_disagreement_deg_c),
            "quality.temperature_disagreement_deg_c",
            "must be a finite number in 0.1..=50",
        );
        issues.check(
            quality.alignment_tolerance_ms <= 5000,
            "quality.alignment_tolerance_ms",
            "must be 0..=5000",
        );
        issues.check(
            !quality.allow_suspect_as_canonical,
            "quality.allow_suspect_as_canonical",
            "is a fixed safety constant (false)",
        );
        issues.check(
            quality.excluded_sources.len() <= 2048,
            "quality.excluded_sources",
            "at most 2048 entries",
        );
        issues.check(
            quality.pinned_sources.len() <= 512,
            "quality.pinned_sources",
            "at most 512 entries",
        );
        let mut pinned_keys = std::collections::BTreeSet::new();
        for (index, pin) in quality.pinned_sources.iter().enumerate() {
            issues.check(
                pinned_keys.insert(&pin.key),
                &format!("quality.pinned_sources[{index}]"),
                "duplicate pin for the same MetricKey",
            );
            issues.check(
                !quality.excluded_sources.contains(&pin.source_id),
                &format!("quality.pinned_sources[{index}].source_id"),
                "a source cannot be both pinned and excluded",
            );
        }
        let mut excluded = std::collections::BTreeSet::new();
        for (index, source) in quality.excluded_sources.iter().enumerate() {
            issues.check(
                excluded.insert(source),
                &format!("quality.excluded_sources[{index}]"),
                "duplicate entry",
            );
        }
    }

    /// `store`: the memory and disk limits and what is kept.
    fn validate_store(&self, issues: &mut Issues) {
        let store = &self.store;
        issues.check(
            range(store.raw_history_seconds, 30, 3600),
            "store.raw_history_seconds",
            "must be 30..=3600",
        );
        issues.check(
            store.aggregate_seconds == 60,
            "store.aggregate_seconds",
            "must be 60",
        );
        issues.check(
            range(store.aggregate_retention_hours, 1, 24),
            "store.aggregate_retention_hours",
            "must be 1..=24",
        );
        issues.check(
            range(store.memory_limit_mib, 64, 1024),
            "store.memory_limit_mib",
            "must be 64..=1024",
        );
        issues.check(
            range(store.max_series, 1, 4096),
            "store.max_series",
            "must be 1..=4096",
        );
        issues.check(
            range(store.max_sources, 1, 8192),
            "store.max_sources",
            "must be 1..=8192",
        );
        issues.check(
            range(store.max_candidates_per_series, 1, 4),
            "store.max_candidates_per_series",
            "must be 1..=4",
        );
        issues.check(
            range(store.max_history_points, 100, 2000),
            "store.max_history_points",
            "must be 100..=2000",
        );
        issues.check(
            range(store.archive_retention_days, 1, 30),
            "store.archive_retention_days",
            "must be 1..=30",
        );
        issues.check(
            range(store.archive_limit_mib, 128, 8192),
            "store.archive_limit_mib",
            "must be 128..=8192",
        );
        issues.check(
            range(store.audit_retention_days, 1, 365),
            "store.audit_retention_days",
            "must be 1..=365",
        );
        issues.check(
            range(store.audit_limit_mib, 16, 1024),
            "store.audit_limit_mib",
            "must be 16..=1024",
        );
        issues.check(
            range(store.max_processes, 1, 4096),
            "store.max_processes",
            "must be 1..=4096",
        );
        issues.check(
            range(store.max_process_gpu_links, 1, 16_384),
            "store.max_process_gpu_links",
            "must be 1..=16384",
        );
    }

    /// `actions`: the process action policy.
    fn validate_actions(&self, issues: &mut Issues) {
        let actions = &self.actions;
        issues.check(
            actions.same_uid_only,
            "actions.same_uid_only",
            "is a fixed safety constant (true)",
        );
        issues.check(
            actions.deny_root_session,
            "actions.deny_root_session",
            "is a fixed safety constant (true)",
        );
        issues.check(
            range(actions.confirmation_ttl_ms, 1000, 30_000),
            "actions.confirmation_ttl_ms",
            "must be 1000..=30000",
        );
        issues.check(
            range(actions.max_pending_confirmations, 1, 8),
            "actions.max_pending_confirmations",
            "must be 1..=8",
        );
    }

    /// `viewer`: the frontend limits, modules and folds.
    fn validate_viewer(&self, issues: &mut Issues) {
        let viewer = &self.viewer;
        issues.check(range(viewer.fps, 1, 20), "viewer.fps", "must be 1..=20");
        issues.check(
            range(viewer.max_sessions, 1, 2),
            "viewer.max_sessions",
            "must be 1..=2",
        );
        issues.check(
            viewer.enabled_modules.len() <= 64,
            "viewer.enabled_modules",
            "at most 64 entries",
        );
        let mut modules = std::collections::BTreeSet::new();
        for (index, module) in viewer.enabled_modules.iter().enumerate() {
            let path = format!("viewer.enabled_modules[{index}]");
            issues.check(
                !module.is_empty() && module.len() <= 64,
                &path,
                "must be 1..=64 bytes",
            );
            issues.check(modules.insert(module.as_str()), &path, "duplicate module");
        }
        issues.check(
            range(viewer.network_max_visible, 1, 20),
            "viewer.network_max_visible",
            "must be 1..=20",
        );
        issues.check(
            crate::view::are_foldable(&viewer.folded),
            "viewer.folded",
            "must hold distinct foldable panels",
        );
    }

    /// `queues`: the bounded queues and their byte caps.
    fn validate_queues(&self, issues: &mut Issues) {
        let queues = &self.queues;
        issues.check(
            range(queues.commands, 8, 128),
            "queues.commands",
            "must be 8..=128",
        );
        issues.check(
            range(queues.collection_batches, 1, 32),
            "queues.collection_batches",
            "must be 1..=32",
        );
        issues.check(
            range(queues.max_batch_bytes, 4096, 1_048_576),
            "queues.max_batch_bytes",
            "must be 4096..=1048576",
        );
        issues.check(
            range(queues.ingress_bytes, 1_048_576, 8_388_608),
            "queues.ingress_bytes",
            "must be 1048576..=8388608",
        );
        issues.check(
            range(queues.max_decoded_batch_bytes, 65_536, 4_194_304),
            "queues.max_decoded_batch_bytes",
            "must be 65536..=4194304",
        );
        issues.check(
            range(queues.max_records_per_batch, 1, 256),
            "queues.max_records_per_batch",
            "must be 1..=256",
        );
        issues.check(
            range(queues.collector_jobs, 1, 8),
            "queues.collector_jobs",
            "must be 1..=8",
        );
        issues.check(
            range(queues.history_requests, 1, 4),
            "queues.history_requests",
            "must be 1..=4",
        );
        issues.check(
            range(queues.archive_bytes, 1_048_576, 8_388_608),
            "queues.archive_bytes",
            "must be 1048576..=8388608",
        );
        issues.check(
            range(queues.log_bytes, 65_536, 1_048_576),
            "queues.log_bytes",
            "must be 65536..=1048576",
        );

        issues.check(
            !self.privacy.persist_full_command_line,
            "privacy.persist_full_command_line",
            "is a fixed privacy constant (false)",
        );
    }

    /// `runtime`: the workers and the per-request limits.
    fn validate_runtime(&self, issues: &mut Issues) {
        let runtime = &self.runtime;
        issues.check(
            range(runtime.compute_workers, 1, 4),
            "runtime.compute_workers",
            "must be 1..=4",
        );
        issues.check(
            range(runtime.history_workers, 1, 2),
            "runtime.history_workers",
            "must be 1..=2",
        );
        issues.check(
            range(runtime.control_slice_ms, 1, 2),
            "runtime.control_slice_ms",
            "must be 1..=2",
        );
        issues.check(
            range(runtime.history_deadline_ms, 50, 200),
            "runtime.history_deadline_ms",
            "must be 50..=200",
        );
        issues.check(
            range(runtime.audit_intent_deadline_ms, 100, 1000),
            "runtime.audit_intent_deadline_ms",
            "must be 100..=1000",
        );
        issues.check(
            range(runtime.child_grace_ms, 50, 200),
            "runtime.child_grace_ms",
            "must be 50..=200",
        );
        issues.check(
            range(runtime.child_term_ms, 50, 200),
            "runtime.child_term_ms",
            "must be 50..=200",
        );
        issues.check(
            range(runtime.child_reap_ms, 100, 1000),
            "runtime.child_reap_ms",
            "must be 100..=1000",
        );
        issues.check(
            range(runtime.max_pending_requests, 8, 128),
            "runtime.max_pending_requests",
            "must be 8..=128",
        );
        issues.check(
            range(runtime.result_cache_entries, 128, 4096),
            "runtime.result_cache_entries",
            "must be 128..=4096",
        );
        issues.check(
            range(runtime.result_cache_ttl_ms, 1000, 600_000),
            "runtime.result_cache_ttl_ms",
            "must be 1000..=600000",
        );
        issues.check(
            range(runtime.max_projection_bytes, 65_536, 1_048_576),
            "runtime.max_projection_bytes",
            "must be 65536..=1048576",
        );
        issues.check(
            runtime.adaptive_enabled,
            "runtime.adaptive_enabled",
            "is a fixed constant (true)",
        );
        issues.check(
            range(runtime.pressure_samples, 3, 10),
            "runtime.pressure_samples",
            "must be 3..=10",
        );
        issues.check(
            range(runtime.recovery_ms, 30_000, 300_000),
            "runtime.recovery_ms",
            "must be 30000..=300000",
        );
    }

    /// The cross-field capacity rules: per-field validity is not enough.
    fn validate_capacity(&self, issues: &mut Issues) {
        let (queues, runtime, store, viewer) =
            (&self.queues, &self.runtime, &self.store, &self.viewer);
        issues.check(
            queues.commands <= runtime.max_pending_requests,
            "queues.commands",
            "must not exceed runtime.max_pending_requests",
        );
        issues.check(
            queues.max_batch_bytes <= queues.max_decoded_batch_bytes,
            "queues.max_batch_bytes",
            "wire bytes must not exceed max_decoded_batch_bytes",
        );
        issues.check(
            u64::from(queues.max_batch_bytes) + u64::from(queues.max_decoded_batch_bytes)
                <= u64::from(queues.ingress_bytes),
            "queues.ingress_bytes",
            "must hold one maximum wire + decoded batch",
        );
        issues.check(
            queues.history_requests >= runtime.history_workers,
            "queues.history_requests",
            "must be at least runtime.history_workers",
        );
        let limits = PartitionLimits::for_memory_limit_mib(u64::from(store.memory_limit_mib));
        issues.check(
            self.effective_command_bytes() >= MIN_COMMAND_BYTES,
            "queues",
            "commands x per-command cap + archive + log + control bookkeeping must fit the reserve partition with at least 8 KiB per command",
        );
        issues.check(
            u64::from(queues.ingress_bytes) <= limits.limit(Partition::Ingress),
            "queues.ingress_bytes",
            "must fit the ingress partition (memory_limit_mib x 8/256)",
        );
        let presentation_need =
            u64::from(viewer.max_sessions) * 2 * u64::from(runtime.max_projection_bytes);
        issues.check(
            presentation_need <= limits.limit(Partition::Presentation),
            "runtime.max_projection_bytes",
            "max_sessions x (pending + active) projections must fit the presentation partition",
        );
    }

    /// Dotted paths of fields that differ and can only take effect after a restart.
    #[must_use]
    pub fn restart_required_changes(&self, candidate: &Self) -> Vec<&'static str> {
        let mut changed = Vec::new();
        if self.queues != candidate.queues {
            changed.push("queues");
        }
        if self.runtime != candidate.runtime {
            changed.push("runtime");
        }
        if self.sampling.max_adapters != candidate.sampling.max_adapters {
            changed.push("sampling.max_adapters");
        }
        let store = (&self.store, &candidate.store);
        if store.0.memory_limit_mib != store.1.memory_limit_mib {
            changed.push("store.memory_limit_mib");
        }
        if store.0.max_series != store.1.max_series {
            changed.push("store.max_series");
        }
        if store.0.max_sources != store.1.max_sources {
            changed.push("store.max_sources");
        }
        if store.0.max_processes != store.1.max_processes {
            changed.push("store.max_processes");
        }
        if store.0.max_process_gpu_links != store.1.max_process_gpu_links {
            changed.push("store.max_process_gpu_links");
        }
        if store.0.archive_enabled != store.1.archive_enabled {
            changed.push("store.archive_enabled");
        }
        if store.0.process_history_on_disk() != store.1.process_history_on_disk() {
            changed.push("store.process_history_enabled");
        }
        changed
    }

    /// Whether scheduling-relevant fields differ (requires a new scheduler epoch).
    #[must_use]
    pub fn scheduling_changed(&self, candidate: &Self) -> bool {
        self.sampling != candidate.sampling
    }

    /// Effective per-command payload cap: 64 KiB, reduced (never exceeded) when
    /// the reserve partition cannot hold `commands x 64 KiB` next to the archive
    /// journal, the log buffer and control bookkeeping.
    #[must_use]
    pub fn effective_command_bytes(&self) -> u64 {
        let limits = self.partition_limits();
        let reserve = limits.limit(Partition::Reserve);
        let bookkeeping = 3 * MIB * u64::from(self.store.memory_limit_mib) / 256;
        let fixed =
            u64::from(self.queues.archive_bytes) + u64::from(self.queues.log_bytes) + bookkeeping;
        let commands = u64::from(self.queues.commands.max(1));
        let available = reserve.saturating_sub(fixed) / commands;
        available.min(MAX_COMMAND_BYTES)
    }

    /// Byte limits of the global ledger for this configuration.
    #[must_use]
    pub fn partition_limits(&self) -> PartitionLimits {
        PartitionLimits::for_memory_limit_mib(u64::from(self.store.memory_limit_mib))
    }
}

/// Field-level provenance shown by the settings view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueOrigin {
    /// Built-in default (`examples/config.default.json`).
    Default,
    /// Persisted configuration file.
    Saved,
    /// Explicit command-line override for this run only (never persisted).
    CliOverride,
}

/// Explicit command-line overrides. `None` means "not given": it must never
/// overwrite a persisted value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliOverrides {
    pub interval_ms: Option<u32>,
    pub gpu_enabled: Option<bool>,
    pub theme: Option<Theme>,
    pub network_max_visible: Option<u32>,
    pub read_only: Option<bool>,
}

impl CliOverrides {
    /// Applies only explicitly provided fields; returns the overridden paths.
    pub fn apply(&self, config: &mut Config) -> Vec<&'static str> {
        let mut applied = Vec::new();
        if let Some(interval) = self.interval_ms {
            config.sampling.interval_ms = interval;
            applied.push("sampling.interval_ms");
        }
        if let Some(gpu_enabled) = self.gpu_enabled {
            config.sampling.gpu_enabled = gpu_enabled;
            applied.push("sampling.gpu_enabled");
        }
        if let Some(theme) = self.theme {
            config.viewer.theme = theme;
            applied.push("viewer.theme");
        }
        if let Some(visible) = self.network_max_visible {
            config.viewer.network_max_visible = visible;
            applied.push("viewer.network_max_visible");
        }
        if let Some(read_only) = self.read_only {
            config.actions.read_only = read_only;
            applied.push("actions.read_only");
        }
        applied
    }
}

/// Legacy v1 configuration (`~/.config/dgxtop/config.json` before the rewrite).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegacyConfig {
    pub update_interval_secs: Option<f64>,
    pub color_theme: Option<String>,
    pub gpu_enabled: Option<bool>,
    pub redline_threshold: Option<f64>,
    pub history_length: Option<u64>,
    pub network_max_visible: Option<u64>,
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

/// One line of the legacy migration report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyMapping {
    pub legacy_field: String,
    pub legacy_value: String,
    pub target_field: Option<String>,
    pub target_value: Option<String>,
    pub status: LegacyMappingStatus,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyMappingStatus {
    Mapped,
    MappedWithWarning,
    Rejected,
    Unsupported,
    Absent,
}

/// Complete dry-run report; `candidate` is only written on explicit `--apply`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegacyImportReport {
    pub mappings: Vec<LegacyMapping>,
    pub candidate: Config,
    pub warnings: Vec<String>,
}

/// Converts an already rounded, finite, non-negative `f64` to `u32` exactly.
fn whole_f64_to_u32(value: f64) -> Option<u32> {
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) || value.fract() != 0.0 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "range and integrality were checked above, so the cast is exact"
    )]
    Some(value as u32)
}

/// Maps a legacy document onto a copy of `base` (normally the defaults).
#[must_use]
pub fn map_legacy_config(legacy: &LegacyConfig, base: &Config) -> LegacyImportReport {
    let mut import = LegacyImport {
        legacy,
        candidate: base.clone(),
        mappings: Vec::new(),
        warnings: Vec::new(),
    };
    import.interval();
    import.theme();
    import.gpu_enabled();
    import.history_length();
    import.network_max_visible();
    import.redline_threshold();
    import.unknown_keys();
    LegacyImportReport {
        mappings: import.mappings,
        candidate: import.candidate,
        warnings: import.warnings,
    }
}

/// A legacy key and the field it maps onto, when it has one.
#[derive(Clone, Copy)]
struct LegacyKey<'a> {
    legacy_field: &'a str,
    target_field: Option<&'a str>,
}

impl<'a> LegacyKey<'a> {
    const fn onto(legacy_field: &'a str, target_field: &'a str) -> Self {
        Self {
            legacy_field,
            target_field: Some(target_field),
        }
    }

    const fn without_target(legacy_field: &'a str) -> Self {
        Self {
            legacy_field,
            target_field: None,
        }
    }
}

/// A legacy import in progress: the candidate, and one row a legacy key.
struct LegacyImport<'a> {
    legacy: &'a LegacyConfig,
    candidate: Config,
    mappings: Vec<LegacyMapping>,
    warnings: Vec<String>,
}

impl LegacyImport<'_> {
    fn row(
        &mut self,
        key: LegacyKey<'_>,
        legacy_value: String,
        target_value: Option<String>,
        status: LegacyMappingStatus,
        note: &str,
    ) {
        self.mappings.push(LegacyMapping {
            legacy_field: key.legacy_field.to_owned(),
            legacy_value,
            target_field: key.target_field.map(str::to_owned),
            target_value,
            status,
            note: note.to_owned(),
        });
    }

    fn mapped(
        &mut self,
        key: LegacyKey<'_>,
        legacy_value: String,
        target_value: String,
        note: &str,
    ) {
        self.row(
            key,
            legacy_value,
            Some(target_value),
            LegacyMappingStatus::Mapped,
            note,
        );
    }

    fn rejected(&mut self, key: LegacyKey<'_>, legacy_value: String, note: &str) {
        self.row(key, legacy_value, None, LegacyMappingStatus::Rejected, note);
    }

    fn absent(&mut self, key: LegacyKey<'_>, note: &str) {
        self.row(
            key,
            "absent".into(),
            None,
            LegacyMappingStatus::Absent,
            note,
        );
    }

    fn interval(&mut self) {
        const KEY: LegacyKey<'_> = LegacyKey::onto("update_interval_secs", "sampling.interval_ms");
        let Some(seconds) = self.legacy.update_interval_secs else {
            return self.absent(KEY, "default kept");
        };
        if !seconds.is_finite() {
            return self.rejected(KEY, seconds.to_string(), "not a finite number");
        }
        let rounded = (seconds * 1000.0).round();
        if !(100.0..=60_000.0).contains(&rounded) {
            return self.rejected(
                KEY,
                seconds.to_string(),
                "outside 100..=60000 ms after rounding; default kept",
            );
        }
        let milliseconds = whole_f64_to_u32(rounded).unwrap_or(1000);
        self.candidate.sampling.interval_ms = milliseconds;
        self.mapped(
            KEY,
            seconds.to_string(),
            milliseconds.to_string(),
            "rounded to whole milliseconds",
        );
    }

    fn theme(&mut self) {
        const KEY: LegacyKey<'_> = LegacyKey::onto("color_theme", "viewer.theme");
        let Some(name) = self.legacy.color_theme.as_deref() else {
            return self.absent(KEY, "default kept");
        };
        let Some(theme) = Theme::parse(name) else {
            return self.rejected(
                KEY,
                crate::text::sanitize_display(name, 64),
                "unknown theme; default kept",
            );
        };
        self.candidate.viewer.theme = theme;
        self.mapped(
            KEY,
            name.to_owned(),
            theme.name().to_owned(),
            "same theme name",
        );
    }

    fn gpu_enabled(&mut self) {
        const KEY: LegacyKey<'_> = LegacyKey::onto("gpu_enabled", "sampling.gpu_enabled");
        let Some(enabled) = self.legacy.gpu_enabled else {
            return self.absent(KEY, "default kept");
        };
        self.candidate.sampling.gpu_enabled = enabled;
        self.mapped(
            KEY,
            enabled.to_string(),
            enabled.to_string(),
            "selects whether the NVML adapter host starts",
        );
    }

    fn history_length(&mut self) {
        const KEY: LegacyKey<'_> = LegacyKey::onto("history_length", "store.raw_history_seconds");
        let Some(points) = self.legacy.history_length else {
            return self.absent(KEY, "default kept");
        };
        let interval = self
            .legacy
            .update_interval_secs
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .unwrap_or(1.0);
        let seconds = (points.to_f64_lossy() * interval).round();
        let clamped = seconds.clamp(30.0, 3600.0);
        let value = whole_f64_to_u32(clamped).unwrap_or(300);
        self.candidate.store.raw_history_seconds = value;
        self.warnings.push(
            "history_length counted samples; v2 retains raw history by time, so the result is not equivalent"
                .to_owned(),
        );
        self.row(
            KEY,
            points.to_string(),
            Some(value.to_string()),
            LegacyMappingStatus::MappedWithWarning,
            "converted with the legacy interval; not equivalent (time based, memory capped)",
        );
    }

    fn network_max_visible(&mut self) {
        const KEY: LegacyKey<'_> =
            LegacyKey::onto("network_max_visible", "viewer.network_max_visible");
        let Some(visible) = self.legacy.network_max_visible else {
            return self.absent(KEY, "default kept");
        };
        if !(1..=20).contains(&visible) {
            return self.rejected(KEY, visible.to_string(), "outside 1..=20; default kept");
        }
        let value = u32::try_from(visible).unwrap_or(3);
        self.candidate.viewer.network_max_visible = value;
        self.mapped(
            KEY,
            visible.to_string(),
            value.to_string(),
            "layout only; not a collection cap",
        );
    }

    /// Level colors no longer turn red early (D-104), so the redline has
    /// nowhere to go (D-105).
    fn redline_threshold(&mut self) {
        const KEY: LegacyKey<'_> = LegacyKey::without_target("redline_threshold");
        let Some(threshold) = self.legacy.redline_threshold else {
            return self.absent(KEY, "retired (D-105); nothing to import");
        };
        self.row(
            KEY,
            threshold.to_string(),
            None,
            LegacyMappingStatus::Unsupported,
            "retired (D-105): level colors run from green at 0 % to red at 100 %; not imported",
        );
    }

    fn unknown_keys(&mut self) {
        let legacy = self.legacy;
        for (key, value) in &legacy.unknown {
            self.row(
                LegacyKey::without_target(&crate::text::sanitize_display(key, 64)),
                crate::text::sanitize_display(&value.to_string(), 128),
                None,
                LegacyMappingStatus::Unsupported,
                "no v2 equivalent; not imported",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Config {
        Config::defaults().unwrap()
    }

    #[test]
    fn query_and_worker_defaults_match_the_runtime_limits() {
        // AT38: <= 2000 bars a chart, 2 history workers;
        // at most 2 compute workers by default.
        let defaults = Config::defaults().unwrap();
        assert_eq!(defaults.store.max_history_points, 2000);
        assert_eq!(defaults.runtime.history_workers, 2);
        assert_eq!(defaults.runtime.compute_workers, 2);
    }

    /// Built-in and retired module ids are known (D-91); anything else is not.
    #[test]
    fn retired_modules_are_known_but_not_built_in() {
        for module in BUILTIN_MODULES.iter().chain(&RETIRED_MODULES) {
            assert!(is_known_module(module), "{module}");
        }
        for module in RETIRED_MODULES {
            assert!(!BUILTIN_MODULES.contains(&module), "{module}");
        }
        assert!(!is_known_module("plugin"));
        assert!(!is_known_module(""));
    }

    #[test]
    fn defaults_round_trip_json() {
        let config = defaults();
        let text = config.to_pretty_json().unwrap();
        assert_eq!(Config::from_json(&text).unwrap(), config);
        let reference = Config::reference().unwrap();
        let mut original: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        remove_retired_keys(&mut original);
        let reencoded: serde_json::Value =
            serde_json::from_str(&reference.to_pretty_json().unwrap()).unwrap();
        assert_eq!(original, reencoded);
    }

    /// `viewer.folded` (D-114, D-146, D-148): the defaults fold the memory
    /// panel's pressure strips; a file without the list has those folded,
    /// and an empty list, which says none is, is written and read back as
    /// none. It holds distinct foldable panels, and the folds of panels
    /// that are gone are dropped as it is read.
    #[test]
    fn folds_default_to_the_pressure_strips_and_none_is_kept() {
        let mut config = defaults();
        assert_eq!(config.viewer.folded, crate::view::DEFAULT_FOLDED_PANELS);
        let mut without: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        without["viewer"].as_object_mut().unwrap().remove("folded");
        let read = Config::from_json(&without.to_string()).unwrap();
        assert_eq!(read.viewer.folded, crate::view::DEFAULT_FOLDED_PANELS);
        config.viewer.folded.clear();
        let none = config.to_pretty_json().unwrap();
        assert!(none.contains("\"folded\": []"), "{none}");
        assert_eq!(Config::from_json(&none).unwrap().viewer.folded.len(), 0);
        // What v2.6.0 saved: its temperature and power panels are gone.
        let mut earlier: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        earlier["viewer"]["folded"] = serde_json::json!([
            "history.memory_pressure",
            "history.gpu_temperature",
            "history.power"
        ]);
        let read = Config::from_json(&earlier.to_string()).unwrap();
        assert_eq!(read.viewer.folded, ["history.memory_pressure"]);
        assert_eq!(read.validate(), Ok(()));
        config.viewer.folded = vec!["network".into(), "history.host_power".into()];
        let text = config.to_pretty_json().unwrap();
        assert_eq!(Config::from_json(&text).unwrap(), config);
        assert!(config.validate().is_ok());
        for wrong in [vec!["gpu".to_owned()], vec!["disk".into(), "disk".into()]] {
            config.viewer.folded = wrong;
            let issues = config.validate().unwrap_err();
            assert!(
                issues.iter().any(|issue| issue.path == "viewer.folded"),
                "{issues:?}"
            );
        }
    }

    /// D-88: a document of an earlier version with a retired key loads,
    /// whatever the key holds, says the key was there, and is written back
    /// without it.
    #[test]
    fn retired_keys_are_accepted_reported_and_never_written() {
        let reference = Config::reference().unwrap();
        assert!(REFERENCE_CONFIG_JSON.contains("\"raw_candidate_seconds\""));
        assert_eq!(
            reference.retired_keys_present(),
            vec![
                "store.raw_candidate_seconds",
                "store.max_query_scan_records",
                "runtime.max_history_result_bytes",
                "viewer.redline_threshold_percent"
            ]
        );
        let text = reference.to_pretty_json().unwrap();
        for retired in RETIRED_KEYS {
            let key = retired.path.split_once('.').unwrap().1;
            assert!(!text.contains(key), "{key} written: {text}");
        }
        let saved = Config::from_json(&text).unwrap();
        assert_eq!(saved.retired_keys_present().len(), 0);
        assert_eq!(saved, reference, "the retired key changes nothing");
        // Out of its former range or of another type: still ignored.
        let mut value: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        for retired in [
            serde_json::json!(0),
            serde_json::json!(601),
            serde_json::json!("60"),
        ] {
            value["store"]["raw_candidate_seconds"] = retired.clone();
            value["store"]["max_query_scan_records"] = retired.clone();
            value["runtime"]["max_history_result_bytes"] = retired.clone();
            value["viewer"]["redline_threshold_percent"] = retired;
            let parsed = Config::from_json(&value.to_string()).unwrap();
            assert_eq!(parsed, reference);
        }
        // The redline's range no longer exists either (D-105).
        value["viewer"]["redline_threshold_percent"] = serde_json::json!(250.0);
        assert!(Config::from_json(&value.to_string()).is_ok());
        assert_eq!(retired_by("runtime.max_history_result_bytes"), Some("D-90"));
        assert_eq!(retired_by("store.raw_candidate_seconds"), Some("D-88"));
        assert_eq!(
            retired_by("viewer.redline_threshold_percent"),
            Some("D-105")
        );
        assert_eq!(retired_by("store.max_history_points"), None);
    }

    /// A retired key is accepted only where it was: elsewhere it is an
    /// unknown key like any other.
    #[test]
    fn a_retired_key_outside_its_section_is_rejected() {
        let mut value: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        value["sampling"]["raw_candidate_seconds"] = serde_json::json!(60);
        assert!(matches!(
            Config::from_json(&value.to_string()),
            Err(ConfigError::Parse { .. })
        ));
        let mut value: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        value["store"]["max_history_result_bytes"] = serde_json::json!(65_536);
        assert!(matches!(
            Config::from_json(&value.to_string()),
            Err(ConfigError::Parse { .. })
        ));
        let mut value: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        value["store"]["redline_threshold_percent"] = serde_json::json!(80.0);
        assert!(matches!(
            Config::from_json(&value.to_string()),
            Err(ConfigError::Parse { .. })
        ));
        let mut empty = serde_json::json!({"store": 1});
        remove_retired_keys(&mut empty);
        assert_eq!(empty, serde_json::json!({"store": 1}));
    }

    #[test]
    fn the_built_in_defaults_keep_history_on_disk_and_the_reference_stays_as_written() {
        // D-51: the owner wants the history kept on disk; the REF document
        // (and so the REF workload) keeps its archive off.
        let reference = Config::reference().unwrap();
        assert!(!reference.store.archive_enabled);
        let defaults = defaults();
        assert!(defaults.store.archive_enabled);
        // D-71: F9 force-kills by default; the REF document keeps it off.
        assert!(!reference.actions.allow_force);
        assert!(defaults.actions.allow_force);
        // D-80: the Process History follows the archive unless set.
        assert_eq!(defaults.store.process_history_enabled, None);
        assert!(defaults.store.process_history_on_disk());
        let mut only_the_owners = defaults.clone();
        only_the_owners.store.archive_enabled = false;
        only_the_owners.actions.allow_force = false;
        assert_eq!(only_the_owners, reference, "nothing else differs");
        assert!(defaults.validate().is_ok());
    }

    #[test]
    fn unknown_keys_and_missing_fields_are_rejected() {
        let mut value: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        value["sampling"]["unexpected"] = serde_json::json!(1);
        assert!(matches!(
            Config::from_json(&value.to_string()),
            Err(ConfigError::Parse { .. })
        ));
        let mut value: serde_json::Value = serde_json::from_str(REFERENCE_CONFIG_JSON).unwrap();
        value["sampling"]
            .as_object_mut()
            .unwrap()
            .remove("interval_ms");
        assert!(matches!(
            Config::from_json(&value.to_string()),
            Err(ConfigError::Parse { .. })
        ));
    }

    #[test]
    fn safety_constants_cannot_be_disabled() {
        let mut config = defaults();
        config.actions.same_uid_only = false;
        config.actions.deny_root_session = false;
        config.privacy.persist_full_command_line = true;
        config.quality.allow_suspect_as_canonical = true;
        let issues = config.validate().unwrap_err();
        let paths: Vec<_> = issues.iter().map(|issue| issue.path.as_str()).collect();
        assert!(paths.contains(&"actions.same_uid_only"));
        assert!(paths.contains(&"actions.deny_root_session"));
        assert!(paths.contains(&"privacy.persist_full_command_line"));
        assert!(paths.contains(&"quality.allow_suspect_as_canonical"));
    }

    #[test]
    fn non_finite_and_out_of_range_numbers_are_rejected() {
        let mut config = defaults();
        config.quality.temperature_disagreement_deg_c = f64::NAN;
        config.sampling.interval_ms = 99;
        config.viewer.fps = 21;
        let issues = config.validate().unwrap_err();
        assert!(issues.len() >= 3);
    }

    #[test]
    fn cross_field_capacity_rules() {
        let mut config = defaults();
        config.queues.max_batch_bytes = 1_048_576;
        config.queues.max_decoded_batch_bytes = 4_194_304;
        config.queues.ingress_bytes = 4_194_304;
        let issues = config.validate().unwrap_err();
        assert!(
            issues
                .iter()
                .any(|issue| issue.path == "queues.ingress_bytes")
        );

        let mut config = defaults();
        config.queues.commands = 128;
        config.runtime.max_pending_requests = 64;
        assert!(
            config
                .validate()
                .unwrap_err()
                .iter()
                .any(|issue| issue.path == "queues.commands")
        );

        let mut config = defaults();
        config.store.memory_limit_mib = 64;
        // 8 MiB archive journal alone exceeds a 5 MiB reserve; the 8 MiB
        // ingress cap exceeds the 2 MiB ingress partition.
        let issues = config.validate().unwrap_err();
        assert!(issues.iter().any(|issue| issue.path == "queues"));
        assert!(
            issues
                .iter()
                .any(|issue| issue.path == "queues.ingress_bytes")
        );
        assert_eq!(defaults().effective_command_bytes(), MAX_COMMAND_BYTES);
    }

    #[test]
    fn pins_must_not_duplicate_or_overlap_exclusions() {
        let mut config = defaults();
        let key: MetricKey = serde_json::from_value(serde_json::json!({
            "host_id":"h","boot_id":"b","entity_id":"cpu.package.0",
            "metric_id":"cpu.temperature.package","scope":"package:0"
        }))
        .unwrap();
        let source = SourceId::new("hwmon:coretemp:temp1").unwrap();
        config.quality.pinned_sources.push(PinnedSource {
            key: key.clone(),
            source_id: source.clone(),
        });
        config.quality.pinned_sources.push(PinnedSource {
            key,
            source_id: source.clone(),
        });
        config.quality.excluded_sources.push(source);
        let issues = config.validate().unwrap_err();
        assert!(
            issues
                .iter()
                .any(|issue| issue.message.contains("duplicate pin"))
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.message.contains("pinned and excluded"))
        );
    }

    #[test]
    fn restart_only_fields_are_detected() {
        let base = defaults();
        let mut candidate = base.clone();
        candidate.sampling.interval_ms = 2000;
        assert_eq!(base.restart_required_changes(&candidate).len(), 0);
        assert!(base.scheduling_changed(&candidate));
        candidate.queues.commands = 64;
        candidate.store.max_series = 100;
        let changed = base.restart_required_changes(&candidate);
        assert!(changed.contains(&"queues"));
        assert!(changed.contains(&"store.max_series"));
    }

    /// The Process History's own switch (D-80): unset follows the archive,
    /// set wins, and a change that flips it needs a restart.
    #[test]
    fn the_process_history_follows_the_archive_unless_set() {
        let mut store = defaults().store;
        store.archive_enabled = false;
        assert!(!store.process_history_on_disk());
        store.process_history_enabled = Some(true);
        assert!(store.process_history_on_disk());
        store.archive_enabled = true;
        store.process_history_enabled = Some(false);
        assert!(!store.process_history_on_disk());
        let base = defaults();
        let mut candidate = base.clone();
        candidate.store.process_history_enabled = Some(true);
        assert!(
            base.restart_required_changes(&candidate).is_empty(),
            "already on with the archive"
        );
        candidate.store.process_history_enabled = Some(false);
        assert!(
            base.restart_required_changes(&candidate)
                .contains(&"store.process_history_enabled")
        );
        // Unset, it is not written: the REF document stays as it is.
        let json = serde_json::to_value(&base).unwrap();
        assert!(json["store"].get("process_history_enabled").is_none());
        let mut set = json;
        set["store"]["process_history_enabled"] = serde_json::json!(false);
        let parsed: Config = serde_json::from_value(set).unwrap();
        assert_eq!(parsed.store.process_history_enabled, Some(false));
    }

    #[test]
    fn cli_overrides_only_touch_explicit_fields() {
        let mut config = defaults();
        config.sampling.interval_ms = 5000;
        let overrides = CliOverrides {
            gpu_enabled: Some(false),
            ..CliOverrides::default()
        };
        let applied = overrides.apply(&mut config);
        assert_eq!(applied, vec!["sampling.gpu_enabled"]);
        assert_eq!(
            config.sampling.interval_ms, 5000,
            "absent --interval must not overwrite"
        );
        assert!(!config.sampling.gpu_enabled);
    }

    #[test]
    fn legacy_mapping_reports_every_field() {
        let legacy: LegacyConfig = serde_json::from_value(serde_json::json!({
            "update_interval_secs": 0.25,
            "color_theme": "amber",
            "gpu_enabled": false,
            "redline_threshold": 90.0,
            "history_length": 600,
            "network_max_visible": 5,
            "mystery": true
        }))
        .unwrap();
        let report = map_legacy_config(&legacy, &defaults());
        assert_eq!(report.candidate.sampling.interval_ms, 250);
        assert_eq!(report.candidate.viewer.theme, Theme::Amber);
        assert!(!report.candidate.sampling.gpu_enabled);
        assert_eq!(report.candidate.store.raw_history_seconds, 150);
        assert_eq!(report.candidate.viewer.network_max_visible, 5);
        assert_eq!(report.mappings.len(), 7);
        assert!(
            report
                .mappings
                .iter()
                .any(|mapping| mapping.status == LegacyMappingStatus::Unsupported)
        );
        // The redline is retired (D-105): reported, never imported.
        let redline = report
            .mappings
            .iter()
            .find(|mapping| mapping.legacy_field == "redline_threshold")
            .unwrap();
        assert_eq!(redline.status, LegacyMappingStatus::Unsupported);
        assert_eq!(redline.target_field, None);
        assert!(report.candidate.validate().is_ok());
    }

    #[test]
    fn legacy_out_of_range_values_keep_defaults() {
        let legacy: LegacyConfig = serde_json::from_value(serde_json::json!({
            "update_interval_secs": 120.0,
            "color_theme": "neon",
            "network_max_visible": 99
        }))
        .unwrap();
        let report = map_legacy_config(&legacy, &defaults());
        assert_eq!(report.candidate.sampling.interval_ms, 1000);
        assert_eq!(report.candidate.viewer.theme, Theme::Dark);
        assert_eq!(report.candidate.viewer.network_max_visible, 3);
        assert_eq!(
            report
                .mappings
                .iter()
                .filter(|mapping| mapping.status == LegacyMappingStatus::Rejected)
                .count(),
            3
        );
    }
}
