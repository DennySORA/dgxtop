//! XDG path resolution and private directory handling.
//!
//! * Settings: `$XDG_CONFIG_HOME/dgxtop/v2/config.json`, falling back to
//!   `$HOME/.config/dgxtop/v2/config.json`.
//! * State: `$XDG_STATE_HOME/dgxtop/v2/` (fallback `$HOME/.local/state/dgxtop/v2/`)
//!   holding the histories' databases, `dgxtop.log`, `instance.lock` and the
//!   like.
//! * Relative XDG values are ignored with a diagnostic note; explicit
//!   overrides must be absolute.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use thiserror::Error;

pub const INSTANCE_LOCK_NAME: &str = "instance.lock";

/// The folder of dgxtop's files under the XDG base directories; `v2` is the
/// second version of their formats.
const FILES: &str = "dgxtop/v2";

const XDG_CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const XDG_STATE_HOME: &str = "XDG_STATE_HOME";
const HOME: &str = "HOME";

/// Mode of a directory made here.
const PRIVATE_DIR_MODE: u32 = 0o700;
/// Mode bits that let others change what a directory holds.
const WRITABLE_BY_OTHERS: u32 = 0o022;

/// The value of an environment variable; `None` when it is unset or not
/// UTF-8.
type Environment<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Path resolution or directory safety failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PathError {
    #[error("HOME is not set; cannot derive the default {purpose} directory")]
    HomeMissing { purpose: &'static str },
    #[error("HOME must be an absolute path, got {0:?}")]
    HomeNotAbsolute(String),
    #[error("{flag} must be an absolute path, got {path:?}")]
    OverrideNotAbsolute { flag: &'static str, path: String },
    #[error("{flag} must name a file, got {path:?}")]
    OverrideWithoutFileName { flag: &'static str, path: String },
    #[error("{path}: directories must be absolute")]
    RelativeDirectory { path: String },
    #[error("{path}: is a symbolic link; refusing to use it")]
    Symlink { path: String },
    #[error("{path}: not a directory")]
    NotADirectory { path: String },
    #[error("{path}: owned by uid {owner}, expected uid {expected}")]
    ForeignOwner {
        path: String,
        owner: u32,
        expected: u32,
    },
    #[error("{path}: group/world-writable (mode {mode:o}); run `chmod go-w` on it")]
    GroupOrWorldWritable { path: String, mode: u32 },
    #[error("{path}: {operation} failed: {message}")]
    Io {
        path: String,
        operation: &'static str,
        message: String,
    },
}

impl PathError {
    fn io(path: &Path, operation: &'static str, error: &io::Error) -> Self {
        Self::Io {
            path: display(path),
            operation,
            message: dgxtop_core::text::sanitize_message(&error.to_string()),
        }
    }
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

/// Where everything lies that outlives a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatePaths {
    pub config_file: PathBuf,
    pub state_dir: PathBuf,
    /// The Overview History's bars of every size.
    pub history_tiers_database: PathBuf,
    /// The GPU process runs and their bars.
    pub process_history_database: PathBuf,
    pub log_file: PathBuf,
    pub instance_lock: PathBuf,
    /// Diagnostics about ignored environment values.
    pub notes: Vec<String>,
}

impl StatePaths {
    /// Resolves every path; performs no I/O.
    ///
    /// # Errors
    ///
    /// Returns a `PathError` when an override or `HOME` is not absolute, or
    /// `HOME` is needed and not set.
    pub fn resolve(
        env: Environment<'_>,
        config_override: Option<&Path>,
        state_override: Option<&Path>,
    ) -> Result<Self, PathError> {
        let mut notes = Vec::new();
        let config_file = if let Some(path) = config_override {
            validated_file_override("--config", path)?
        } else {
            base_directory(env, XDG_CONFIG_HOME, ".config", "config", &mut notes)?
                .join(FILES)
                .join("config.json")
        };
        let state_dir = if let Some(path) = state_override {
            validated_dir_override("--state-dir", path)?
        } else {
            base_directory(env, XDG_STATE_HOME, ".local/state", "state", &mut notes)?.join(FILES)
        };
        Ok(Self {
            history_tiers_database: state_dir.join("history_tiers.sqlite3"),
            process_history_database: state_dir.join("process_history.sqlite3"),
            log_file: state_dir.join("dgxtop.log"),
            instance_lock: state_dir.join(INSTANCE_LOCK_NAME),
            config_file,
            state_dir,
            notes,
        })
    }
}

fn validated_file_override(flag: &'static str, path: &Path) -> Result<PathBuf, PathError> {
    let path = validated_dir_override(flag, path)?;
    if path.file_name().is_none() || path.as_os_str().to_string_lossy().ends_with('/') {
        return Err(PathError::OverrideWithoutFileName {
            flag,
            path: display(&path),
        });
    }
    Ok(path)
}

fn validated_dir_override(flag: &'static str, path: &Path) -> Result<PathBuf, PathError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Err(PathError::OverrideNotAbsolute {
            flag,
            path: display(path),
        })
    }
}

/// `$XDG_*` when absolute, else `$HOME/<fallback>` with a note when the XDG
/// value was present but relative (the XDG spec says to ignore it).
fn base_directory(
    env: Environment<'_>,
    variable: &str,
    fallback: &str,
    purpose: &'static str,
    notes: &mut Vec<String>,
) -> Result<PathBuf, PathError> {
    match env(variable).filter(|value| !value.is_empty()) {
        Some(value) if Path::new(&value).is_absolute() => return Ok(PathBuf::from(value)),
        Some(value) => notes.push(format!(
            "{variable}={value:?} is not absolute and was ignored; using $HOME/{fallback}"
        )),
        None => {}
    }
    Ok(home_directory(env, purpose)?.join(fallback))
}

fn home_directory(env: Environment<'_>, purpose: &'static str) -> Result<PathBuf, PathError> {
    let home = env(HOME)
        .filter(|value| !value.is_empty())
        .ok_or(PathError::HomeMissing { purpose })?;
    if Path::new(&home).is_absolute() {
        Ok(PathBuf::from(home))
    } else {
        Err(PathError::HomeNotAbsolute(home))
    }
}

/// Makes `path` and what is missing above it, for this user alone. One that
/// is there stays as it is.
pub(crate) fn make_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_DIR_MODE)
        .create(path)
}

/// Makes `path` and what is missing above it, for this user alone, and
/// refuses one that is there but is a symlink, another user's or writable by
/// others. What lies above it is trusted as given.
///
/// # Errors
///
/// Returns a `PathError` that says why the directory cannot be used.
pub fn ensure_private_dir(path: &Path) -> Result<(), PathError> {
    let named = || display(path);
    if !path.is_absolute() {
        return Err(PathError::RelativeDirectory { path: named() });
    }
    match make_private_dir(path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            return Err(PathError::io(path, "mkdir", &error));
        }
        _ => {}
    }
    let found = fs::symlink_metadata(path).map_err(|error| PathError::io(path, "lstat", &error))?;
    if found.is_symlink() {
        return Err(PathError::Symlink { path: named() });
    }
    if !found.is_dir() {
        return Err(PathError::NotADirectory { path: named() });
    }
    let expected = nix::unistd::geteuid().as_raw();
    if found.uid() != expected {
        return Err(PathError::ForeignOwner {
            path: named(),
            owner: found.uid(),
            expected,
        });
    }
    if found.mode() & WRITABLE_BY_OTHERS != 0 {
        return Err(PathError::GroupOrWorldWritable {
            path: named(),
            mode: found.mode() & 0o7777,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use crate::scratch::Scratch;

    /// The paths of somebody whose environment holds `variables`.
    fn resolve(
        variables: &[(&str, &str)],
        config: Option<&str>,
        state: Option<&str>,
    ) -> Result<StatePaths, PathError> {
        let env = |name: &str| {
            let mut found = variables.iter().filter(|(variable, _)| *variable == name);
            found.next().map(|(_, value)| (*value).to_owned())
        };
        StatePaths::resolve(&env, config.map(Path::new), state.map(Path::new))
    }

    const ALICE: (&str, &str) = (HOME, "/home/alice");

    #[test]
    fn xdg_values_win_over_home() {
        let xdg = [
            ALICE,
            (XDG_CONFIG_HOME, "/xdg/config"),
            (XDG_STATE_HOME, "/xdg/state"),
        ];
        let paths = resolve(&xdg, None, None).unwrap();
        assert_eq!(
            paths.config_file,
            PathBuf::from("/xdg/config/dgxtop/v2/config.json")
        );
        assert_eq!(paths.state_dir, PathBuf::from("/xdg/state/dgxtop/v2"));
        assert_eq!(
            paths.history_tiers_database,
            PathBuf::from("/xdg/state/dgxtop/v2/history_tiers.sqlite3")
        );
        assert_eq!(
            paths.log_file,
            PathBuf::from("/xdg/state/dgxtop/v2/dgxtop.log")
        );
        assert_eq!(
            paths.instance_lock,
            PathBuf::from("/xdg/state/dgxtop/v2/instance.lock")
        );
        assert_eq!(paths.notes, [] as [String; 0]);
    }

    #[test]
    fn missing_or_empty_xdg_falls_back_to_home() {
        let paths = resolve(&[ALICE, (XDG_STATE_HOME, "")], None, None).unwrap();
        assert_eq!(
            paths.config_file,
            PathBuf::from("/home/alice/.config/dgxtop/v2/config.json")
        );
        assert_eq!(
            paths.state_dir,
            PathBuf::from("/home/alice/.local/state/dgxtop/v2")
        );
        assert_eq!(paths.notes, [] as [String; 0]);
    }

    #[test]
    fn relative_xdg_is_ignored_with_a_note() {
        let relative = [
            ALICE,
            (XDG_CONFIG_HOME, "relative/config"),
            (XDG_STATE_HOME, "./state"),
        ];
        let paths = resolve(&relative, None, None).unwrap();
        assert_eq!(
            paths.config_file,
            PathBuf::from("/home/alice/.config/dgxtop/v2/config.json")
        );
        assert_eq!(
            paths.state_dir,
            PathBuf::from("/home/alice/.local/state/dgxtop/v2")
        );
        assert_eq!(paths.notes.len(), 2);
        assert!(paths.notes[0].contains("XDG_CONFIG_HOME"));
        assert!(paths.notes[1].contains("XDG_STATE_HOME"));
    }

    #[test]
    fn overrides_must_be_absolute() {
        let given = resolve(&[], Some("/srv/dgxtop.json"), Some("/srv/state")).unwrap();
        assert_eq!(given.config_file, PathBuf::from("/srv/dgxtop.json"));
        assert_eq!(
            given.instance_lock,
            PathBuf::from("/srv/state/instance.lock")
        );
        for (config, state, refused) in [
            (Some("config.json"), None, "--config"),
            (None, Some("state"), "--state-dir"),
        ] {
            assert!(matches!(
                resolve(&[ALICE], config, state),
                Err(PathError::OverrideNotAbsolute { flag, .. }) if flag == refused
            ));
        }
        assert!(matches!(
            resolve(&[ALICE], Some("/"), None),
            Err(PathError::OverrideWithoutFileName { .. })
        ));
    }

    #[test]
    fn home_is_required_and_absolute_when_needed() {
        assert!(matches!(
            resolve(&[], None, None),
            Err(PathError::HomeMissing { purpose: "config" })
        ));
        assert!(matches!(
            resolve(&[(HOME, "home/alice")], None, None),
            Err(PathError::HomeNotAbsolute(_))
        ));
    }

    /// Makes a directory with the bits of `mode`, whatever the umask is.
    fn make_dir(path: &Path, mode: u32) {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn every_missing_level_is_made_for_this_user_alone() {
        let folder = Scratch::new();
        // The second time everything is there.
        for _ in 0..2 {
            ensure_private_dir(&folder.path("a/b/c")).unwrap();
        }
        for level in ["a", "a/b", "a/b/c"] {
            let mode = fs::metadata(folder.path(level)).unwrap().mode();
            assert_eq!(mode & 0o777, 0o700, "{level}");
        }
    }

    #[test]
    fn a_directory_others_could_change_is_refused() {
        let folder = Scratch::new();
        make_dir(&folder.path("target"), 0o700);
        symlink(folder.path("target"), folder.path("link")).unwrap();
        make_dir(&folder.path("world"), 0o777);
        make_dir(&folder.path("group"), 0o770);
        fs::write(folder.path("file"), "x").unwrap();
        let refused = |name: &str| ensure_private_dir(&folder.path(name)).unwrap_err();
        assert!(matches!(refused("link"), PathError::Symlink { .. }));
        assert!(matches!(
            refused("world"),
            PathError::GroupOrWorldWritable { mode: 0o777, .. }
        ));
        assert!(matches!(
            refused("group"),
            PathError::GroupOrWorldWritable { mode: 0o770, .. }
        ));
        assert!(matches!(refused("file"), PathError::NotADirectory { .. }));
        assert!(matches!(
            ensure_private_dir(Path::new("relative/dir")),
            Err(PathError::RelativeDirectory { .. })
        ));
    }

    #[test]
    fn a_directory_of_another_user_is_refused() {
        let folder = Scratch::new();
        let given = folder.path("given");
        // Root gives a directory away, everyone else finds one of root's.
        let foreign = if nix::unistd::geteuid().is_root() {
            make_dir(&given, 0o700);
            std::os::unix::fs::chown(&given, Some(1), None).unwrap();
            given.as_path()
        } else {
            Path::new("/usr")
        };
        assert!(matches!(
            ensure_private_dir(foreign),
            Err(PathError::ForeignOwner { .. })
        ));
    }
}
