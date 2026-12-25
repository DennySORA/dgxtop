//! The mounts of `/proc/self/mountinfo`.

use dgxtop_core::reading::Missing;

/// The filesystems a server gives.
const NETWORK: [&str; 24] = [
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "ceph",
    "glusterfs",
    "9p",
    "afs",
    "lustre",
    "gpfs",
    "beegfs",
    "orangefs",
    "pvfs2",
    "ncpfs",
    "coda",
    "davfs",
    "fuse.sshfs",
    "fuse.glusterfs",
    "fuse.s3fs",
    "fuse.rclone",
    "fuse.gcsfuse",
    "fuse.juicefs",
    "fuse.cephfs",
];
/// The filesystems on disks that name no device of their own, for they may
/// be on several.
const WITHOUT_DEVICE: [&str; 3] = ["btrfs", "zfs", "bcachefs"];

/// One line. Two mounts are the same when all of it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Mount {
    pub id: u64,
    /// The mount it is mounted on.
    pub parent: u64,
    /// Its major and minor number.
    pub device: (u32, u32),
    /// The part of the filesystem that is mounted.
    pub root: String,
    pub point: String,
    /// `ext4`.
    pub kind: String,
    /// `/dev/nvme0n1p2` or `server:/export`.
    pub source: String,
}

/// Where a filesystem keeps its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Backing {
    Disk,
    Network,
    /// Nowhere, or in an image that is always full.
    Memory,
}

/// The mounts of the table; a line that is none is left out.
pub(super) fn parse_mounts(table: &str) -> Vec<Mount> {
    table.lines().filter_map(parse_mount).collect()
}

/// `36 35 98:0 /sub /mnt rw,noatime shared:1 - ext3 /dev/root rw`, where any
/// number of tags stands before the dash.
fn parse_mount(line: &str) -> Option<Mount> {
    let mut words = line.split_ascii_whitespace();
    let id = words.next()?.parse().ok()?;
    let parent = words.next()?.parse().ok()?;
    let (major, minor) = words.next()?.split_once(':')?;
    let (root, point, _options) = (words.next()?, words.next()?, words.next()?);
    let mut kind_and_source = words.skip_while(|word| *word != "-").skip(1);
    Some(Mount {
        id,
        parent,
        device: (major.parse().ok()?, minor.parse().ok()?),
        root: unescape(root),
        point: unescape(point),
        kind: unescape(kind_and_source.next()?),
        source: unescape(kind_and_source.next()?),
    })
}

/// The kernel writes a blank, a line's end and a backslash as `\040`.
fn unescape(word: &str) -> String {
    let mut bytes = Vec::with_capacity(word.len());
    let mut rest = word.as_bytes();
    while let Some((first, others)) = rest.split_first() {
        let (byte, others) = match rest {
            [
                b'\\',
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                others @ ..,
            ] => (((a - b'0') << 6) | ((b - b'0') << 3) | (c - b'0'), others),
            _ => (*first, others),
        };
        bytes.push(byte);
        rest = others;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Mount {
    pub(super) fn backing(&self) -> Backing {
        let is_one_of = |kinds: &[&str]| kinds.contains(&self.kind.as_str());
        if is_one_of(&NETWORK) {
            Backing::Network
        } else if self.kind != "squashfs" && (self.device.0 != 0 || is_one_of(&WITHOUT_DEVICE)) {
            Backing::Disk
        } else {
            Backing::Memory
        }
    }
}

/// Why nothing at the path of `mount` may be asked, where the mounts are as
/// in `now`.
pub(super) fn obstacle(mount: &Mount, now: &[Mount]) -> Option<Missing> {
    if !now.contains(mount) {
        return Some(Missing::Removed);
    }
    // Another is mounted right on it, so the path leads to that one.
    let covers = |other: &Mount| (other.parent, &other.point) == (mount.id, &mount.point);
    if now.iter().any(covers) {
        return Some(Missing::Failed);
    }
    let is_on_the_way = |other: &Mount| {
        other.backing() == Backing::Network && is_within(&other.point, &mount.point)
    };
    now.iter()
        .any(is_on_the_way)
        .then_some(Missing::Unsupported)
}

/// Whether `path` is `folder` or below it: `/mnt/data` is in `/mnt`,
/// `/mnt2` is not.
fn is_within(folder: &str, path: &str) -> bool {
    let below = path.strip_prefix(folder.trim_end_matches('/'));
    below.is_some_and(|below| below.is_empty() || below.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_tells_what_is_mounted_where() {
        let table = "\
80 69 259:5 /sub /mnt/my\\040disk rw,relatime shared:30 master:1 - ext4 /dev/nvme0n1p5 rw
garbage line
85 69 8:1 / /broken rw shared:9
81 69 0:50 / /data rw - nfs4 server:/export\\040x rw,vers=4.2
";
        let mounts = parse_mounts(table);
        let expected = Mount {
            id: 80,
            parent: 69,
            device: (259, 5),
            root: "/sub".to_owned(),
            point: "/mnt/my disk".to_owned(),
            kind: "ext4".to_owned(),
            source: "/dev/nvme0n1p5".to_owned(),
        };
        assert_eq!(mounts[0], expected);
        assert_eq!(mounts[1].source, "server:/export x");
        assert_eq!(mounts.len(), 2);
    }

    #[test]
    fn escapes_are_three_octal_digits() {
        assert_eq!(unescape(r"a\040b\011c\012d\134e"), "a b\tc\nd\\e");
        assert_eq!(unescape(r"\303\251t\303\251"), "été");
        for kept in [r"keep\08x\777", r"trailing\04", r"\", ""] {
            assert_eq!(unescape(kept), kept);
        }
    }

    #[test]
    fn only_a_disk_has_a_capacity() {
        let mount = |major, kind: &str| Mount {
            id: 1,
            parent: 0,
            device: (major, 1),
            root: "/".to_owned(),
            point: "/".to_owned(),
            kind: kind.to_owned(),
            source: "none".to_owned(),
        };
        for (major, kind, backing) in [
            (259, "ext4", Backing::Disk),
            (0, "btrfs", Backing::Disk),
            (0, "tmpfs", Backing::Memory),
            (7, "squashfs", Backing::Memory),
            (0, "nfs4", Backing::Network),
            (0, "fuse.sshfs", Backing::Network),
        ] {
            assert_eq!(mount(major, kind).backing(), backing, "{kind}");
        }
    }

    #[test]
    fn a_folder_holds_what_its_path_begins() {
        for path in ["/mnt", "/mnt/data"] {
            assert!(is_within("/mnt", path) && is_within("/", path));
        }
        assert!(!is_within("/mnt", "/mnt2") && !is_within("/mnt/data", "/mnt"));
    }
}
