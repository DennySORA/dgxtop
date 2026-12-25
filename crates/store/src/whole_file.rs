//! Files written whole: whoever reads one, the next start after a crash as
//! well, finds all of the old one or all of the new one.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::PRIVATE_FILE_MODE;
use crate::aside::with_ending;

/// Puts `contents` in the place of the file at `path`. When that fails, the
/// file is as it was.
pub(crate) fn replace(path: &Path, contents: &[u8]) -> io::Result<()> {
    replace_after(path, contents, || Ok(()))
}

/// Like [`replace`], after `set_aside` gave the file at `path` another name.
/// It is asked once the new file is complete, so a full disk leaves the old
/// one where it is.
pub(crate) fn replace_after(
    path: &Path,
    contents: &[u8],
    set_aside: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let next = with_ending(path, ".new");
    let replaced = write(&next, contents)
        .and_then(|()| set_aside())
        .and_then(|()| fs::rename(&next, path));
    if replaced.is_err() {
        fs::remove_file(&next).unwrap_or_default();
    }
    replaced
}

fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(PRIVATE_FILE_MODE)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;
    use crate::scratch::Scratch;

    #[test]
    fn a_file_is_replaced_whole_and_stays_private() {
        let folder = Scratch::new();
        let path = folder.path("kept.json");
        // What a crash before the rename left.
        fs::write(folder.path("kept.json.new"), "half of a longer fi").unwrap();
        for contents in ["first", "2nd"] {
            replace(&path, contents.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        }
        assert_eq!(folder.names(), ["kept.json"]);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_failure_leaves_everything_as_it_was() {
        let folder = Scratch::new();
        fs::create_dir(folder.path("directory")).unwrap();
        assert!(replace(&folder.path("directory"), b"text").is_err());
        assert!(replace(&folder.path("no/such/folder"), b"text").is_err());
        assert_eq!(folder.names(), ["directory"]);
    }
}
