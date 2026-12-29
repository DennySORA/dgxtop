//! The fast recorder has a private pair of segments per boot.
//!
//! Rotation replaces only a segment older than the full window. A new boot keeps
//! both old segments until the event containing their readings is durable.
//!
//! Each sync writes just the new batch, on a fresh block, with its own
//! zlib checksum. A torn block cannot invalidate the preceding batch.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use dgxtop_core::event::power::{Frame, Trace, WINDOW_MS};
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;

use crate::PRIVATE_FILE_MODE;

const BLOCK: usize = 4096;
const MARK: &[u8] = b"DGXTOP1\n";
const PREFIX: &str = "power-";
const PRIOR: &str = ".prior";
const TAIL: &str = ".tail";

/// Single writer, protected by the state directory's instance lock.
#[derive(Debug)]
pub struct Ring {
    dir: PathBuf,
    boot: String,
    first_ms: Option<i64>,
    last_ms: Option<i64>,
    file: Option<File>,
}

impl Ring {
    /// Resume the current boot, including after an interrupted write.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory or existing segment is inaccessible.
    pub fn open(dir: &Path, boot: &str) -> io::Result<Self> {
        check_boot(boot)?;
        crate::paths::make_private_dir(dir)?;
        let frames = read_segment(existing(&segment(dir, boot, TAIL))?)?;
        Ok(Self {
            dir: dir.to_owned(),
            boot: boot.to_owned(),
            first_ms: frames.iter().map(|frame| frame.at_ms).min(),
            last_ms: frames.iter().map(|frame| frame.at_ms).max(),
            file: None,
        })
    }

    /// Flush a complete batch before returning. Does nothing for an empty batch.
    ///
    /// # Errors
    ///
    /// Reports any failure to write or sync, including directory entries.
    pub fn append(&mut self, frames: &[Frame]) -> io::Result<()> {
        let Some(at_ms) = frames.iter().map(|frame| frame.at_ms).min() else {
            return Ok(());
        };
        let last = frames
            .iter()
            .map(|frame| frame.at_ms)
            .max()
            .unwrap_or(at_ms);
        let bytes = encode(frames)?;
        if let (Some(start), Some(end)) = (self.first_ms, self.last_ms)
            && (end.saturating_sub(start) >= WINDOW_MS || last < end)
        {
            let prior = segment(&self.dir, &self.boot, PRIOR);
            // An unrelated namesake must not be overwritten by the rename.
            drop(existing(&prior)?);
            fs::rename(segment(&self.dir, &self.boot, TAIL), prior)?;
            self.file = None;
            self.first_ms = None;
            self.last_ms = None;
        }
        if let Some(file) = &self.file {
            write_batch(file, &bytes)?;
        } else {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(PRIVATE_FILE_MODE)
                .custom_flags(libc::O_NOFOLLOW)
                .open(segment(&self.dir, &self.boot, TAIL))?;
            write_batch(&file, &bytes)?;
            self.sync_dir()?;
            self.file = Some(file);
        }
        self.first_ms.get_or_insert(at_ms);
        self.last_ms = Some(last);
        Ok(())
    }

    /// The last window of this boot, ordered by time.
    ///
    /// # Errors
    ///
    /// Returns any error reading the files.
    pub fn recent(&self) -> io::Result<Trace> {
        Self::read_recent(&self.dir, &self.boot)
    }

    /// Read the last window beside the writer without creating a directory or file.
    ///
    /// # Errors
    ///
    /// Returns any error opening or reading the files.
    pub fn read_recent(dir: &Path, boot: &str) -> io::Result<Trace> {
        check_boot(boot)?;
        let path = segment(dir, boot, TAIL);
        let mut tail = existing(&path);
        let mut prior = existing(&segment(dir, boot, PRIOR));
        // A power cut can tear even the first header of the new segment.
        // In that case the other segment is still useful on its own.
        match (&tail, &prior) {
            (Err(e), Ok(Some(_))) if e.kind() == io::ErrorKind::AlreadyExists => tail = Ok(None),
            (Ok(Some(_)), Err(e)) if e.kind() == io::ErrorKind::AlreadyExists => prior = Ok(None),
            _ => {}
        }
        let (mut tail, prior) = (tail?, prior?);
        // A rename between these opens may give both handles the same data.
        // Keeping both handles open also pins them across further rotations.
        if let (Some(a), Some(b)) = (&tail, &prior)
            && a.metadata()?.ino() == b.metadata()?.ino()
        {
            tail = existing(&path)?;
        }
        let mut frames = read_segment(prior)?;
        let mut current = read_segment(tail)?;
        // A backwards clock step starts a new timeline, even in the same boot.
        if let (Some(old), Some(new)) = (frames.last(), current.last())
            && old.at_ms > new.at_ms
        {
            frames.clear();
            if let Some(start) = current.first_mut() {
                start
                    .issues
                    .push("Clock moved back · starting a new trace".to_owned());
            }
        }
        frames.extend(current);
        frames.sort_by_key(|frame| frame.at_ms);
        if let Some(last) = frames.last() {
            let from = last.at_ms.saturating_sub(WINDOW_MS);
            frames.retain(|frame| frame.at_ms >= from);
        }
        Ok(Trace {
            boot: boot.to_owned(),
            frames,
        })
    }

    /// One trace per previous boot still awaiting a durable handoff.
    ///
    /// # Errors
    ///
    /// Returns any error listing or reading the files.
    pub fn previous(&self) -> io::Result<Vec<Trace>> {
        let mut boots = BTreeSet::new();
        for entry in fs::read_dir(&self.dir)? {
            let name = entry?.file_name();
            let Some(name) = name.to_str().and_then(|name| name.strip_prefix(PREFIX)) else {
                continue;
            };
            if let Some(boot) = name.strip_suffix(TAIL).or_else(|| name.strip_suffix(PRIOR))
                && !boot.is_empty()
                && boot != self.boot
            {
                boots.insert(boot.to_owned());
            }
        }
        boots
            .iter()
            .filter_map(|boot| match Self::read_recent(&self.dir, boot) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                result => Some(result),
            })
            .collect()
    }

    /// Release an old boot after its readings were saved with its event.
    ///
    /// # Errors
    ///
    /// Rejects the active boot and reports filesystem errors.
    pub fn retire(&self, boot: &str) -> io::Result<()> {
        check_boot(boot)?;
        if boot == self.boot {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for suffix in [PRIOR, TAIL] {
            let path = segment(&self.dir, boot, suffix);
            if existing(&path)?.is_some() {
                fs::remove_file(path)?;
            }
        }
        self.sync_dir()
    }

    fn sync_dir(&self) -> io::Result<()> {
        File::open(&self.dir)?.sync_all()
    }
}

fn segment(dir: &Path, boot: &str, suffix: &str) -> PathBuf {
    dir.join(format!("{PREFIX}{boot}{suffix}"))
}

fn write_batch(file: &File, bytes: &[u8]) -> io::Result<()> {
    let next = file.metadata()?.len().next_multiple_of(BLOCK as u64);
    file.write_all_at(bytes, next)?;
    file.sync_data()
}

fn check_boot(boot: &str) -> io::Result<()> {
    if boot.is_empty() || boot.contains('/') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn encode(frames: &[Frame]) -> io::Result<Vec<u8>> {
    let raw = serde_json::to_vec(frames).map_err(io::Error::other)?;
    let packed = compress_to_vec_zlib(&raw, 1);
    let mut record = Vec::with_capacity(MARK.len() + 16 + packed.len());
    record.extend_from_slice(MARK);
    record.extend_from_slice(&(raw.len() as u64).to_le_bytes());
    record.extend_from_slice(&(packed.len() as u64).to_le_bytes());
    record.extend_from_slice(&packed);
    Ok(record)
}

fn decode(bytes: &[u8]) -> Option<Vec<Frame>> {
    let (size, bytes) = bytes.strip_prefix(MARK)?.split_first_chunk::<8>()?;
    let (length, bytes) = bytes.split_first_chunk::<8>()?;
    let size = usize::try_from(u64::from_le_bytes(*size)).ok()?;
    let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
    let raw = decompress_to_vec_zlib_with_limit(bytes.get(..length)?, size).ok()?;
    if raw.len() != size {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}

fn existing(path: &Path) -> io::Result<Option<File>> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match opened {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        other => other?,
    };
    let meta = file.metadata()?;
    // A reader can see the new tail between creation and its first write.
    if meta.is_file() && meta.len() == 0 {
        return Ok(None);
    }
    let mut mark = [0; MARK.len()];
    if !meta.is_file() || file.read_at(&mut mark, 0)? != MARK.len() || mark != MARK {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} is not a power segment", path.display()),
        ));
    }
    Ok(Some(file))
}

fn read_segment(file: Option<File>) -> io::Result<Vec<Frame>> {
    let mut frames = Vec::new();
    let Some(mut file) = file else {
        return Ok(frames);
    };
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    for offset in (0..data.len()).step_by(BLOCK) {
        let bytes = &data[offset..];
        if let Some(batch) = decode(bytes) {
            frames.extend(batch);
        } else if bytes.starts_with(MARK)
            && let Some(last) = frames.last_mut()
        {
            last.issues
                .push("Skipped an incomplete power batch".to_owned());
        }
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    fn sample(at_ms: i64) -> Frame {
        Frame {
            at_ms,
            ..Frame::default()
        }
    }

    fn stamps(trace: &Trace) -> Vec<i64> {
        trace.frames.iter().map(|f| f.at_ms).collect()
    }

    #[test]
    fn torn_last_batch_does_not_break_recovery_or_the_next_append() {
        let dir = Scratch::new();
        let mut ring = Ring::open(dir.as_ref(), "first").unwrap();
        ring.append(&[sample(100), sample(50)]).unwrap();
        ring.append(&[sample(150)]).unwrap();
        drop(ring);

        let file = File::options()
            .write(true)
            .open(dir.path("power-first.tail"))
            .unwrap();
        let meta = file.metadata().unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        file.set_len(meta.len() - 1).unwrap();
        let mut resumed = Ring::open(dir.as_ref(), "first").unwrap();
        assert_eq!(stamps(&resumed.recent().unwrap()), [50, 100]);
        resumed.append(&[sample(200)]).unwrap();
        assert_eq!(stamps(&resumed.recent().unwrap()), [50, 100, 200]);
    }

    #[test]
    fn rotation_keeps_the_window_and_a_new_boot_never_touches_it_until_retired() {
        let dir = Scratch::new();
        let mut ring = Ring::open(dir.as_ref(), "first").unwrap();
        for t in [0, 30_000, 30_001, 30_002, 60_001, 60_002] {
            ring.append(&[sample(t)]).unwrap();
        }
        assert_eq!(dir.names().len(), 2);
        drop(ring);

        let mut next = Ring::open(dir.as_ref(), "second").unwrap();
        next.append(&[sample(90_000)]).unwrap();
        let old = next.previous().unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].boot, "first");
        assert_eq!(stamps(&old[0]), [30_002, 60_001, 60_002]);
        assert!(next.retire("second").is_err());
        next.retire("first").unwrap();
        assert_eq!(next.previous().unwrap(), []);
        assert_eq!(stamps(&next.recent().unwrap()), [90_000]);
    }

    #[test]
    fn clock_steps_and_unrelated_files_cannot_pollute_the_new_trace() {
        let dir = Scratch::new();
        let path = dir.path("power-unrelated.tail");
        fs::write(&path, "other log").unwrap();
        let mut ring = Ring::open(dir.as_ref(), "here").unwrap();
        ring.append(&[sample(100_000)]).unwrap();
        ring.append(&[sample(80_000)]).unwrap();
        let now = Ring::read_recent(dir.as_ref(), "here").unwrap();
        assert_eq!(stamps(&now), [80_000]);
        assert_eq!(
            now.frames[0].issues,
            ["Clock moved back · starting a new trace"]
        );
        assert_eq!(ring.previous().unwrap(), []);
        assert!(ring.retire("unrelated").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "other log");
    }

    #[test]
    fn interruption_just_after_rotation_keeps_the_previous_segment() {
        let dir = Scratch::new();
        let mut ring = Ring::open(dir.as_ref(), "first").unwrap();
        for t in [0, 30_000, 30_001] {
            ring.append(&[sample(t)]).unwrap();
        }
        drop(ring);
        fs::write(dir.path("power-first.tail"), &MARK[..3]).unwrap();
        let next = Ring::open(dir.as_ref(), "second").unwrap();
        assert_eq!(stamps(&next.previous().unwrap()[0]), [0, 30_000]);
    }
}
