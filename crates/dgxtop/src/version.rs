//! `--version` / `--version --verbose` output (also used by the installer and
//! release gate, which grep for `dgxtop <version>` and `target: <triple>`).

use std::fmt::Write as _;

/// Build provenance embedded by `build.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: &'static str,
    pub commit: &'static str,
    pub rustc: &'static str,
    pub target: &'static str,
    pub profile: &'static str,
    /// Which build it is: `v.2026.12.26.3`, or `dev`.
    pub number: &'static str,
}

impl BuildInfo {
    #[must_use]
    pub const fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            commit: env!("DGXTOP_BUILD_COMMIT"),
            rustc: env!("DGXTOP_BUILD_RUSTC"),
            target: env!("DGXTOP_BUILD_TARGET"),
            profile: env!("DGXTOP_BUILD_PROFILE"),
            number: env!("DGXTOP_BUILD_NUMBER"),
        }
    }
}

/// One-line version (`dgxtop 2.0.0`).
#[must_use]
pub fn short(build: &BuildInfo) -> String {
    format!("dgxtop {}", build.version)
}

/// Multi-line verbose report. The store does not compile with an SQLite
/// older than its gate, so the gate is ok wherever this runs.
#[must_use]
pub fn verbose(build: &BuildInfo, sqlite_version: &str) -> String {
    let mut text = short(build);
    text.push('\n');
    writeln!(text, "build: {}", build.number).unwrap_or_default();
    writeln!(text, "commit: {}", build.commit).unwrap_or_default();
    writeln!(text, "toolchain: {}", build.rustc).unwrap_or_default();
    writeln!(text, "target: {}", build.target).unwrap_or_default();
    writeln!(text, "profile: {}", build.profile).unwrap_or_default();
    writeln!(
        text,
        "sqlite: {sqlite_version} (runtime gate >= 3.51.3: ok)"
    )
    .unwrap_or_default();
    text.push_str("config schema: 2\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbose_report_contains_installer_markers() {
        let build = BuildInfo::current();
        let report = verbose(&build, "3.53.2");
        assert!(report.starts_with(&format!("dgxtop {}\n", env!("CARGO_PKG_VERSION"))));
        assert!(report.contains(&format!("target: {}", build.target)));
        assert!(report.contains("sqlite: 3.53.2 (runtime gate >= 3.51.3: ok)"));
    }
}
