//! The kernel's memory counters (`/proc/vmstat`).

use std::io;

use crate::files::{KeptFile, Root};
use crate::rows::{Rows, numbers};

/// Processes the kernel ended because no memory was left.
pub(super) const OOM_KILLS: &str = "oom_kill ";

#[derive(Debug)]
pub(super) struct Vmstat {
    file: KeptFile,
    /// The kernel sums each counter over all CPUs for every page of its
    /// text, so the pages behind the first are read only where something
    /// asked for is not in that one.
    is_long: bool,
}

impl Vmstat {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            file: root.keep("/proc/vmstat"),
            is_long: false,
        }
    }

    /// The counters whose rows begin with `heads`; `None` for one this
    /// kernel does not have.
    pub(super) fn read<const N: usize>(
        &mut self,
        heads: [&str; N],
        buffer: &mut Vec<u8>,
    ) -> io::Result<[Option<u64>; N]> {
        if !self.is_long {
            let counters = counters(self.file.start(buffer)?, heads);
            if counters.iter().all(Option::is_some) {
                return Ok(counters);
            }
            self.is_long = true;
        }
        Ok(counters(self.file.text(buffer)?, heads))
    }
}

fn counters<const N: usize>(text: &str, heads: [&str; N]) -> [Option<u64>; N] {
    let mut rows = Rows::new(text);
    heads.map(|head| {
        let [count] = numbers(rows.after(head)?).ok()?;
        Some(count)
    })
}
