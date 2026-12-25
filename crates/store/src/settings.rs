//! The settings' file: read once at the start, written whole after a change.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use dgxtop_core::config::{FileContents, Settings};

use crate::aside::{retire, set_unusable_aside};
use crate::paths::make_private_dir;
use crate::whole_file;

/// What the file at `path` says; `None` without one.
///
/// # Errors
///
/// Returns the operating system's error, or the parser's with the line and
/// the column.
pub fn read(path: &Path) -> io::Result<Option<FileContents>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(Settings::from_json(&text)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// What the first save finds in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Previous {
    /// No file, or one that says no more than a save writes.
    Replaceable,
    /// The file of an earlier dgxtop ([`FileContents::older`]), which stays
    /// beside the new one.
    Earlier,
    /// A file that cannot be read, which stays as well.
    Unusable,
}

/// The settings' file as something to write.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    previous: Previous,
}

impl SettingsFile {
    #[must_use]
    pub const fn new(path: PathBuf, previous: Previous) -> Self {
        Self { path, previous }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// # Errors
    ///
    /// Returns the operating system's error; the file is as it was.
    pub fn save(&mut self, settings: &Settings) -> io::Result<()> {
        // The first save of a new user is also the first to need the folder.
        if let Some(folder) = self.path.parent() {
            make_private_dir(folder)?;
        }
        // A link to a file elsewhere stays a link.
        let path = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let text = settings.to_json();
        whole_file::replace_after(&path, text.as_bytes(), || self.set_previous_aside(&path))
    }

    fn set_previous_aside(&mut self, path: &Path) -> io::Result<()> {
        let set_aside = match self.previous {
            Previous::Replaceable => return Ok(()),
            Previous::Earlier => retire(path),
            Previous::Unusable => set_unusable_aside(path),
        };
        match set_aside {
            // Deleted meanwhile, it leaves nothing to keep.
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => {
                self.previous = Previous::Replaceable;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, symlink};

    use dgxtop_core::config::Theme;

    use super::*;
    use crate::scratch::Scratch;

    fn themed(theme: Theme) -> Settings {
        Settings {
            theme,
            ..Settings::default()
        }
    }

    fn settings_in(path: &Path) -> Settings {
        read(path).unwrap().unwrap().settings
    }

    #[test]
    fn the_next_start_reads_what_was_saved() {
        let folder = Scratch::new();
        let path = folder.path("config/dgxtop/config.json");
        assert_eq!(read(&path).unwrap(), None);
        let mut file = SettingsFile::new(path.clone(), Previous::Replaceable);
        for theme in [Theme::Green, Theme::Cyan] {
            file.save(&themed(theme)).unwrap();
            assert_eq!(settings_in(&path), themed(theme));
        }
        let made = fs::read_dir(path.parent().unwrap()).unwrap();
        assert_eq!(made.count(), 1);
        for (made, mode) in [("config", 0o700), ("config/dgxtop/config.json", 0o600)] {
            let found = fs::metadata(folder.path(made)).unwrap();
            assert_eq!(found.mode() & 0o777, mode, "{made}");
        }
    }

    #[test]
    fn the_file_of_an_earlier_dgxtop_is_kept_beside_the_first_save() {
        const EARLIER_FILE: &str = r#"{"revision": 41, "viewer": {"theme": "amber", "fps": 4}}"#;

        let folder = Scratch::new();
        let path = folder.path("config.json");
        fs::write(&path, EARLIER_FILE).unwrap();
        let found = read(&path).unwrap().unwrap();
        assert_eq!(found.settings, themed(Theme::Amber));
        assert!(found.older);
        let mut file = SettingsFile::new(path.clone(), Previous::Earlier);
        file.save(&themed(Theme::Green)).unwrap();
        file.save(&themed(Theme::Cyan)).unwrap();
        let kept = folder.path("config.json.before-3");
        assert_eq!(fs::read_to_string(kept).unwrap(), EARLIER_FILE);
        assert_eq!(settings_in(&path), themed(Theme::Cyan));
        assert_eq!(folder.names(), ["config.json", "config.json.before-3"]);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_set_aside_by_the_first_save() {
        let folder = Scratch::new();
        let path = folder.path("config.json");
        fs::write(&path, "half of a fi").unwrap();
        let mut file = SettingsFile::new(path.clone(), Previous::Unusable);
        file.save(&themed(Theme::Green)).unwrap();
        file.save(&themed(Theme::Cyan)).unwrap();
        let kept = folder.path("config.json.unusable");
        assert_eq!(fs::read_to_string(kept).unwrap(), "half of a fi");
        assert_eq!(settings_in(&path), themed(Theme::Cyan));
    }

    /// The settings are where they were when the new file cannot be
    /// written, and the next save tries again.
    #[test]
    fn a_failed_save_leaves_the_file_in_its_place() {
        let folder = Scratch::new();
        let path = folder.path("config.json");
        fs::write(&path, "{\"revision\": 41}").unwrap();
        fs::create_dir(folder.path("config.json.new")).unwrap();
        let mut file = SettingsFile::new(path.clone(), Previous::Earlier);
        assert!(file.save(&themed(Theme::Green)).is_err());
        assert_eq!(folder.names(), ["config.json", "config.json.new"]);
        fs::remove_dir(folder.path("config.json.new")).unwrap();
        file.save(&themed(Theme::Green)).unwrap();
        assert_eq!(folder.names(), ["config.json", "config.json.before-3"]);
        assert_eq!(settings_in(&path), themed(Theme::Green));
    }

    #[test]
    fn a_link_to_the_file_stays_a_link() {
        let folder = Scratch::new();
        let (real, link) = (folder.path("dotfiles.json"), folder.path("config.json"));
        fs::write(&real, "{}").unwrap();
        symlink(&real, &link).unwrap();
        SettingsFile::new(link.clone(), Previous::Replaceable)
            .save(&themed(Theme::Green))
            .unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(settings_in(&real), themed(Theme::Green));
    }

    #[test]
    fn what_cannot_be_read_says_why() {
        let folder = Scratch::new();
        let path = folder.path("config.json");
        fs::write(&path, "{\n  \"viewer\": oops\n}").unwrap();
        let message = read(&path).unwrap_err().to_string();
        assert!(message.contains("line 2 column 13"), "{message}");
        assert_eq!(
            read(folder.as_ref()).unwrap_err().kind(),
            io::ErrorKind::IsADirectory
        );
    }
}
