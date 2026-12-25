//! dgxtop deletes no data file it finds: one it has no more use for gets
//! another name in the same folder.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// The files `SQLite` keeps beside a database, which go where it goes.
const JOURNALS: [&str; 2] = ["-wal", "-shm"];

/// Sets a file aside that dgxtop 3 no longer uses, as `<name>.before-3`, or
/// under the next free name (`.before-3.1`, …). Returns where it went.
pub(crate) fn retire(path: &Path) -> io::Result<PathBuf> {
    let first = with_ending(path, ".before-3");
    let others = (1..).map(|number: u32| with_ending(&first, &format!(".{number}")));
    for aside in std::iter::once(first.clone()).chain(others) {
        if !is_there(&aside)? {
            rename(path, &aside)?;
            return Ok(aside);
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Sets a file aside that cannot be used, as `<name>.unusable`; only the
/// latest such file is kept. Returns where it went.
pub(crate) fn set_unusable_aside(path: &Path) -> io::Result<PathBuf> {
    let aside = with_ending(path, ".unusable");
    for journal in JOURNALS {
        // Beside another database it would be taken for that one's.
        absent_is_fine(std::fs::remove_file(with_ending(&aside, journal)))?;
    }
    rename(path, &aside)?;
    Ok(aside)
}

fn rename(path: &Path, aside: &Path) -> io::Result<()> {
    std::fs::rename(path, aside)?;
    for journal in JOURNALS {
        absent_is_fine(std::fs::rename(
            with_ending(path, journal),
            with_ending(aside, journal),
        ))?;
    }
    Ok(())
}

/// The path in the same folder whose name goes on with `ending`.
pub(crate) fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(ending);
    PathBuf::from(name)
}

fn is_there(path: &Path) -> io::Result<bool> {
    absent_is_fine(std::fs::symlink_metadata(path).map(|_| ())).map(|found| found.is_some())
}

/// `None` for a file that is not there.
fn absent_is_fine(done: io::Result<()>) -> io::Result<Option<()>> {
    match done {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        done => done.map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    fn write(folder: &Scratch, name: &str, text: &str) {
        std::fs::write(folder.path(name), text).unwrap();
    }

    fn read(folder: &Scratch, name: &str) -> String {
        std::fs::read_to_string(folder.path(name)).unwrap()
    }

    /// A retired file takes its journals along and never the place of
    /// another one.
    #[test]
    fn a_retired_file_takes_a_free_name() {
        let folder = Scratch::new();
        for text in ["first", "second", "third"] {
            write(&folder, "old.sqlite3", text);
            write(&folder, "old.sqlite3-wal", text);
            retire(&folder.path("old.sqlite3")).unwrap();
        }
        assert_eq!(
            folder.names(),
            [
                "old.sqlite3.before-3",
                "old.sqlite3.before-3-wal",
                "old.sqlite3.before-3.1",
                "old.sqlite3.before-3.1-wal",
                "old.sqlite3.before-3.2",
                "old.sqlite3.before-3.2-wal",
            ]
        );
        assert_eq!(read(&folder, "old.sqlite3.before-3"), "first");
        assert_eq!(read(&folder, "old.sqlite3.before-3.2-wal"), "third");
        assert!(
            retire(&folder.path("old.sqlite3")).is_err(),
            "nothing there"
        );
    }

    /// Of the files that could not be used the latest is kept, without the
    /// journal of the one before it.
    #[test]
    fn the_latest_unusable_file_is_kept() {
        let folder = Scratch::new();
        write(&folder, "bars.sqlite3", "first");
        write(&folder, "bars.sqlite3-wal", "first");
        set_unusable_aside(&folder.path("bars.sqlite3")).unwrap();
        assert_eq!(read(&folder, "bars.sqlite3.unusable-wal"), "first");
        write(&folder, "bars.sqlite3", "second");
        set_unusable_aside(&folder.path("bars.sqlite3")).unwrap();
        assert_eq!(folder.names(), ["bars.sqlite3.unusable"]);
        assert_eq!(read(&folder, "bars.sqlite3.unusable"), "second");
    }
}
