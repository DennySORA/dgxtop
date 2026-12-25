//! Structural contracts that types alone cannot show, checked from the
//! repository files; `scripts/check_boundaries.py` checks the dependencies
//! between the crates (AT01, AT05, AT11, AT34, AT20, AT37).

use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(relative: &str) -> String {
    std::fs::read_to_string(repository().join(relative))
        .unwrap_or_else(|error| panic!("{relative}: {error}"))
}

/// Code lines of every `.rs` file under `dir`, without line comments and
/// without the test module that closes a file: a test may start a process.
fn code_lines(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut lines = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for line in text.lines().take_while(|line| *line != "mod tests {") {
                    let code = line.split("//").next().unwrap_or_default();
                    lines.push((path.clone(), code.to_owned()));
                }
            }
        }
    }
    lines
}

#[test]
fn collectors_manager_and_viewer_never_touch_files_processes_or_sockets() {
    // Collectors only compute, the Manager reaches I/O through ports, and the
    // Controller/Viewer only translate input and draw (AT01, AT05, AT11);
    // the state, the history and the compression keep data in memory and
    // reach files through the store's ports (D-79).
    let forbidden = ["std::fs", "std::process", "std::net", "Command::new"];
    for crate_dir in [
        "collectors",
        "manager",
        "ui",
        "state",
        "history",
        "compression",
    ] {
        let source = repository().join("crates").join(crate_dir).join("src");
        for (path, line) in code_lines(&source) {
            for pattern in forbidden {
                assert!(
                    !line.contains(pattern),
                    "{} uses {pattern}: {line}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn only_the_supervisor_launches_processes_and_nothing_runs_nvidia_smi() {
    // AT34: no resident nvidia-smi; hosts are the same binary, no shell.
    // Runtime code only: build scripts run at compile time.
    let crates = repository().join("crates");
    for crate_entry in std::fs::read_dir(&crates).unwrap().flatten() {
        let source = crate_entry.path().join("src");
        if !source.is_dir() {
            continue;
        }
        for (path, line) in code_lines(&source) {
            let relative = path
                .strip_prefix(&crates)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert!(!line.contains("nvidia-smi"), "{relative}: {line}");
            if line.contains("Command::new") {
                assert_eq!(
                    relative, "runtime/src/supervisor/launch.rs",
                    "only the host launcher may spawn processes: {line}"
                );
            }
        }
    }
}

#[test]
fn the_release_gate_matches_version_and_target_lines_exactly_and_checks_sqlite() {
    let release = read(".github/workflows/release.yml");
    let checks: Vec<&str> = release
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("grep ") && line.ends_with("version.txt"))
        .collect();
    let version = "grep -qxF \"dgxtop ${GITHUB_REF_NAME#v}\" version.txt";
    let target = "grep -qxF \"target: ${{ matrix.target }}\" version.txt";
    assert!(checks.contains(&version), "{checks:?}");
    assert!(checks.contains(&target), "{checks:?}");
    assert!(
        checks
            .iter()
            .any(|line| line.contains("runtime gate >= 3\\.51\\.3: ok")),
        "the artifact's SQLite runtime gate is not checked: {checks:?}"
    );
    assert_eq!(checks.len(), 3, "{checks:?}");
}

#[test]
fn workflows_pin_actions_by_commit_and_build_from_the_lock_file() {
    for workflow in [
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        ".github/workflows/install.yml",
    ] {
        for line in read(workflow).lines().map(str::trim) {
            if let Some(action) = line
                .strip_prefix("- uses: ")
                .or_else(|| line.strip_prefix("uses: "))
            {
                let reference = action.split_whitespace().next().unwrap_or_default();
                // A workflow of this repository runs from the caller's commit.
                if let Some(local) = reference.strip_prefix("./") {
                    assert!(
                        repository().join(local).is_file(),
                        "{workflow}: no such workflow: {reference}"
                    );
                    continue;
                }
                let sha = reference.rsplit('@').next().unwrap_or_default();
                assert!(
                    sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
                    "{workflow}: action not pinned to a commit: {reference}"
                );
            }
            let cargo_build_step = [
                "cargo build",
                "cargo test",
                "cargo clippy",
                "cargo check",
                "cargo metadata",
            ]
            .iter()
            .any(|command| line.contains(command));
            if cargo_build_step {
                assert!(
                    line.contains("--locked"),
                    "{workflow}: not --locked: {line}"
                );
            }
        }
    }
}

/// The release page shows `docs/releases/<tag>.md` (D-102): the version the
/// workspace is at must have its notes, so the PR that bumps it brings them.
#[test]
fn the_workspace_version_has_its_release_notes() {
    let tag = format!("v{}", env!("CARGO_PKG_VERSION"));
    let notes = read(&format!("docs/releases/{tag}.md"));
    assert!(
        notes.contains(&tag),
        "docs/releases/{tag}.md must name {tag}"
    );
    let workflow = read(".github/workflows/release.yml");
    assert!(workflow.contains("body_path: docs/releases/${{ github.ref_name }}.md"));
}

/// Whether git tracks the lock file can only be checked once it is committed;
/// this guards what the tree itself controls.
#[test]
fn the_lock_file_exists_is_not_ignored_and_the_toolchain_is_pinned_like_ci() {
    assert!(repository().join("Cargo.lock").is_file());
    let ignored = read(".gitignore");
    assert!(
        !ignored.lines().any(|line| line.trim() == "Cargo.lock"),
        "Cargo.lock must not be ignored"
    );
    let toolchain = read("rust-toolchain.toml");
    let pinned = toolchain
        .lines()
        .find_map(|line| line.trim().strip_prefix("channel = "))
        .map(|value| value.trim_matches('"').to_owned())
        .expect("rust-toolchain.toml pins a channel");
    for workflow in [".github/workflows/ci.yml", ".github/workflows/release.yml"] {
        assert!(
            read(workflow).contains(&format!("RUST_TOOLCHAIN: \"{pinned}\"")),
            "{workflow} must build with the pinned toolchain {pinned}"
        );
    }
}
