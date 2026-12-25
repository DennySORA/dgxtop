//! The host's memory: what `/proc/meminfo` and `/proc/vmstat` say of it.

use dgxtop_core::entity::{Entity, EntityKind, MEMORY, SCOPE_SYSTEM};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use super::vmstat::{OOM_KILLS, Vmstat};
use crate::files::{KeptFile, Root, missing};
use crate::rows::Rows;
use crate::told::lacks;

const KIB: u64 = 1024;
/// The levels `/proc/meminfo` tells, by their rows.
const LEVELS: [(&str, Metric); 5] = [
    ("MemTotal", Metric::MemoryTotal),
    ("MemAvailable", Metric::MemoryAvailable),
    ("Buffers", Metric::MemoryBuffers),
    ("Cached", Metric::MemoryCached),
    ("SwapTotal", Metric::MemorySwapTotal),
];
/// What is in use, by the row that tells what is not.
const USED: [(&str, Metric); 2] = [
    ("MemAvailable", Metric::MemoryUsed),
    ("SwapFree", Metric::MemorySwapUsed),
];
/// The pages read from and written to the swap space, by their rows in
/// `/proc/vmstat`.
const SWAPPED: [(&str, Metric); 2] = [
    ("pswpin ", Metric::MemorySwapInBps),
    ("pswpout ", Metric::MemorySwapOutBps),
];

const COUNTERS: [&str; 3] = [SWAPPED[0].0, SWAPPED[1].0, OOM_KILLS];

#[derive(Debug)]
pub(super) struct Memory {
    levels: KeptFile,
    /// The place of the first of [`LEVELS`]; [`USED`] follows.
    first: u32,
    vmstat: Vmstat,
    /// The places of [`SWAPPED`] and of the processes ended for want of
    /// memory; `None` where this kernel does not count it.
    counters: [Option<u32>; 3],
    page_bytes: u64,
}

impl Memory {
    pub(super) fn new(root: &Root, page_bytes: u64) -> Self {
        Self {
            levels: root.keep("/proc/meminfo"),
            first: 0,
            vmstat: Vmstat::new(root),
            counters: [None; 3],
            page_bytes,
        }
    }

    pub(super) fn discover(&mut self, buffer: &mut Vec<u8>, found: &mut Catalog) {
        let memory = Entity::new(MEMORY, EntityKind::SystemMemory, "System memory");
        found.entities.push(memory);
        let source = |file: &str, (row, metric): (&str, Metric)| {
            let id = format!("procfs:{file}:{}", row.trim_end());
            let series = Series::new(metric, MEMORY, SCOPE_SYSTEM);
            Source::new(id, series, ReadGroup::Memory)
        };
        self.first = LEVELS.map(|level| found.add(source("meminfo", level)))[0];
        for used in USED {
            found.add(source("meminfo", used).derived());
        }
        let counted = self.vmstat.read(COUNTERS, buffer).unwrap_or_else(|error| {
            lacks(found, "vmstat", &error);
            [None; 3]
        });
        let [swap_in, swap_out] = SWAPPED.map(|row| source("vmstat", row).derived());
        let oom_kills = source("vmstat", (OOM_KILLS, Metric::MemoryOomKills));
        let counters = [swap_in, swap_out, oom_kills].into_iter().zip(counted);
        for (place, (counter, count)) in self.counters.iter_mut().zip(counters) {
            *place = count.map(|_count| found.add(counter));
        }
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let levels = match self.levels.start(buffer) {
            Ok(text) => levels(text),
            Err(error) => [Err(missing(&error)); LEVELS.len() + USED.len()],
        };
        for (place, bytes) in (self.first..).zip(levels) {
            readings.level(place, bytes.map(Scalar::Whole));
        }
        let counted = self.vmstat.read(COUNTERS, buffer);
        let [swap_in, swap_out, oom_kills] = counted.map_or_else(
            |error| [Err(missing(&error)); 3],
            |counts| counts.map(|count| count.ok_or(Missing::Removed)),
        );
        let bytes = |pages: u64| Sample::Count(pages.saturating_mul(self.page_bytes));
        let samples = [
            swap_in.map(bytes),
            swap_out.map(bytes),
            oom_kills.map(|kills| Sample::Level(Scalar::Whole(kills))),
        ];
        for (place, sample) in self.counters.iter().zip(samples) {
            if let Some(place) = place {
                readings.tell(*place, sample);
            }
        }
    }
}

/// The bytes of [`LEVELS`] and of [`USED`].
fn levels(text: &str) -> [Result<u64, Missing>; LEVELS.len() + USED.len()] {
    let mut rows = Rows::new(text);
    let mut bytes = |name: &str| {
        let row = rows.after(name).ok_or(Missing::Unsupported)?;
        kibibytes(row).ok_or(Missing::Invalid)
    };
    let total = bytes("MemTotal:");
    let available = bytes("MemAvailable:");
    let buffers = bytes("Buffers:");
    let cached = bytes("Cached:");
    let swap = bytes("SwapTotal:");
    let swap_free = bytes("SwapFree:");
    let used = |total: Result<u64, Missing>, free: Result<u64, Missing>, more: Missing| {
        total?.checked_sub(free?).ok_or(more)
    };
    [
        total,
        available,
        buffers,
        cached,
        swap,
        used(total, available, Missing::AvailableExceedsTotal),
        used(swap, swap_free, Missing::SwapFreeExceedsTotal),
    ]
}

/// `   65654448 kB` in bytes. The kernel writes no other unit, so another
/// one is something else.
fn kibibytes(row: &str) -> Option<u64> {
    let kibibytes: u64 = row.trim_ascii().strip_suffix(" kB")?.parse().ok()?;
    kibibytes.checked_mul(KIB)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    #[test]
    fn a_level_is_in_bytes_or_says_why_it_is_none() {
        let text = "MemTotal: 1000 kB\nMemFree: 1 kB\nMemAvailable: 400 kB\n\
            Buffers: 5 MB\nSwapTotal: 10 kB\nSwapFree: 12 kB\n";
        let expected = [
            Ok(1_000 * KIB),
            Ok(400 * KIB),
            Err(Missing::Invalid),
            Err(Missing::Unsupported),
            Ok(10 * KIB),
            Ok(600 * KIB),
            Err(Missing::SwapFreeExceedsTotal),
        ];
        assert_eq!(levels(text), expected);
        assert_eq!(levels("")[5], Err(Missing::Unsupported), "no use of it");
    }

    #[test]
    fn swapped_pages_are_counted_in_bytes() {
        let tree = Tree::new("memory-swapped");
        let mut memory = Memory::new(&tree.root(), 16_384);
        let mut buffer = Vec::new();
        let mut look = |memory: &mut Memory| {
            let mut found = Catalog::default();
            memory.discover(&mut buffer, &mut found);
            let mut readings = Readings::new(ReadGroup::Memory, 0);
            memory.read(&mut buffer, &mut readings);
            let samples = readings.values.iter().skip(7).map(|it| it.sample);
            (found, samples.collect::<Vec<_>>())
        };
        let (found, samples) = look(&mut memory);
        assert_eq!((found.sources.len(), found.absent.len()), (7, 1));
        assert_eq!(samples, []);
        // This kernel does not count the pages written.
        tree.write("/proc/vmstat", "nr_free 1\npswpin 3\noom_kill 2\n");
        let (found, samples) = look(&mut memory);
        let ids = found.sources.iter().skip(7).map(|it| it.id.as_str());
        let expected = ["procfs:vmstat:pswpin", "procfs:vmstat:oom_kill"];
        assert_eq!(ids.collect::<Vec<_>>(), expected);
        let kills = Sample::Level(Scalar::Whole(2));
        assert_eq!(samples, [Ok(Sample::Count(3 * 16_384)), Ok(kills)]);
    }
}
