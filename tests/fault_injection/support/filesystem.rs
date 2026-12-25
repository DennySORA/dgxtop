//! `FileSystemOps` double: the store's failpoint filesystem plus a fault its
//! failpoints cannot express — a configuration file that cannot be read back
//! once a rename replaced it (EIO), so an uncertain commit cannot be reloaded.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use dgxtop_store::fs::{
    DirectoryLock, FailpointFileSystem, FileFacts, FileSystemOps, LimitedRead, PrivateFile,
    ReadLimitedError,
};

#[derive(Debug)]
pub struct FaultyFileSystem {
    pub failpoints: FailpointFileSystem,
    unreadable_after_rename: PathBuf,
    unreadable: AtomicBool,
}

impl FaultyFileSystem {
    /// `path` reads fail with EIO once a rename replaced it.
    pub fn unreadable_after_rename_of(path: PathBuf) -> Self {
        Self {
            failpoints: FailpointFileSystem::over_real(),
            unreadable_after_rename: path,
            unreadable: AtomicBool::new(false),
        }
    }
}

impl FileSystemOps for FaultyFileSystem {
    fn create_private_file(&self, path: &Path) -> io::Result<PrivateFile> {
        self.failpoints.create_private_file(path)
    }

    fn write_all(&self, file: &mut PrivateFile, bytes: &[u8]) -> io::Result<()> {
        self.failpoints.write_all(file, bytes)
    }

    fn sync_file(&self, file: &PrivateFile) -> io::Result<()> {
        self.failpoints.sync_file(file)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.failpoints.rename(from, to)?;
        if self.unreadable_after_rename == to {
            self.unreadable.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    fn link_new(&self, existing: &Path, new_path: &Path) -> io::Result<()> {
        self.failpoints.link_new(existing, new_path)
    }

    fn sync_directory(&self, directory: &Path) -> io::Result<()> {
        self.failpoints.sync_directory(directory)
    }

    fn read_limited(&self, path: &Path, max_bytes: u64) -> Result<LimitedRead, ReadLimitedError> {
        if self.unreadable_after_rename == path && self.unreadable.load(Ordering::SeqCst) {
            return Err(ReadLimitedError::Io(io::Error::from_raw_os_error(
                libc::EIO,
            )));
        }
        self.failpoints.read_limited(path, max_bytes)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileFacts> {
        self.failpoints.symlink_metadata(path)
    }

    fn list_directory(&self, directory: &Path, max_entries: usize) -> io::Result<Vec<OsString>> {
        self.failpoints.list_directory(directory, max_entries)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.failpoints.remove_file(path)
    }

    fn create_private_dir(&self, path: &Path) -> io::Result<()> {
        self.failpoints.create_private_dir(path)
    }

    fn try_lock_directory(&self, directory: &Path) -> io::Result<Option<DirectoryLock>> {
        self.failpoints.try_lock_directory(directory)
    }

    fn effective_uid(&self) -> u32 {
        self.failpoints.effective_uid()
    }
}
