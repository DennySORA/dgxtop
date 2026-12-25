//! The private directories and the lock of the running instance.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use dgxtop_store::lock::InstanceLock;
use dgxtop_store::paths::{PathError, ensure_private_dir};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "dgxtop-paths-it-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap_or_default();
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn ensure_private_dir_creates_every_missing_level_with_0700() {
    let dir = TempDir::new("create");
    let deep = dir.path().join("a").join("b").join("c");
    ensure_private_dir(&deep).unwrap();
    for level in [dir.path().join("a"), dir.path().join("a/b"), deep.clone()] {
        assert_eq!(mode(&level), 0o700, "{}", level.display());
    }
    // Idempotent on an existing private directory.
    ensure_private_dir(&deep).unwrap();
}

#[test]
fn ensure_private_dir_refuses_unsafe_final_components() {
    let dir = TempDir::new("unsafe");
    let target = dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(matches!(
        ensure_private_dir(&link),
        Err(PathError::Symlink { .. })
    ));
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        ensure_private_dir(&shared),
        Err(PathError::GroupOrWorldWritable { mode: 0o777, .. })
    ));
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(matches!(
        ensure_private_dir(&shared),
        Err(PathError::GroupOrWorldWritable { .. })
    ));
    let file = dir.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(matches!(
        ensure_private_dir(&file),
        Err(PathError::NotADirectory { .. })
    ));
    assert!(matches!(
        ensure_private_dir(Path::new("relative/dir")),
        Err(PathError::RelativeDirectory { .. })
    ));
    // Nothing was created behind the symlink.
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
}

#[test]
fn ensure_private_dir_refuses_directories_owned_by_another_uid() {
    let dir = TempDir::new("foreign");
    // Root gives a directory away, everyone else finds one of root's.
    let foreign = if nix::unistd::geteuid().is_root() {
        std::os::unix::fs::chown(dir.path(), Some(1), None).unwrap();
        dir.path()
    } else {
        Path::new("/usr")
    };
    assert!(matches!(
        ensure_private_dir(foreign),
        Err(PathError::ForeignOwner { .. })
    ));
}

#[test]
fn a_first_start_makes_its_directory_and_locks_it() {
    let dir = TempDir::new("startup");
    let state = dir.path().join("state/dgxtop/v2");
    ensure_private_dir(&state).unwrap();
    let _lock = InstanceLock::acquire(&state).unwrap();
    assert_eq!(mode(&state), 0o700);
}
