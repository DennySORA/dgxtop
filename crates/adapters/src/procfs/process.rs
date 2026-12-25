//! `process` read group (paged, not catalogued): the processes the plan
//! names (the ones a GPU lists and the runs still followed) and what their
//! descendants use. One record per `ProcessKey` (D-79):
//! `process.cpu.ticks` (utime + stime from one read: a lossless decode of
//! two same-unit counters) carrying the rest as [`ProcessStat`] tags: RSS
//! (pages × page size, bytes), the owner of `/proc/<pid>` (read once per
//! process), the state and what its descendants use in sum (D-77).
//!
//! Convention for the process collector: the process's display name
//! ([`command`](super::command), D-65) and its command line (D-73) travel
//! in `provenance.channel` and `/proc/<pid>` in `provenance.device_path`.
//! A process that vanishes mid-read is skipped, not reported as an error.

use std::collections::{HashMap, HashSet};
use std::io;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{EntityId, Pid, PidNamespace, ProcessKey, Scope};
use dgxtop_core::metric::{ids, native};
use dgxtop_core::naming::{self, entity, groups};
use dgxtop_core::observation::{Observation, ReadPlan, SourceDescriptor};
use dgxtop_core::process_stat::{self, DescendantStat, ProcessStat};
use dgxtop_core::quality::{RawKind, ReadStatus};
use dgxtop_core::text::sanitize_command_name;

use super::catalog::{CatalogConfig, KeyContext, SourceSpec, descriptor_for};
use super::command::{Named, command_text, name_process, needs_command_line, read_argv};
use super::locator::DRIVER;
use super::mechanics::{ReadSnapshot, invariant, io_failure, joined_error_code};
use super::parse::{Field, PidStat, parse_pid_stat};
use super::records::{
    DerivationFailure, FIELD_ABSENT, PARSE_ERROR, ReadWindow, u64_outcome_record,
};
use super::tree::{Children, ProcessTree};
use crate::common::SystemFiles;

/// The deadline is checked every this many processes while the tree takes
/// in the ones it does not know: the first read sees all of them.
const DEADLINE_CHECK_INTERVAL: usize = 64;
/// `ESRCH`: the process exited between open and read.
const ESRCH: i32 = 3;

/// Everything one process read needs.
pub(crate) struct ProcessScan<'a> {
    pub plan: &'a ReadPlan,
    pub files: &'a dyn SystemFiles,
    pub clock: &'a dyn TimeProvider,
    pub config: &'a CatalogConfig,
    pub keys: &'a KeyContext,
    pub pid_namespace: &'a PidNamespace,
    pub page_size: Option<u64>,
}

/// Why a named process has no record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unread {
    Vanished,
    Denied,
    Unreadable,
    Unparsable,
}

impl Unread {
    fn of(error: &io::Error) -> Self {
        if is_vanished(error) {
            Self::Vanished
        } else if error.kind() == io::ErrorKind::PermissionDenied {
            Self::Denied
        } else {
            Self::Unreadable
        }
    }

    /// The batch's code for it; a process that ended is no error.
    const fn code(self) -> Option<&'static str> {
        match self {
            Self::Vanished => None,
            Self::Denied => Some("PROCESS_STAT_PERMISSION_DENIED"),
            Self::Unreadable => Some("PROCESS_STAT_UNREADABLE"),
            Self::Unparsable => Some("PROCESS_STAT_UNPARSABLE"),
        }
    }
}

/// What does not change while a process runs, so it is read once: its
/// owner, and its name and command line (D-65, D-73) until its `comm`
/// changes (a program setting its title).
#[derive(Debug)]
struct Known {
    comm: String,
    name: String,
    command: String,
    uid: Option<u32>,
}

/// What the process read remembers between cycles.
#[derive(Debug, Default)]
pub(crate) struct ProcessMemo {
    tree: ProcessTree,
    known: HashMap<(i32, u64), Known>,
}

/// Reads the processes the plan names, in its order; problems are
/// summarized in the final page's error code.
pub(crate) fn scan(scan: &ProcessScan<'_>, memo: &mut ProcessMemo) -> ReadSnapshot {
    let started_boot_ns = scan.clock.now_boot_ns();
    let answer = |records, codes: &[String]| ReadSnapshot {
        records,
        started_boot_ns,
        finished_boot_ns: scan.clock.now_boot_ns(),
        final_error: joined_error_code(codes),
    };
    if scan.plan.processes.is_empty() {
        *memo = ProcessMemo::default();
        return answer(Vec::new(), &[]);
    }
    let listed = match list_pids(scan.files) {
        Ok(listed) => listed,
        Err(error) => {
            let code = format!("PROC_UNREADABLE:{}", io_failure(&error).1);
            return answer(Vec::new(), &[code]);
        }
    };
    let mut codes = Vec::new();
    let children = take_in(scan, &mut memo.tree, &listed);
    if children.is_none() {
        codes.push("PROCESS_SCAN_DEADLINE".to_owned());
    }
    let mut records = Vec::with_capacity(scan.plan.processes.len());
    let mut seen = HashSet::new();
    for pid in &scan.plan.processes {
        match read_process(scan, memo, children.as_ref(), *pid) {
            Ok(process) => {
                seen.insert(process.key());
                records.extend(process.record(scan));
            }
            Err(unread) => codes.extend(unread.code().map(str::to_owned)),
        }
    }
    memo.known.retain(|key, _| seen.contains(key));
    answer(records, &codes)
}

/// Brings the tree up to the processes running now; `None` when the plan's
/// deadline left no time for all of them.
fn take_in(scan: &ProcessScan<'_>, tree: &mut ProcessTree, listed: &[i32]) -> Option<Children> {
    let mut asked = 0usize;
    let mut late = false;
    tree.update(listed, |pid| {
        if asked.is_multiple_of(DEADLINE_CHECK_INTERVAL) {
            late |= scan.clock.now_boot_ns() > scan.plan.deadline_boot_ns;
        }
        asked += 1;
        if late {
            return None;
        }
        read_stat(scan.files, pid).ok()?.ppid
    });
    if late {
        // Half a tree would report half a family.
        *tree = ProcessTree::default();
        return None;
    }
    Some(tree.children())
}

/// Numeric `/proc` entries, ascending.
fn list_pids(files: &dyn SystemFiles) -> io::Result<Vec<i32>> {
    let mut pids: Vec<i32> = files
        .read_dir("/proc")?
        .into_iter()
        .filter(|entry| entry.name.bytes().all(|byte| byte.is_ascii_digit()))
        .filter_map(|entry| entry.name.parse().ok())
        .collect();
    pids.sort_unstable();
    Ok(pids)
}

fn read_stat(files: &dyn SystemFiles, pid: i32) -> Result<PidStat, Unread> {
    let text = files
        .read_to_string(&format!("/proc/{pid}/stat"))
        .map_err(|error| Unread::of(&error))?;
    parse_pid_stat(&text)
        .filter(|stat| stat.pid == pid)
        .ok_or(Unread::Unparsable)
}

fn read_process<'m>(
    scan: &ProcessScan<'_>,
    memo: &'m mut ProcessMemo,
    children: Option<&Children>,
    pid: i32,
) -> Result<SeenProcess<'m>, Unread> {
    let started_boot_ns = scan.clock.now_boot_ns();
    let stat = read_stat(scan.files, pid)?;
    let identity = Pid::new(i64::from(pid))
        .ok()
        .and_then(|pid| ProcessIdentity::new(scan, pid, &stat))
        .ok_or(Unread::Unparsable)?;
    let descendants =
        children.map(|children| descendants_of(scan, &mut memo.tree, children, &stat));
    let key = (pid, stat.start_time_ticks);
    let known = memo
        .known
        .remove(&key)
        .filter(|known| known.comm == stat.comm);
    let known = match known {
        Some(known) => known,
        None => first_look(scan.files, &stat)?,
    };
    let window = ReadWindow {
        started_boot_ns,
        finished_boot_ns: scan.clock.now_boot_ns().max(started_boot_ns),
    };
    Ok(SeenProcess {
        known: memo.known.entry(key).or_insert(known),
        stat,
        descendants,
        window,
        identity,
    })
}

/// What the descendants of the process of `root` use, each read now.
fn descendants_of(
    scan: &ProcessScan<'_>,
    tree: &mut ProcessTree,
    children: &Children,
    root: &PidStat,
) -> DescendantStat {
    let mut used = DescendantStat {
        processes: 0,
        cpu_ticks: reaped_ticks(root),
        rss_bytes: Some(0),
    };
    let family = children.descendants_of(root.pid);
    let related: HashSet<i32> = family.iter().copied().chain([root.pid]).collect();
    for pid in family {
        // One that ended meanwhile is in its parent's reaped time soon.
        let Ok(stat) = read_stat(scan.files, pid) else {
            continue;
        };
        if stat.ppid.is_none_or(|parent| !related.contains(&parent)) {
            tree.correct(pid, stat.ppid);
            continue;
        }
        used.processes += 1;
        used.cpu_ticks = used
            .cpu_ticks
            .zip(cpu_ticks(&stat).ok().zip(reaped_ticks(&stat)))
            .map(|(sum, (own, reaped))| sum.saturating_add(own).saturating_add(reaped));
        used.rss_bytes = used
            .rss_bytes
            .zip(rss_bytes(&stat, scan.page_size).ok())
            .map(|(sum, bytes)| sum.saturating_add(bytes));
    }
    used
}

/// Owner, name and command line of a process first seen; one whose command
/// line names no program takes its parent's name.
fn first_look(files: &dyn SystemFiles, stat: &PidStat) -> Result<Known, Unread> {
    let uid = match files.owner_uid(&format!("/proc/{}", stat.pid)) {
        Err(error) if is_vanished(&error) => return Err(Unread::Vanished),
        uid => uid.ok(),
    };
    let (named, command) = derive_name(files, stat.pid, &stat.comm);
    let name = match named {
        Named::Name(name) => name,
        Named::Inherit { fallback } => stat
            .ppid
            .and_then(|parent| read_stat(files, parent).ok())
            .and_then(
                |parent| match derive_name(files, parent.pid, &parent.comm).0 {
                    Named::Name(name) => Some(name),
                    Named::Inherit { .. } => None,
                },
            )
            .unwrap_or(fallback),
    };
    Ok(Known {
        comm: stat.comm.clone(),
        name,
        command,
        uid,
    })
}

/// The name of process `pid` (its `comm`, or what its command line and
/// working folder say when `comm` says too little) and its command line as
/// shown (D-73), read once per process.
fn derive_name(files: &dyn SystemFiles, pid: i32, comm: &str) -> (Named, String) {
    let argv = read_argv(files, pid).unwrap_or_default();
    let command = command_text(&argv, MAX_COMMAND_BYTES);
    if !needs_command_line(comm) {
        return (Named::Name(sanitize_command_name(comm)), command);
    }
    let named = name_process(comm, &argv, || {
        files
            .read_link(&format!("/proc/{pid}/cwd"))
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned))
    });
    (named, command)
}

/// Room for a command line in a channel beside a name of at most
/// `MAX_NAME_CHARS` characters (4 bytes each at most) and the separator.
const MAX_COMMAND_BYTES: usize = naming::MAX_CHANNEL_BYTES
    - 4 * super::command::MAX_NAME_CHARS
    - naming::PROCESS_COMMAND_SEPARATOR.len_utf8();

/// One process as read.
struct SeenProcess<'m> {
    known: &'m Known,
    stat: PidStat,
    descendants: Option<DescendantStat>,
    window: ReadWindow,
    identity: ProcessIdentity,
}

impl SeenProcess<'_> {
    /// One instance of a PID: what is known of it is kept per start time.
    const fn key(&self) -> (i32, u64) {
        (self.stat.pid, self.stat.start_time_ticks)
    }

    /// Its one record (D-79): the CPU ticks as the value, the rest as
    /// tags, the name and command line (D-73) in the channel.
    fn record(&self, scan: &ProcessScan<'_>) -> Option<Observation> {
        let channel = naming::process_channel(&self.known.name, &self.known.command);
        let descriptor = self.identity.descriptor(scan, &channel)?;
        let mut record =
            u64_outcome_record(scan.plan, &descriptor, cpu_ticks(&self.stat), self.window)?;
        let rss = rss_bytes(&self.stat, scan.page_size);
        if let Err(code) = rss {
            record.reason_codes.push(code.to_owned());
        }
        if self.known.uid.is_none() {
            record.reason_codes.push(OWNER_UNREADABLE.to_owned());
        }
        let stat = ProcessStat {
            rss_bytes: rss.ok(),
            uid: self.known.uid,
            state: self.stat.state,
            descendants: self.descendants,
        };
        record.reason_codes.extend(stat.reason_codes());
        Some(record)
    }
}

fn is_vanished(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(ESRCH)
}

/// Identity-derived fields of one process's record.
struct ProcessIdentity {
    entity_id: EntityId,
    scope: Scope,
    device_id: String,
    device_path: String,
}

/// The source of the record: its CPU ticks, the value it carries.
const CPU_TICKS_CHANNEL: &str = "cpu.ticks";

impl ProcessIdentity {
    fn new(scan: &ProcessScan<'_>, pid: Pid, stat: &PidStat) -> Option<Self> {
        let key = ProcessKey {
            host_id: scan.keys.host_id.clone(),
            boot_id: scan.keys.boot_id.clone(),
            pid_namespace: scan.pid_namespace.clone(),
            pid,
            start_time_ticks: stat.start_time_ticks,
        };
        Some(Self {
            entity_id: key.entity_id().ok()?,
            scope: invariant(Scope::new(entity::SCOPE_PROCESS), entity::SCOPE_PROCESS),
            device_id: format!("pid{pid}.{}", stat.start_time_ticks),
            device_path: format!("/proc/{pid}"),
        })
    }

    fn descriptor(&self, scan: &ProcessScan<'_>, channel: &str) -> Option<SourceDescriptor> {
        let origin = format!("procfs:{}/stat:{}", self.device_path, self.device_id);
        let spec = SourceSpec {
            device_id: &self.device_id,
            channel: CPU_TICKS_CHANNEL,
            entity: &self.entity_id,
            scope: &self.scope,
            metric_id: ids::PROCESS_CPU_TICKS,
            group: groups::PROCESS,
            native_unit: native::TICKS,
            raw_kind: RawKind::Counter,
            driver: DRIVER,
            device_path: &self.device_path,
            origin: &origin,
            update_interval_ms: None,
            label: None,
            rank: 0,
        };
        let mut descriptor = descriptor_for(scan.config, scan.keys, &spec)?;
        // Each ProcessKey is its own incarnation (the start time is part of
        // the source id), so the generation never needs bumping.
        descriptor.generation = 1;
        channel.clone_into(&mut descriptor.channel);
        Some(descriptor)
    }
}

/// Reason code of an owner that could not be read (the process stays).
const OWNER_UNREADABLE: &str = "OWNER_UNREADABLE";

/// utime + stime: two same-unit counters of one read, summed exactly.
fn cpu_ticks(stat: &PidStat) -> Result<u64, DerivationFailure> {
    match (stat.utime, stat.stime) {
        (Field::Value(user), Field::Value(system)) => user
            .checked_add(system)
            .ok_or((ReadStatus::Error, "CPU_TICKS_OVERFLOW")),
        (Field::Absent, _) | (_, Field::Absent) => Err((ReadStatus::Unsupported, FIELD_ABSENT)),
        _ => Err((ReadStatus::Error, PARSE_ERROR)),
    }
}

/// The reaped children's time (`cutime + cstime`); `None` when either
/// column is missing or unparsable, so it is left out, never sent as zero.
const fn reaped_ticks(stat: &PidStat) -> Option<u64> {
    match (stat.cutime, stat.cstime) {
        (Field::Value(user), Field::Value(system)) => Some(user.saturating_add(system)),
        _ => None,
    }
}

/// Resident pages × page size, without overflow and never guessed; the
/// error is the reason code the record carries instead.
fn rss_bytes(stat: &PidStat, page_size: Option<u64>) -> Result<u64, &'static str> {
    let page_size = page_size.ok_or(process_stat::PAGE_SIZE_UNKNOWN)?;
    match stat.rss_pages {
        Field::Value(pages) => pages
            .checked_mul(page_size)
            .ok_or(process_stat::RSS_BYTES_OVERFLOW),
        Field::Absent => Err(process_stat::RSS_FIELD_ABSENT),
        Field::Invalid => Err(process_stat::RSS_PARSE_ERROR),
    }
}
