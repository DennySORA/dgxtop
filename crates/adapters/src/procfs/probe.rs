//! What the process history follows of the few processes it tracks (D-76,
//! D-77): what each reads and writes, its threads, swap and open files, how
//! it ended and, once, what it is.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::identity::{Pid, ProcessKey};
use dgxtop_core::process_history::RunDetails;
use dgxtop_core::process_probe::{
    ExitStatus, IoCounters, MAX_PROBE_TEXT_BYTES, MAX_PROBED_PROCESSES, ProbeLiveness,
    ProbeReading, ProbeReport, ProbeTarget,
};
use dgxtop_core::text::sanitize_display;

use super::command::{command_text, read_argv};
use super::stat::Stat;
use super::vmstat::{OOM_KILLS, Vmstat};
use crate::files::Root;
use crate::rows::{Rows, numbers};

const KIB: u64 = 1024;
const ZOMBIE: char = 'Z';
/// How long a count of open files stands. A training job may hold thousands,
/// and the kernel lists each.
const OPEN_FILES_EVERY_NS: u64 = 10 * NANOS_PER_SECOND;

/// Reads the followed processes in `/proc`.
pub struct ProcfsProcessProbe {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    /// The namespace `/proc` numbers its processes in. In another one a
    /// number is another process's.
    namespace: Option<String>,
    vmstat: Vmstat,
    /// The open files of each process, and when they were counted; `None`
    /// where this user may not see them.
    open_files: HashMap<ProcessKey, (Option<u64>, u64)>,
    buffer: Vec<u8>,
}

impl fmt::Debug for ProcfsProcessProbe {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("ProcfsProcessProbe");
        debug.field("root", &self.root).finish_non_exhaustive()
    }
}

impl ProcfsProcessProbe {
    #[must_use]
    pub fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        let namespace = root.link("/proc/self/ns/pid").ok();
        Self {
            namespace: namespace.and_then(|name| Some(name.to_str()?.to_owned())),
            vmstat: Vmstat::new(&root),
            open_files: HashMap::new(),
            buffer: Vec::new(),
            root,
            clock,
        }
    }

    /// Reads each target; one that ended, or that this process cannot see,
    /// is gone.
    pub fn probe(&mut self, targets: &[ProbeTarget]) -> ProbeReport {
        let targets = targets.iter().take(MAX_PROBED_PROCESSES);
        let readings: Vec<ProbeReading> = targets.map(|target| self.read(target)).collect();
        self.open_files.retain(|process, _| {
            let mut running = readings.iter().filter(|it| is_running(it));
            running.any(|reading| reading.key == *process)
        });
        let [oom_kills] = self
            .vmstat
            .read([OOM_KILLS], &mut self.buffer)
            .unwrap_or_default();
        ProbeReport {
            readings,
            oom_kills,
            read_boot_ns: self.clock.now_boot_ns(),
        }
    }

    fn read(&mut self, target: &ProbeTarget) -> ProbeReading {
        let mut reading = ProbeReading::gone(target.key.clone());
        let Some(stat) = self.stat_of(&target.key) else {
            return reading;
        };
        let pid = target.key.pid;
        reading.io = self.text(pid, "io").and_then(|text| io_counters(&text));
        let was_open = matches!(self.open_files.get(&target.key), Some((Some(_), _)));
        reading.liveness = liveness_of(&stat, was_open);
        if !is_running(&reading) {
            return reading;
        }
        if target.with_text {
            reading.command = self.command_of(pid);
            reading.cwd = self.link_of(pid, "cwd");
            reading.details = Some(self.details_of(pid, &stat));
        }
        reading.threads = stat.threads;
        let status = self.text(pid, "status");
        let swapped = status.and_then(|text| number_after(&text, "VmSwap:"));
        reading.swap_bytes = swapped.map(|kibibytes| kibibytes.saturating_mul(KIB));
        reading.open_files = self.open_files_of(&target.key);
        reading
    }

    /// The process of `key`; `None` once its number is free or another's.
    fn stat_of(&mut self, key: &ProcessKey) -> Option<Stat> {
        if self.namespace.as_deref() != Some(key.pid_namespace.as_str()) {
            return None;
        }
        let (stat, _) = Stat::read(&self.root, key.pid.get(), &mut self.buffer)?;
        Some(stat).filter(|stat| stat.start_ticks == key.start_time_ticks)
    }

    fn details_of(&mut self, pid: Pid, stat: &Stat) -> RunDetails {
        let parent = Some(stat.parent).filter(|parent| *parent > 0);
        let name = parent.and_then(|parent| self.text(parent, "comm"));
        let parent_name = name.and_then(|name| shown(name.trim_end()));
        let cgroup = self.text(pid, "cgroup").and_then(|text| cgroup_path(&text));
        RunDetails {
            parent_pid: parent,
            parent_name: parent_name.unwrap_or_default(),
            executable: self.link_of(pid, "exe").unwrap_or_default(),
            cgroup: cgroup.unwrap_or_default(),
            nice: stat.nice,
        }
    }

    fn command_of(&self, pid: Pid) -> Option<String> {
        let command = command_text(&read_argv(&self.root, pid)?, MAX_PROBE_TEXT_BYTES);
        Some(command).filter(|command| !command.is_empty())
    }

    fn open_files_of(&mut self, process: &ProcessKey) -> Option<u64> {
        let now_ns = self.clock.now_boot_ns();
        if let Some((count, counted_ns)) = self.open_files.get(process)
            && now_ns.saturating_sub(*counted_ns) < OPEN_FILES_EVERY_NS
        {
            return *count;
        }
        let names = self.root.names(&format!("/proc/{}/fd", process.pid));
        let count = names.ok().map(|names| names.len() as u64);
        self.open_files.insert(process.clone(), (count, now_ns));
        count
    }

    fn text(&mut self, pid: impl fmt::Display, name: &str) -> Option<Cow<'_, str>> {
        let path = format!("/proc/{pid}/{name}");
        let text = self.root.bytes(&path, &mut self.buffer).ok()?;
        Some(String::from_utf8_lossy(text))
    }

    fn link_of(&self, pid: Pid, name: &str) -> Option<String> {
        let path = self.root.link(&format!("/proc/{pid}/{name}")).ok()?;
        shown(path.to_str()?)
    }
}

fn is_running(reading: &ProbeReading) -> bool {
    reading.liveness == ProbeLiveness::Running
}

/// The kernel shows the exit code zero to whom it does not tell the real
/// one, so a zero counts only for a reader that saw the process's files
/// while it ran.
fn liveness_of(stat: &Stat, was_open: bool) -> ProbeLiveness {
    if stat.state != Some(ZOMBIE) {
        return ProbeLiveness::Running;
    }
    let code = stat.exit_code.filter(|code| was_open || *code != 0);
    ProbeLiveness::Zombie(code.map(ExitStatus::from_wait_status))
}

/// Both counters or none.
fn io_counters(text: &str) -> Option<IoCounters> {
    Some(IoCounters {
        read_bytes: number_after(text, "read_bytes:")?,
        write_bytes: number_after(text, "write_bytes:")?,
    })
}

fn number_after(text: &str, head: &str) -> Option<u64> {
    let [number] = numbers(Rows::new(text).after(head)?).ok()?;
    Some(number)
}

/// Where the process is in the unified hierarchy, `0::/user.slice`, or in
/// the first of an older host's, `4:memory:/docker/1a2b`.
fn cgroup_path(text: &str) -> Option<String> {
    let first = || text.lines().find_map(|row| row.splitn(3, ':').nth(2));
    shown(Rows::new(text).after("0::").or_else(first)?.trim())
}

fn shown(text: &str) -> Option<String> {
    let text = sanitize_display(text, MAX_PROBE_TEXT_BYTES);
    Some(text).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::files::tests::Tree;
    use crate::procfs::stat::field;
    use crate::procfs::stat::tests::stat_line;

    const NAMESPACE: &str = "pid:[4026531836]";
    const IO: &str = "rchar: 10\nwchar: 20\nsyscr: 1\nsyscw: 2\nread_bytes: 4096\n\
        write_bytes: 8192\ncancelled_write_bytes: 0\n";

    struct Rig {
        tree: Tree,
        clock: Arc<FakeClock>,
        probe: ProcfsProcessProbe,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let tree = Tree::new(&format!("probe-{name}"));
            tree.say("/proc/self/ns/pid", NAMESPACE);
            let clock = FakeClock::new(5_000);
            let probe = ProcfsProcessProbe::new(tree.root(), clock.clone());
            Self { tree, clock, probe }
        }

        /// A process that started 900 ticks after the boot.
        fn start(&self, pid: i32, parent: i32, fields: &[(usize, i64)]) {
            let fields = [&[(field::START_TICKS, 900)], fields].concat();
            let line = stat_line(pid, "worker", parent, &fields);
            self.tree.write(&format!("/proc/{pid}/stat"), &line);
        }

        fn zombie(&self, pid: i32, exit_code: i64) {
            self.start(pid, 1, &[(field::EXIT_CODE, exit_code)]);
            let path = format!("/proc/{pid}/stat");
            let line = self.tree.root().text(&path).unwrap();
            self.tree.write(&path, &line.replace(") S ", ") Z "));
        }

        fn one(&mut self, pid: i32, with_text: bool) -> ProbeReading {
            let mut report = self.probe.probe(&[target(pid, 900, with_text)]);
            report.readings.remove(0)
        }
    }

    fn target(pid: i32, start_time_ticks: u64, with_text: bool) -> ProbeTarget {
        let key = ProcessKey {
            host_id: "host-a".into(),
            boot_id: "boot-a".into(),
            pid_namespace: NAMESPACE.into(),
            pid: Pid::new(i64::from(pid)).unwrap(),
            start_time_ticks,
        };
        ProbeTarget { key, with_text }
    }

    #[test]
    fn a_running_process_tells_what_it_does() {
        let mut rig = Rig::new("running");
        rig.start(42, 7, &[(field::THREADS, 24), (field::NICE, -5)]);
        for (name, text) in [
            ("io", IO),
            ("status", "Name:\tpython3\nVmSwap:\t    2048 kB\n"),
            (
                "cmdline",
                "/venv/bin/python\0-m\0acme.train\0--epochs\x003\0",
            ),
            ("cgroup", "12:cpu:/old\n0::/user.slice/session-3.scope\n"),
            ("fd/0", ""),
            ("fd/1", ""),
        ] {
            rig.tree.write(&format!("/proc/42/{name}"), text);
        }
        rig.tree.say("/proc/42/cwd", "/home/u/code/ac\u{1b}[31mme");
        rig.tree.say("/proc/42/exe", "/venv/bin/python3.12");
        rig.tree.write("/proc/7/comm", "torchrun\n");
        let vmstat = "nr_free_pages 1\noom_kill_x 5\noom_kill 3\n";
        rig.tree.write("/proc/vmstat", vmstat);
        let report = rig.probe.probe(&[target(42, 900, true)]);
        assert_eq!((report.oom_kills, report.read_boot_ns), (Some(3), 5_000));
        let expected = ProbeReading {
            key: target(42, 900, true).key,
            liveness: ProbeLiveness::Running,
            command: Some("/venv/bin/python -m acme.train --epochs 3".to_owned()),
            cwd: Some("/home/u/code/acme".to_owned()),
            io: Some(IoCounters {
                read_bytes: 4_096,
                write_bytes: 8_192,
            }),
            details: Some(RunDetails {
                parent_pid: Some(7),
                parent_name: "torchrun".to_owned(),
                executable: "/venv/bin/python3.12".to_owned(),
                cgroup: "/user.slice/session-3.scope".to_owned(),
                nice: Some(-5),
            }),
            threads: Some(24),
            swap_bytes: Some(2 << 20),
            open_files: Some(2),
        };
        assert_eq!(report.readings, std::slice::from_ref(&expected));
        let again = ProbeReading {
            command: None,
            cwd: None,
            details: None,
            ..expected
        };
        assert_eq!(rig.one(42, false), again, "its text is not asked for");
    }

    /// What this user may not read is unknown, never zero.
    #[test]
    fn what_cannot_be_read_is_no_zero() {
        let mut rig = Rig::new("unreadable");
        rig.start(42, 0, &[]);
        rig.tree.write("/proc/42/io", "read_bytes: 1\n");
        let expected = ProbeReading {
            liveness: ProbeLiveness::Running,
            threads: Some(0),
            details: Some(RunDetails {
                nice: Some(0),
                ..RunDetails::default()
            }),
            ..ProbeReading::gone(target(42, 900, true).key)
        };
        assert_eq!(rig.one(42, true), expected);
        assert_eq!(rig.probe.probe(&[]).oom_kills, None);
    }

    #[test]
    fn a_number_given_to_another_process_is_gone() {
        let mut rig = Rig::new("reused");
        rig.start(42, 1, &[]);
        let mut elsewhere = target(42, 900, true);
        elsewhere.key.pid_namespace = "pid:[1]".into();
        let targets = [target(42, 901, true), target(43, 900, true), elsewhere];
        for (reading, target) in rig.probe.probe(&targets).readings.iter().zip(&targets) {
            assert_eq!(*reading, ProbeReading::gone(target.key.clone()));
        }
        assert_eq!(rig.one(42, false).liveness, ProbeLiveness::Running);
        let many: Vec<ProbeTarget> = (1..=100).map(|pid| target(pid, 1, false)).collect();
        assert_eq!(rig.probe.probe(&many).readings.len(), MAX_PROBED_PROCESSES);
    }

    /// Once it ended, the kernel closes all it tells of a process to other
    /// users than root, but for its exit code.
    #[test]
    fn a_zombie_tells_how_it_ended_to_whom_it_concerns() {
        let mut rig = Rig::new("zombie");
        let ends = [
            (42, 3 << 8, Some(ExitStatus::Exited(3))),
            (43, 0, Some(ExitStatus::Exited(0))),
            // Another user's.
            (44, 0, None),
            (45, 9, Some(ExitStatus::Signaled(9))),
        ];
        let targets = ends.map(|(pid, ..)| target(pid, 900, true));
        for (pid, ..) in ends {
            rig.start(pid, 1, &[]);
        }
        for pid in [42, 43] {
            rig.tree.write(&format!("/proc/{pid}/fd/0"), "");
        }
        let running = rig.probe.probe(&targets).readings;
        let open_files: Vec<_> = running.iter().map(|it| it.open_files).collect();
        assert_eq!(open_files, [Some(1), Some(1), None, None]);
        for (pid, exit_code, _) in ends {
            rig.zombie(pid, exit_code);
        }
        let ended = rig.probe.probe(&targets).readings;
        for (reading, (pid, _, expected)) in ended.iter().zip(ends) {
            assert_eq!(reading.liveness, ProbeLiveness::Zombie(expected), "{pid}");
            assert_eq!((&reading.command, reading.open_files), (&None, None));
        }
    }

    #[test]
    fn a_long_command_line_is_cut() {
        let mut rig = Rig::new("long");
        rig.start(42, 1, &[]);
        let long = "x".repeat(MAX_PROBE_TEXT_BYTES * 2);
        rig.tree
            .write("/proc/42/cmdline", &format!("run\0{long}\0"));
        let command = rig.one(42, true).command.unwrap();
        assert!(command.len() <= MAX_PROBE_TEXT_BYTES && command.ends_with('…'));
    }

    #[test]
    fn open_files_are_counted_every_ten_seconds() {
        let mut rig = Rig::new("open");
        rig.start(42, 1, &[]);
        rig.tree.write("/proc/42/fd/0", "");
        assert_eq!(rig.one(42, false).open_files, Some(1));
        rig.tree.write("/proc/42/fd/1", "");
        rig.clock.advance_ns(OPEN_FILES_EVERY_NS - 1);
        assert_eq!(rig.one(42, false).open_files, Some(1), "the count stands");
        rig.clock.advance_ns(1);
        assert_eq!(rig.one(42, false).open_files, Some(2));
        assert_eq!(rig.one(43, false).open_files, None);
        assert_eq!(rig.probe.open_files.len(), 0, "forgotten with its process");
    }

    #[test]
    fn an_older_host_names_its_first_hierarchy() {
        let first = cgroup_path("4:memory:/docker/abc\n1:name=systemd:/x\n");
        assert_eq!(first.as_deref(), Some("/docker/abc"));
        assert_eq!(cgroup_path("0::/\n").as_deref(), Some("/"));
        assert_eq!(cgroup_path(""), None);
    }
}
