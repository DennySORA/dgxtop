//! Which processes run.

use std::fs::File;
use std::io;

use rustix::fs::{RawDir, SeekFrom, seek};

use crate::files::{KeptFile, Root};

/// Room for a thousand entries at a time.
const ENTRIES_BYTES: usize = 32 * 1024;

/// The processes, as `/proc` lists them. The kernel makes the list up for
/// each reader, and of all dgxtop reads the whole of it costs the most. But
/// processes are numbered as they start, listed in that order from wherever a
/// reader asks, and the kernel tells which number it gave last: so a look
/// goes on where the one before ended.
#[derive(Debug)]
pub(super) struct Running {
    root: Root,
    folder: Option<File>,
    /// Its last word is the number given last.
    loads: KeptFile,
    seen: Seen,
    entries: Vec<u8>,
}

/// How far the looks have come.
#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    /// The number given last.
    newest: i32,
    /// Where the last process up to that number stands in the list; its
    /// start until there is one.
    place: u64,
}

/// What one look found.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Look {
    pub pids: Vec<i32>,
    /// Whether these are all that run, not only the last of the list.
    pub is_whole: bool,
    /// The number given last at the look before. What has a higher one
    /// started since, even where that number was another's.
    pub before: i32,
}

impl Running {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            root: root.clone(),
            folder: None,
            loads: root.keep("/proc/loadavg"),
            seen: Seen::default(),
            entries: Vec::with_capacity(ENTRIES_BYTES),
        }
    }

    /// Makes the next look a whole one.
    pub(super) const fn begin_again(&mut self) {
        self.seen.place = 0;
    }

    pub(super) fn look(&mut self, buffer: &mut Vec<u8>) -> io::Result<Look> {
        // Read before the list: what starts between the two is then taken
        // for new twice, not never.
        let newest = self.loads.start(buffer).ok().and_then(newest).unwrap_or(0);
        // Past the highest number they are given from the lowest on again.
        let seen = if newest < self.seen.newest {
            Seen::default()
        } else {
            self.seen
        };
        let folder = match &self.folder {
            Some(folder) => folder,
            None => self.folder.insert(File::open(self.root.place("/proc"))?),
        };
        seek(folder, SeekFrom::Start(seen.place))?;
        let mut pids: Vec<i32> = Vec::new();
        let mut is_ordered = true;
        let (mut next, mut place) = (seen.place, seen.place);
        let mut entries = RawDir::new(folder, self.entries.spare_capacity_mut());
        while let Some(entry) = entries.next() {
            let entry = entry?;
            let here = std::mem::replace(&mut next, entry.next_entry_cookie());
            let name = entry.file_name().to_str().ok();
            let Some(pid) = name.and_then(|name| name.parse().ok()) else {
                continue;
            };
            is_ordered &= pids.last().is_none_or(|before| *before < pid);
            if pid <= newest {
                place = here;
            }
            pids.push(pid);
        }
        let place = if is_ordered { place } else { 0 };
        self.seen = Seen { newest, place };
        Ok(Look {
            pids,
            is_whole: seen.place == 0,
            before: seen.newest,
        })
    }
}

/// The number given last, the last word of `/proc/loadavg`.
fn newest(loads: &str) -> Option<i32> {
    loads.split_ascii_whitespace().next_back()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    /// Only the kernel's own list goes on where another look ended.
    #[test]
    fn a_look_goes_on_where_the_last_one_ended() {
        let mut running = Running::new(&Root::host());
        let mut buffer = Vec::new();
        let own = i32::try_from(std::process::id()).unwrap();
        let first = running.look(&mut buffer).unwrap();
        assert!(first.is_whole && first.pids.contains(&own));
        let second = running.look(&mut buffer).unwrap();
        assert!(!second.is_whole && second.before >= own, "{second:?}");
        assert!(second.pids.len() < first.pids.len());
        running.begin_again();
        assert!(running.look(&mut buffer).unwrap().pids.contains(&own));
    }

    #[test]
    fn numbers_that_begin_anew_make_every_process_new() {
        let tree = Tree::new("running");
        for (path, text) in [("7/stat", ""), ("12/stat", ""), ("sys/kernel", "")] {
            tree.write(&format!("/proc/{path}"), text);
        }
        let mut running = Running::new(&tree.root());
        let mut look = |loads: &str| {
            tree.write("/proc/loadavg", loads);
            let mut look = running.look(&mut Vec::new()).unwrap();
            look.pids.sort_unstable();
            look
        };
        let looks = [
            ("0.1 0.2 0.3 1/2 900\n", 0),
            ("0.1 0.2 0.3 1/2 950\n", 900),
            ("0.1 0.2 0.3 1/2 12\n", 0),
            ("?", 0),
        ];
        for (loads, before) in looks {
            let look = look(loads);
            assert_eq!(look.before, before, "{loads}");
            if before == 0 {
                assert!(look.is_whole);
                assert_eq!(look.pids, [7, 12]);
            }
        }
    }
}
