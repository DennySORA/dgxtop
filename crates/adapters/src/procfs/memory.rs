//! The host's memory: what `/proc/meminfo` and `/proc/vmstat` say of it.

use std::io;

use dgxtop_core::entity::{Entity, EntityKind, MEMORY, SCOPE_SYSTEM};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use super::vmstat::{OOM_KILLS, Vmstat};
use crate::files::{KeptFile, Root, missing};
use crate::rows::Rows;
use crate::told::{lacks, next_place};

const KIB: u64 = 1024;
/// The levels, by the rows of `/proc/meminfo` that add up to each.
const LEVELS: [(&[&str], Metric); 14] = [
    (&["MemTotal:"], Metric::MemoryTotal),
    (&["MemAvailable:"], Metric::MemoryAvailable),
    (&["Buffers:"], Metric::MemoryBuffers),
    (&["Cached:"], Metric::MemoryCached),
    (&["SwapTotal:"], Metric::MemorySwapTotal),
    (&["MemFree:"], Metric::MemoryFree),
    (&["Dirty:"], Metric::MemoryDirty),
    (&["Writeback:"], Metric::MemoryWriteback),
    (&PROGRAM_ROWS, Metric::MemoryPrograms),
    (&["Shmem:"], Metric::MemoryShared),
    (&KERNEL_ROWS, Metric::MemoryKernel),
    (&HUGE_ROWS, Metric::MemoryHugePages),
    (&["CommitLimit:"], Metric::MemoryCommitLimit),
    (&["Committed_AS:"], Metric::MemoryCommitted),
];
/// The pages of the last are set aside for programs that ask for them.
const PROGRAM_ROWS: [&str; 2] = ["AnonPages:", "Hugetlb:"];
const KERNEL_ROWS: [&str; 5] = [
    "Slab:",
    "KernelStack:",
    "PageTables:",
    "SecPageTables:",
    "Percpu:",
];
const HUGE_ROWS: [&str; 4] = [
    "AnonHugePages:",
    "ShmemHugePages:",
    "FileHugePages:",
    "Hugetlb:",
];
/// What follows from them, by what tells the difference.
const WORKED_OUT: [(&str, Metric); 4] = [
    ("MemAvailable", Metric::MemoryUsed),
    ("SwapFree", Metric::MemorySwapUsed),
    ("Cached+Buffers-Shmem", Metric::MemoryFiles),
    ("MemTotal-rows", Metric::MemoryDevices),
];
/// What `/proc/vmstat` counts, by its rows: the pages read from and written
/// to the swap space, those a program waited for a disk for, and the
/// processes ended for want of memory.
const COUNTERS: [(&str, Metric); 4] = [
    ("pswpin ", Metric::MemorySwapInBps),
    ("pswpout ", Metric::MemorySwapOutBps),
    ("pgmajfault ", Metric::MemoryMajorFaults),
    (OOM_KILLS, Metric::MemoryOomKills),
];

/// The bytes of [`LEVELS`] and of [`WORKED_OUT`].
type Levels = [Result<u64, Missing>; LEVELS.len() + WORKED_OUT.len()];

#[derive(Debug)]
pub(super) struct Memory {
    levels: KeptFile,
    /// The place of the first of [`LEVELS`]; [`WORKED_OUT`] follows.
    first: u32,
    vmstat: Vmstat,
    /// The places of [`COUNTERS`]; `None` where this kernel does not count
    /// it.
    counters: [Option<u32>; COUNTERS.len()],
    page_bytes: u64,
}

impl Memory {
    pub(super) fn new(root: &Root, page_bytes: u64) -> Self {
        Self {
            levels: root.keep("/proc/meminfo"),
            first: 0,
            vmstat: Vmstat::new(root),
            counters: [None; COUNTERS.len()],
            page_bytes,
        }
    }

    pub(super) fn discover(&mut self, buffer: &mut Vec<u8>, found: &mut Catalog) {
        let memory = Entity::new(MEMORY, EntityKind::SystemMemory, "System memory");
        found.entities.push(memory);
        let source = |file: &str, rows: &[&str], metric: Metric| {
            let names = rows.iter().map(|row| row.trim_end_matches([':', ' ']));
            let id = format!("procfs:{file}:{}", names.collect::<Vec<_>>().join("+"));
            let series = Series::new(metric, MEMORY, SCOPE_SYSTEM);
            let source = Source::new(id, series, ReadGroup::Memory);
            let is_told = rows.len() == 1 && metric.unit() != Unit::BytesPerSecond;
            if is_told { source } else { source.derived() }
        };
        self.first = next_place(found);
        for (rows, metric) in LEVELS {
            found.add(source("meminfo", rows, metric));
        }
        for (rows, metric) in WORKED_OUT {
            found.add(source("meminfo", &[rows], metric).derived());
        }
        let counted = self.count(buffer).unwrap_or_else(|error| {
            lacks(found, "vmstat", &error);
            [None; COUNTERS.len()]
        });
        for ((place, count), (row, metric)) in self.counters.iter_mut().zip(counted).zip(COUNTERS) {
            *place = count.map(|_count| found.add(source("vmstat", &[row], metric)));
        }
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let levels = match self.levels.start(buffer) {
            Ok(text) => levels(text),
            Err(error) => [Err(missing(&error)); LEVELS.len() + WORKED_OUT.len()],
        };
        for (place, bytes) in (self.first..).zip(levels) {
            readings.level(place, bytes.map(Scalar::Whole));
        }
        let counted = self.count(buffer).map_or_else(
            |error| [Err(missing(&error)); COUNTERS.len()],
            |counts| counts.map(|count| count.ok_or(Missing::Removed)),
        );
        for ((place, count), (_, metric)) in self.counters.iter().zip(counted).zip(COUNTERS) {
            let Some(place) = place else { continue };
            let sample = count.map(|count| match metric.unit() {
                Unit::BytesPerSecond => Sample::Count(count.saturating_mul(self.page_bytes)),
                Unit::Count => Sample::Level(Scalar::Whole(count)),
                _ => Sample::Count(count),
            });
            readings.tell(*place, sample);
        }
    }

    fn count(&mut self, buffer: &mut Vec<u8>) -> io::Result<[Option<u64>; COUNTERS.len()]> {
        self.vmstat.read(COUNTERS.map(|(row, _)| row), buffer)
    }
}

fn levels(text: &str) -> Levels {
    let mut rows = Rows::new(text);
    let mut levels: Levels = [Err(Missing::Unsupported); LEVELS.len() + WORKED_OUT.len()];
    for (level, (names, _)) in levels.iter_mut().zip(LEVELS) {
        *level = held(&mut rows, names);
    }
    let [
        total,
        available,
        buffers,
        cached,
        swap,
        free,
        _dirty,
        _writeback,
        programs,
        shared,
        kernel,
        ..,
    ] = levels;
    let swap_free = held(&mut rows, &["SwapFree:"]);
    let used = |total: Result<u64, Missing>, free: Result<u64, Missing>, more: Missing| {
        total?.checked_sub(free?).ok_or(more)
    };
    // The kernel counts what programs share among the files, and what a GPU
    // takes from the RAM in no row at all.
    let files = || Ok(cached?.saturating_add(buffers?).saturating_sub(shared?));
    let devices = || {
        let counted = [free?, programs?, shared?, kernel?, files()?];
        let counted = counted.into_iter().fold(0, u64::saturating_add);
        Ok(total?.saturating_sub(counted))
    };
    let worked_out = [
        used(total, available, Missing::AvailableExceedsTotal),
        used(swap, swap_free, Missing::SwapFreeExceedsTotal),
        files(),
        devices(),
    ];
    levels[LEVELS.len()..].copy_from_slice(&worked_out);
    levels
}

/// The bytes on the rows `names` together. One this kernel does not have
/// adds nothing.
fn held(rows: &mut Rows<'_>, names: &[&str]) -> Result<u64, Missing> {
    let mut sum: Option<u64> = None;
    for name in names {
        if let Some(row) = rows.after(name) {
            let bytes = kibibytes(row).ok_or(Missing::Invalid)?;
            sum = Some(sum.unwrap_or(0).saturating_add(bytes));
        }
    }
    sum.ok_or(Missing::Unsupported)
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

    /// The levels of `metrics` in `text`.
    fn told<const N: usize>(text: &str, metrics: [Metric; N]) -> [Result<u64, Missing>; N] {
        let levels = levels(text);
        let all = LEVELS.iter().map(|(_, metric)| *metric);
        let all: Vec<Metric> = all.chain(WORKED_OUT.map(|(_, metric)| metric)).collect();
        metrics.map(|metric| levels[all.iter().position(|known| *known == metric).unwrap()])
    }

    #[test]
    fn a_level_is_in_bytes_or_says_why_it_is_none() {
        let text = "MemTotal: 1000 kB\nMemFree: 1 kB\nMemAvailable: 400 kB\n\
            Buffers: 5 MB\nSwapTotal: 10 kB\nSwapFree: 12 kB\n";
        let expected = [
            (Metric::MemoryTotal, Ok(1_000 * KIB)),
            (Metric::MemoryAvailable, Ok(400 * KIB)),
            (Metric::MemoryBuffers, Err(Missing::Invalid)),
            (Metric::MemoryCached, Err(Missing::Unsupported)),
            (Metric::MemorySwapTotal, Ok(10 * KIB)),
            (Metric::MemoryUsed, Ok(600 * KIB)),
            (Metric::MemorySwapUsed, Err(Missing::SwapFreeExceedsTotal)),
        ];
        let told_of = told(text, expected.map(|(metric, _)| metric));
        assert_eq!(told_of, expected.map(|(_, level)| level));
        let nothing = Err(Missing::Unsupported);
        assert_eq!(told("", [Metric::MemoryUsed]), [nothing], "no use of it");
    }

    #[test]
    fn a_row_the_kernel_does_not_have_adds_nothing() {
        // Without `SecPageTables` and `Percpu`, as an older kernel, and
        // without any row of huge pages.
        let rows = "WritebackTmp: 77 kB\nAnonPages: lots kB\nSlab: 100 kB\n\
            SReclaimable: 60 kB\nKernelStack: 20 kB\nPageTables: 3 kB\n";
        let metrics = [
            Metric::MemoryKernel,
            Metric::MemoryWriteback,
            Metric::MemoryHugePages,
            Metric::MemoryPrograms,
        ];
        let unsupported = Err(Missing::Unsupported);
        let invalid = Err(Missing::Invalid);
        let expected = [Ok(123 * KIB), unsupported, unsupported, invalid];
        assert_eq!(told(rows, metrics), expected);
        // One broken part makes the sum no sum.
        let broken = rows.replace("KernelStack: 20", "KernelStack: x");
        assert_eq!(told(&broken, [Metric::MemoryKernel]), [invalid]);
    }

    /// A GPU of a DGX Spark takes its memory from the RAM, which no row
    /// says: it is what the others leave.
    #[test]
    fn what_no_row_counts_is_held_by_devices() {
        let rows = "MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 10 kB\nCached: 200 kB\n\
            AnonPages: 50 kB\nShmem: 30 kB\nSlab: 40 kB\nHugetlb: 20 kB\n";
        let metrics = [
            Metric::MemoryPrograms,
            Metric::MemoryFiles,
            Metric::MemoryDevices,
        ];
        assert_eq!(told(rows, metrics), [70, 180, 580].map(|kib| Ok(kib * KIB)));
        let [_, _, devices] = told(&rows.replace("Slab:", "Slob:"), metrics);
        assert_eq!(devices, Err(Missing::Unsupported), "no rest of a part");
    }

    #[test]
    fn swapped_pages_are_counted_in_bytes() {
        let tree = Tree::new("memory-swapped");
        let mut memory = Memory::new(&tree.root(), 16_384);
        let mut buffer = Vec::new();
        let levels = LEVELS.len() + WORKED_OUT.len();
        let mut look = |memory: &mut Memory| {
            let mut found = Catalog::default();
            memory.discover(&mut buffer, &mut found);
            let mut readings = Readings::new(ReadGroup::Memory, 0);
            memory.read(&mut buffer, &mut readings);
            let samples = readings.values.iter().skip(levels).map(|it| it.sample);
            (found, samples.collect::<Vec<_>>())
        };
        let (found, samples) = look(&mut memory);
        assert_eq!((found.sources.len(), found.absent.len()), (levels, 1));
        assert_eq!(samples, []);
        // This kernel does not count the pages written.
        let counted = "nr_free 1\npswpin 3\npgmajfault 11\noom_kill 2\n";
        tree.write("/proc/vmstat", counted);
        let (found, samples) = look(&mut memory);
        let ids = found.sources.iter().skip(levels).map(|it| it.id.as_str());
        let expected =
            ["pswpin", "pgmajfault", "oom_kill"].map(|row| format!("procfs:vmstat:{row}"));
        assert_eq!(ids.collect::<Vec<_>>(), expected);
        let expected = [
            Sample::Count(3 * 16_384),
            Sample::Count(11),
            Sample::Level(Scalar::Whole(2)),
        ];
        assert_eq!(samples, expected.map(Ok));
    }
}
