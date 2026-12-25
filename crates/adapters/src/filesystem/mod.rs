//! How full the mounted filesystems are.
//!
//! A server that does not answer holds whoever asks for its filesystem. So
//! none on a network is ever asked, nor any behind one, and the mounts are
//! looked at anew before each question.

mod mountinfo;

use std::sync::Arc;
use std::{fmt, io};

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{
    Entity, EntityKind, SCOPE_FILESYSTEM, attributes, block_device, filesystem,
};
use dgxtop_core::identity::{Pid, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::{
    Absence, Adapter, Answer, Catalog, Missing, ReadGroup, Readings, Source,
};

use self::mountinfo::{Backing, Mount, obstacle, parse_mounts};
use crate::files::{Root, missing};
use crate::told::{Told, lacks};

const MOUNTS: &str = "/proc/self/mountinfo";
/// The part of its filesystem a mount shows; `/` for all of it.
const MOUNT_ROOT: &str = "mount_root";
const PERCENT: f64 = 100.0;
const SOURCES: [(&str, Metric); 5] = [
    ("total", Metric::FsTotal),
    ("free", Metric::FsFree),
    ("available", Metric::FsAvailable),
    ("free", Metric::FsUsed),
    ("free", Metric::FsUsePercent),
];

/// Asks the filesystems of this mount namespace.
pub struct Filesystem {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    /// `mnt:[4026531841]`: in another one the number of a mount is another's.
    namespace: String,
    /// The ones on a disk have [`SOURCES`], in this order; the ones on a
    /// network have none.
    mounts: Vec<Mount>,
    told: Told,
    buffer: Vec<u8>,
}

impl fmt::Debug for Filesystem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Filesystem");
        debug.field("mounts", &self.mounts).finish_non_exhaustive()
    }
}

impl Filesystem {
    #[must_use]
    pub fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        let namespace = root.link("/proc/self/ns/mnt").unwrap_or_default();
        Self {
            namespace: namespace.display().to_string(),
            mounts: Vec::new(),
            told: Told::default(),
            buffer: Vec::new(),
            root,
            clock,
        }
    }

    fn mounts_now(&mut self) -> io::Result<Vec<Mount>> {
        let table = self.root.bytes(MOUNTS, &mut self.buffer)?;
        // Any bytes can name a folder; one odd name hides no other mount.
        Ok(parse_mounts(&String::from_utf8_lossy(table)))
    }

    fn describe(&self, mount: &Mount, found: &mut Catalog) {
        let id = filesystem(&self.namespace, mount.id);
        let (major, minor) = mount.device;
        let mut entity = Entity::new(id, EntityKind::Filesystem, mount.point.as_str())
            .with(attributes::MOUNT_POINT, mount.point.as_str())
            .with(attributes::DEVICE, mount.source.as_str())
            .with(attributes::FS_TYPE, mount.kind.as_str())
            .with(attributes::MAJOR_MINOR, format!("{major}:{minor}"))
            .with(MOUNT_ROOT, mount.root.as_str());
        // A number without a major one stands for no device.
        entity.parent = (major != 0).then(|| block_device(major, minor));
        let series = Series::new(SOURCES[0].1, entity.id.clone(), SCOPE_FILESYSTEM);
        found.entities.push(entity);
        if mount.backing() == Backing::Network {
            found.absent.push(Absence {
                what: format!("capacity of {}", mount.point),
                why: "a filesystem on a network is not asked".to_owned(),
            });
            return;
        }
        for (channel, metric) in SOURCES {
            let id = format!("filesystem:mount.{}:{channel}", mount.id);
            let source = Source::new(id, series.of(metric), ReadGroup::Capacity);
            let is_derived = matches!(metric, Metric::FsUsed | Metric::FsUsePercent);
            found.add(if is_derived { source.derived() } else { source });
        }
    }

    /// The [`SOURCES`] of a mount, where the mounts are as in `now`.
    fn ask(&self, mount: &Mount, now: &[Mount]) -> Result<[Answer; SOURCES.len()], Missing> {
        if let Some(why) = obstacle(mount, now) {
            return Err(why);
        }
        let place = self.root.place(&mount.point);
        let told = rustix::fs::statvfs(&place).map_err(|error| missing(&error.into()))?;
        Ok(answers(
            [told.f_blocks, told.f_bfree, told.f_bavail],
            told.f_frsize,
        ))
    }
}

impl Adapter for Filesystem {
    fn discover(&mut self) -> Option<Catalog> {
        let mut found = Catalog::default();
        match self.mounts_now() {
            Ok(mut mounts) => {
                mounts.retain(|mount| mount.backing() != Backing::Memory);
                self.mounts = mounts;
            }
            Err(error) if self.mounts.is_empty() => lacks(&mut found, "filesystems", &error),
            // They are the ones of the last look.
            Err(_) => {}
        }
        for mount in &self.mounts {
            self.describe(mount, &mut found);
        }
        self.told.news(found)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        if group != ReadGroup::Capacity {
            return readings;
        }
        let now = self.mounts_now().map_err(|error| missing(&error));
        let on_disk = |mount: &&Mount| mount.backing() == Backing::Disk;
        let mounts = self.mounts.iter().filter(on_disk);
        let answers = mounts.flat_map(|mount| {
            let now = now.as_ref().map_err(|why| *why);
            let answers = now.and_then(|now| self.ask(mount, now));
            answers.unwrap_or_else(|why| [Err(why); SOURCES.len()])
        });
        for (source, answer) in (0..).zip(answers) {
            readings.level(source, answer);
        }
        readings
    }
}

/// The [`SOURCES`] of a filesystem that has, has free and leaves to its
/// users so many blocks.
fn answers(blocks: [u64; 3], block_bytes: u64) -> [Answer; SOURCES.len()] {
    let bytes = |blocks: u64| blocks.checked_mul(block_bytes).ok_or(Missing::Invalid);
    let [total, free, available] = blocks.map(bytes);
    let used = total.and_then(|total| {
        let used = total.checked_sub(free?);
        used.ok_or(Missing::FreeExceedsTotal)
    });
    // What only root may fill counts as neither, as `df` has it.
    let percent = used.and_then(|used| {
        let usable = used.saturating_add(available?);
        if usable == 0 {
            return Err(Missing::ZeroCapacity);
        }
        let percent = used.to_f64_lossy() / usable.to_f64_lossy() * PERCENT;
        Ok(Scalar::Real(percent))
    });
    let [total, free, available, used] =
        [total, free, available, used].map(|bytes| bytes.map(Scalar::Whole));
    [total, free, available, used, percent]
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::files::tests::Tree;

    const TABLE: &str = "\
69 1 254:2 / / rw,relatime shared:1 - ext4 /dev/mapper/vg-root rw,errors=remount-ro
36 69 0:6 / /dev rw,nosuid shared:2 - devtmpfs devtmpfs rw,size=4096k
80 69 259:5 / /mnt/my\\040disk rw,relatime shared:30 master:1 - ext4 /dev/nvme0n1p5 rw
81 69 0:50 / /data rw,relatime - nfs4 server:/export rw,vers=4.2
83 69 0:31 /@home /home rw - btrfs /dev/nvme1n1p2 rw
";

    struct Rig {
        tree: Tree,
        filesystem: Filesystem,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let tree = Tree::new(&format!("filesystem-{name}"));
            tree.say("/proc/self/ns/mnt", "mnt:[4026531841]");
            tree.write(MOUNTS, TABLE);
            for folder in ["mnt/my disk", "home", "data/local"] {
                tree.write(&format!("/{folder}/file"), "");
            }
            let filesystem = Filesystem::new(tree.root(), FakeClock::new(9));
            Self { tree, filesystem }
        }

        fn read(&mut self) -> Vec<Answer> {
            let readings = self.filesystem.read(ReadGroup::Capacity, &[]);
            let answer = |sample| match sample {
                Ok(dgxtop_core::reading::Sample::Level(level)) => Ok(level),
                Ok(other) => panic!("{other:?} is no level"),
                Err(why) => Err(why),
            };
            let readings = readings.values.iter();
            readings.map(|reading| answer(reading.sample)).collect()
        }
    }

    #[test]
    fn a_mount_is_told_by_what_is_mounted_where() {
        let mut rig = Rig::new("told");
        let found = rig.filesystem.discover().unwrap();
        assert_eq!(rig.filesystem.discover(), None, "no news");
        let ids: Vec<&str> = found.entities.iter().map(|it| it.id.as_str()).collect();
        let id = |mount| format!("fs:mnt:[4026531841]:{mount}");
        assert_eq!(ids, [id(69), id(80), id(81), id(83)]);
        let disk = &found.entities[1];
        assert_eq!(disk.name, "/mnt/my disk");
        assert_eq!(disk.parent, Some("blockdev:259:5".into()));
        for (key, value) in [
            (attributes::MOUNT_POINT, "/mnt/my disk"),
            (attributes::DEVICE, "/dev/nvme0n1p5"),
            (attributes::FS_TYPE, "ext4"),
            (attributes::MAJOR_MINOR, "259:5"),
            (MOUNT_ROOT, "/"),
        ] {
            assert_eq!(disk.attribute(key), Some(value));
        }
        assert_eq!(found.entities[3].parent, None, "btrfs names no device");
        assert_eq!(found.entities[3].attribute(MOUNT_ROOT), Some("/@home"));
        assert_eq!(found.absent[0].what, "capacity of /data");
        assert_eq!(found.sources.len(), 3 * SOURCES.len());
        assert_eq!(found.sources[5].id.as_str(), "filesystem:mount.80:total");
        let answers = rig.read();
        assert_eq!(answers.len(), found.sources.len());
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    }

    /// A mount that is another now, one covered by another and one behind a
    /// server are not asked: here each would answer.
    #[test]
    fn what_a_path_leads_to_now_is_looked_at_first() {
        let mut rig = Rig::new("path");
        let local = "91 81 8:17 / /data/local rw - xfs /dev/sdb1 rw\n";
        rig.tree.write(MOUNTS, &format!("{TABLE}{local}"));
        rig.filesystem.discover();
        let covered = "92 69 0:60 / / rw - tmpfs tmpfs rw\n";
        let changed = TABLE.replace("259:5", "8:1");
        let table = format!("{changed}{local}{covered}");
        rig.tree.write(MOUNTS, &table.replace("83 69", "99 69"));
        let whys = [
            Missing::Failed,
            Missing::Removed,
            Missing::Removed,
            Missing::Unsupported,
        ];
        let answers = rig.read();
        for (answers, why) in answers.chunks(SOURCES.len()).zip(whys) {
            assert_eq!(answers, [Err(why); SOURCES.len()]);
        }
        rig.tree.remove(MOUNTS);
        assert_eq!(rig.read(), [Err(Missing::Removed); 20]);
        assert_eq!(rig.filesystem.discover(), None, "they are still there");
    }

    #[test]
    fn space_is_counted_as_df_counts_it() {
        let gib = |blocks: u64| Ok(Scalar::Whole(blocks << 30));
        let told = answers([1_000, 400, 300], 1 << 30);
        assert_eq!(told[..4], [gib(1_000), gib(400), gib(300), gib(600)]);
        let Ok(Scalar::Real(percent)) = told[4] else {
            panic!("{told:?}");
        };
        assert!((percent - 200.0 / 3.0).abs() < 1e-9, "{percent}");
        let nothing = answers([0, 0, 0], 4_096);
        assert_eq!(nothing[4], Err(Missing::ZeroCapacity));
        let odd = answers([1, 2, 0], 4_096);
        assert_eq!(odd[3..], [Err(Missing::FreeExceedsTotal); 2]);
        let huge = answers([u64::MAX, 1, 1], 4_096);
        assert_eq!(huge[0], Err(Missing::Invalid));
        assert_eq!(huge[1], Ok(Scalar::Whole(4_096)));
        assert_eq!(huge[3..], [Err(Missing::Invalid); 2]);
    }
}
