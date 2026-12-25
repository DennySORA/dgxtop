//! The files of `/proc` and `/sys`, below a root a test can replace.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use dgxtop_core::metric::Scalar;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::{Answer, Missing};
use dgxtop_core::text::sanitize_display;

/// The longest text taken from one file: the kernel's are small.
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// Enough for every file read each beat on a machine with hundreds of CPUs,
/// so a file is one read and its end.
const USUAL_TEXT_BYTES: usize = 64 * 1024;
/// Enough for a file that says one thing, which is most of them.
const SHORT_TEXT_BYTES: usize = 4 * 1024;
const MAX_LABEL_BYTES: usize = 64;

/// The host's files, or a copy of some of them.
#[derive(Debug, Clone)]
pub struct Root(PathBuf);

impl Root {
    #[must_use]
    pub fn host() -> Self {
        Self::new("/")
    }

    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// Where `path`, written as on the host, is.
    #[must_use]
    pub fn place(&self, path: &str) -> PathBuf {
        self.0.join(path.trim_start_matches('/'))
    }

    /// The text of a file that is read now and then.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it cannot be read, or that
    /// it is no text.
    pub fn text(&self, path: &str) -> io::Result<String> {
        let mut text = vec![0; SHORT_TEXT_BYTES];
        let length = self.bytes(path, &mut text)?.len();
        text.truncate(length);
        String::from_utf8(text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// The bytes of a file that is read once, in `buffer`, which only saves
    /// the room.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it cannot be read.
    pub fn bytes<'buffer>(
        &self,
        path: &str,
        buffer: &'buffer mut Vec<u8>,
    ) -> io::Result<&'buffer [u8]> {
        let length = read_whole(&File::open(self.place(path))?, buffer)?;
        Ok(&buffer[..length])
    }

    /// The same without the line's end; `None` where it cannot be read or
    /// says nothing.
    #[must_use]
    pub fn word(&self, path: &str) -> Option<String> {
        let text = self.text(path).ok()?;
        Some(text.trim().to_owned()).filter(|word| !word.is_empty())
    }

    /// What a driver or the firmware calls something, fit for a screen;
    /// `None` where it says nothing.
    #[must_use]
    pub fn label(&self, path: &str) -> Option<String> {
        label(&self.word(path)?)
    }

    /// What the ids of a device's sources call it: its driver's `name` and
    /// where the link `device` leads below `/sys/devices`. The number the
    /// kernel gives it may be another after the next boot, its place stays.
    #[must_use]
    pub fn device_key(&self, name: &str, device: &str) -> String {
        self.real_path(device).map_or_else(
            |_nowhere| name.to_owned(),
            |place| {
                let place = place.strip_prefix("/sys/devices").unwrap_or(&place);
                format!("{name}@{}", place.display())
            },
        )
    }

    /// What a folder holds, in order.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it cannot be listed.
    pub fn names(&self, path: &str) -> io::Result<Vec<String>> {
        let entries = fs::read_dir(self.place(path))?;
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        names.sort_unstable();
        Ok(names)
    }

    /// Where a link points.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it is no link.
    pub fn link(&self, path: &str) -> io::Result<PathBuf> {
        fs::read_link(self.place(path))
    }

    /// The path without its links, written as on the host.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when nothing is there.
    pub fn real_path(&self, path: &str) -> io::Result<PathBuf> {
        let real = fs::canonicalize(self.place(path))?;
        let below = real.strip_prefix(&self.0).map(|it| Path::new("/").join(it));
        Ok(below.unwrap_or(real))
    }

    #[must_use]
    pub fn exists(&self, path: &str) -> bool {
        self.place(path).exists()
    }

    /// The user something belongs to.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when nothing is there.
    pub fn owner(&self, path: &str) -> io::Result<u32> {
        Ok(fs::metadata(self.place(path))?.uid())
    }

    /// The file at `path`, to be read every beat.
    #[must_use]
    pub fn keep(&self, path: &str) -> KeptFile {
        KeptFile::at(self.place(path))
    }
}

/// A file that is read again and again. It stays open: the kernel writes its
/// text anew for every reading that begins at its start, and finding it by
/// its path costs more than that.
#[derive(Debug)]
pub struct KeptFile {
    path: PathBuf,
    file: Option<File>,
}

impl KeptFile {
    const fn at(path: PathBuf) -> Self {
        Self { path, file: None }
    }

    /// Its text now, in `buffer`, which only saves the room.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when it cannot be read, or that
    /// it is no text.
    pub fn text<'buffer>(&mut self, buffer: &'buffer mut Vec<u8>) -> io::Result<&'buffer str> {
        self.read(buffer, read_whole)
    }

    /// What one read gives of it: all of a file the kernel writes in one go
    /// (a number, `/proc/stat`), the first page of a longer table. Looking
    /// for the end makes the kernel work out the next page.
    ///
    /// # Errors
    ///
    /// As [`Self::text`].
    pub fn start<'buffer>(&mut self, buffer: &'buffer mut Vec<u8>) -> io::Result<&'buffer str> {
        self.read(buffer, |file, buffer| read_on(file, buffer, 0))
    }

    /// The number it holds now.
    ///
    /// # Errors
    ///
    /// Returns why there is none.
    pub fn number<T: FromStr>(&mut self, buffer: &mut Vec<u8>) -> Result<T, Missing> {
        let text = self.start(buffer).map_err(|error| missing(&error))?;
        text.trim()
            .parse()
            .map_err(|_error: T::Err| Missing::Invalid)
    }

    /// The level it holds now as a driver writes it, a whole number of a
    /// unit of which `divisor` make one of the metric's.
    ///
    /// # Errors
    ///
    /// Returns why there is none.
    pub fn level(&mut self, buffer: &mut Vec<u8>, divisor: f64) -> Answer {
        let written: i64 = self.number(buffer)?;
        Ok(Scalar::Real(written.to_f64_lossy() / divisor))
    }

    fn read<'buffer>(
        &mut self,
        buffer: &'buffer mut Vec<u8>,
        read: fn(&File, &mut Vec<u8>) -> io::Result<usize>,
    ) -> io::Result<&'buffer str> {
        let was_open = self.file.is_some();
        let length = match self.fill(buffer, read) {
            // The device behind it was replaced: its path leads to the new
            // one. A driver with nothing to say yet has not gone.
            Err(error) if was_open && error.kind() != io::ErrorKind::WouldBlock => {
                self.file = None;
                self.fill(buffer, read)?
            }
            length => length?,
        };
        std::str::from_utf8(&buffer[..length])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn fill(
        &mut self,
        buffer: &mut Vec<u8>,
        read: fn(&File, &mut Vec<u8>) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let file = match &mut self.file {
            Some(file) => file,
            closed => closed.insert(File::open(&self.path)?),
        };
        read(file, buffer)
    }
}

/// `text` as it fits on a screen; `None` where nothing is left of it.
pub(crate) fn label(text: &str) -> Option<String> {
    let label = sanitize_display(text, MAX_LABEL_BYTES);
    Some(label.trim().to_owned()).filter(|label| !label.is_empty())
}

/// Reads `file` from its start to its end: how much that is.
fn read_whole(file: &File, buffer: &mut Vec<u8>) -> io::Result<usize> {
    let mut length = 0;
    loop {
        match read_on(file, buffer, length)? {
            0 => return Ok(length),
            read => length += read,
        }
    }
}

/// One read behind the `length` bytes read before: how much that adds.
fn read_on(file: &File, buffer: &mut Vec<u8>, length: usize) -> io::Result<usize> {
    if length == buffer.len() {
        let room = (length * 2).clamp(USUAL_TEXT_BYTES, MAX_TEXT_BYTES);
        buffer.resize(room, 0);
    }
    loop {
        match file.read_at(&mut buffer[length..], length as u64) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            read => return read,
        }
    }
}

/// Why there is no value when a file cannot be read.
#[must_use]
pub fn missing(error: &io::Error) -> Missing {
    match error.kind() {
        io::ErrorKind::NotFound => Missing::Removed,
        io::ErrorKind::PermissionDenied => Missing::PermissionDenied,
        io::ErrorKind::InvalidData => Missing::Invalid,
        _ => match error.raw_os_error() {
            // The driver has the file and nothing to say in it.
            Some(libc::ENODATA | libc::EOPNOTSUPP | libc::ENXIO) => Missing::Unsupported,
            // The device or the process went while its file was open.
            Some(libc::ENODEV | libc::ESRCH) => Missing::Removed,
            _ => Missing::Failed,
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A copy of some of the host's files, gone with the test.
    #[derive(Debug)]
    pub(crate) struct Tree(PathBuf);

    impl Tree {
        pub(crate) fn new(name: &str) -> Self {
            let folder = format!("dgxtop-files-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(folder);
            fs::create_dir_all(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }

        pub(crate) fn root(&self) -> Root {
            Root::new(&self.0)
        }

        /// Writes a file, and the folders it is in.
        pub(crate) fn write(&self, path: &str, text: &str) {
            let place = self.made(path);
            fs::write(place, text).unwrap();
        }

        /// Makes a file one that is no text, so that it cannot be read. One
        /// that is removed can be, by who has it open: the kernel's cannot.
        pub(crate) fn spoil(&self, path: &str) {
            fs::write(self.made(path), [0xff]).unwrap();
        }

        /// Gives a folder another name. Who has a file of it open keeps it, as
        /// with one of the kernel's.
        pub(crate) fn rename(&self, from: &str, to: &str) {
            fs::rename(self.root().place(from), self.made(to)).unwrap();
        }

        /// Links `path` to `target`, both written as on the host.
        pub(crate) fn link(&self, path: &str, target: &str) {
            let place = self.made(path);
            std::os::unix::fs::symlink(self.root().place(target), place).unwrap();
        }

        /// Makes `path` a link that says `text`, which leads nowhere: the
        /// kernel names a namespace so.
        pub(crate) fn say(&self, path: &str, text: &str) {
            std::os::unix::fs::symlink(text, self.made(path)).unwrap();
        }

        /// Removes a file, a link or a folder with all it holds.
        pub(crate) fn remove(&self, path: &str) {
            let place = self.root().place(path);
            if fs::symlink_metadata(&place).unwrap().is_dir() {
                fs::remove_dir_all(place).unwrap();
            } else {
                fs::remove_file(place).unwrap();
            }
        }

        fn made(&self, path: &str) -> PathBuf {
            let place = self.root().place(path);
            fs::create_dir_all(place.parent().unwrap()).unwrap();
            place
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    #[test]
    fn a_kept_file_tells_what_it_holds_now() {
        let tree = Tree::new("kept");
        let root = tree.root();
        let mut buffer = Vec::new();
        let mut kept = root.keep("/sys/value");
        let gone = kept.number::<u64>(&mut buffer);
        assert_eq!(gone, Err(Missing::Removed));
        tree.write("/sys/value", "123456\n");
        assert_eq!(kept.number::<u64>(&mut buffer), Ok(123_456));
        tree.write("/sys/value", "-7500\n");
        assert_eq!(kept.number::<i64>(&mut buffer), Ok(-7_500));
        assert_eq!(kept.level(&mut buffer, 1e3), Ok(Scalar::Real(-7.5)));
        assert_eq!(kept.number::<u64>(&mut buffer), Err(Missing::Invalid));
        let long = "9".repeat(USUAL_TEXT_BYTES * 3);
        tree.write("/sys/value", &long);
        assert_eq!(kept.text(&mut buffer).unwrap(), long);
        assert_eq!(root.text("/sys/value").unwrap(), long);
        assert_eq!(root.word("/sys/none"), None);
    }

    #[test]
    fn paths_are_written_as_on_the_host() {
        let tree = Tree::new("paths");
        let root = tree.root();
        tree.write("/sys/devices/a/name", "\u{1b}[31mchip\u{7} 1\n");
        tree.link("/sys/link", "/sys/devices/a");
        assert_eq!(root.names("/sys").unwrap(), ["devices", "link"]);
        let real = root.real_path("/sys/link").unwrap();
        assert_eq!(real, Path::new("/sys/devices/a"));
        assert!(root.link("/sys/link").unwrap().ends_with("sys/devices/a"));
        assert!(root.exists("/sys/link") && !root.exists("/sys/other"));
        assert_eq!(root.label("/sys/link/name").as_deref(), Some("chip 1"));
        assert_eq!(root.device_key("chip", "/sys/link"), "chip@a");
        assert_eq!(root.device_key("chip", "/sys/none"), "chip");
    }
}
