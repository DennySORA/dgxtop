//! The processes someone asks about: what they are called, what they use and
//! what their descendants use together (D-65, D-73, D-77).

use std::collections::HashMap;

use dgxtop_core::identity::Pid;
use dgxtop_core::reading::{DescendantFacts, Missing, ProcessFacts};

use super::command::{Named, command_text, name_process, read_argv};
use super::running::Running;
use super::stat::Stat;
use super::tree::Tree;
use crate::files::{Root, missing};

/// The longest command line a table shows.
const MAX_COMMAND_BYTES: usize = 159;

#[derive(Debug)]
pub(super) struct Processes {
    root: Root,
    page_bytes: u64,
    running: Running,
    tree: Tree,
    /// By the number and the start of the process.
    known: HashMap<(i32, u64), Known>,
    /// Those read in this reading; `None` for one that ended.
    stats: HashMap<i32, Option<Stat>>,
    buffer: Vec<u8>,
}

/// What stays the same while a process runs, so it is read once, and again
/// when the process calls itself something else.
#[derive(Debug)]
struct Known {
    comm: String,
    name: String,
    command: String,
    uid: Option<u32>,
}

impl Processes {
    pub(super) fn new(root: &Root, page_bytes: u64) -> Self {
        Self {
            root: root.clone(),
            page_bytes,
            running: Running::new(root),
            tree: Tree::default(),
            known: HashMap::new(),
            stats: HashMap::new(),
            buffer: Vec::new(),
        }
    }

    /// Makes the next reading look at all processes, and so forget those
    /// that ended.
    pub(super) const fn begin_again(&mut self) {
        self.running.begin_again();
    }

    /// The facts of those of the `wanted` processes that run.
    pub(super) fn read(&mut self, wanted: &[Pid]) -> Vec<ProcessFacts> {
        self.stats.clear();
        let mut met = Vec::with_capacity(wanted.len());
        for pid in wanted {
            met.extend(self.meet(pid.get()).map(|stat| (*pid, stat)));
        }
        self.known.retain(|(number, start), _| {
            met.iter()
                .any(|(pid, stat)| pid.get() == *number && stat.start_ticks == *start)
        });
        let is_tree_known = !met.is_empty() && self.renew_tree();
        let facts = |(pid, stat): (Pid, Stat)| {
            let descendants = is_tree_known.then(|| self.descendants(&stat));
            let known = self.known.get(&(stat.pid, stat.start_ticks))?;
            Some(ProcessFacts {
                pid,
                start_ticks: stat.start_ticks,
                name: known.name.clone(),
                command: known.command.clone(),
                uid: known.uid,
                state: stat.state,
                cpu_ticks: stat.own_ticks,
                rss_bytes: stat.resident_pages.checked_mul(self.page_bytes),
                descendants,
            })
        };
        met.into_iter().filter_map(facts).collect()
    }

    /// Reads a wanted process, and what it is called where that is unknown.
    fn meet(&mut self, pid: i32) -> Option<Stat> {
        let (stat, comm) = Stat::read(&self.root, pid, &mut self.buffer)?;
        let process = (pid, stat.start_ticks);
        let known = self.known.get(&process);
        if known.is_none_or(|known| known.comm != comm) {
            let comm = comm.into_owned();
            let known = Known::of(&self.root, &stat, comm, &mut self.buffer)?;
            self.known.insert(process, known);
        }
        self.note(pid, Some(stat));
        Some(stat)
    }

    /// Brings the tree up to the processes that run now. Whether `/proc`
    /// lists them.
    fn renew_tree(&mut self) -> bool {
        let Ok(look) = self.running.look(&mut self.buffer) else {
            return false;
        };
        if look.is_whole {
            self.tree.keep(&look.pids);
        }
        for pid in look.pids {
            if pid > look.before || !self.tree.knows(pid) {
                self.find(pid);
            }
        }
        true
    }

    /// What the descendants of `root` use together, now and, of the CPU,
    /// since each started: the time of one that ended is its parent's then.
    fn descendants(&mut self, root: &Stat) -> DescendantFacts {
        let family = self.family(root.pid);
        let ticks = family.iter().fold(root.reaped_ticks, |sum, stat| {
            sum.saturating_add(stat.own_ticks)
                .saturating_add(stat.reaped_ticks)
        });
        let pages = family
            .iter()
            .try_fold(0_u64, |sum, stat| sum.checked_add(stat.resident_pages));
        DescendantFacts {
            processes: family.len() as u64,
            cpu_ticks: Some(ticks),
            rss_bytes: pages.and_then(|pages| pages.checked_mul(self.page_bytes)),
        }
    }

    /// The descendants of `pid`. When a process ends one of its ancestors
    /// takes its children over, so a family is whole once none of its
    /// members was found elsewhere than expected.
    fn family(&mut self, pid: i32) -> Vec<Stat> {
        loop {
            let family = self.tree.family(pid);
            let mut is_settled = true;
            for member in &family {
                is_settled &= !self.find(*member);
            }
            if is_settled {
                let stat = |member| self.stats.get(member).copied().flatten();
                return family.iter().skip(1).filter_map(stat).collect();
            }
        }
    }

    /// Reads where a process is in the tree, once in a reading. Whether that
    /// is news.
    fn find(&mut self, pid: i32) -> bool {
        if self.stats.contains_key(&pid) {
            return false;
        }
        let read = Stat::read(&self.root, pid, &mut self.buffer);
        let stat = read.map(|(stat, _)| stat);
        self.note(pid, stat)
    }

    fn note(&mut self, pid: i32, stat: Option<Stat>) -> bool {
        self.stats.insert(pid, stat);
        self.tree.place(pid, stat.map(|stat| stat.parent))
    }
}

impl Known {
    /// `None` when the process just ended.
    fn of(root: &Root, stat: &Stat, comm: String, buffer: &mut Vec<u8>) -> Option<Self> {
        // The folder is its user's even where the kernel keeps all in it
        // from that user.
        let uid = match root.owner(&format!("/proc/{}", stat.pid)) {
            Err(error) if missing(&error) == Missing::Removed => return None,
            uid => uid.ok(),
        };
        let argv = read_argv(root, stat.pid).unwrap_or_default();
        let name = match name_of(root, stat.pid, &comm, &argv) {
            Named::Name(name) => name,
            Named::Inherit { fallback } => own_name(root, stat.parent, buffer).unwrap_or(fallback),
        };
        Some(Self {
            comm,
            name,
            command: command_text(&argv, MAX_COMMAND_BYTES),
            uid,
        })
    }
}

/// What a process is called: its `comm`, or what it runs where that says too
/// little.
fn name_of(root: &Root, pid: i32, comm: &str, argv: &[String]) -> Named {
    name_process(comm, argv, || {
        let folder = root.link(&format!("/proc/{pid}/cwd")).ok()?;
        folder.to_str().map(str::to_owned)
    })
}

/// The name of `pid` where its own command line gives it one.
fn own_name(root: &Root, pid: i32, buffer: &mut Vec<u8>) -> Option<String> {
    let (_, comm) = Stat::read(root, pid, buffer)?;
    let argv = read_argv(root, pid).unwrap_or_default();
    match name_of(root, pid, &comm, &argv) {
        Named::Name(name) => Some(name),
        Named::Inherit { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::files::tests::Tree;
    use crate::procfs::stat::field;
    use crate::procfs::stat::tests::stat_line;

    const PAGE_BYTES: u64 = 4_096;

    struct Rig {
        tree: Tree,
        processes: Processes,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let tree = Tree::new(&format!("process-{name}"));
            let processes = Processes::new(&tree.root(), PAGE_BYTES);
            Self { tree, processes }
        }

        fn run(&self, pid: i32, comm: &str, parent: i32, fields: &[(usize, i64)]) {
            let line = stat_line(pid, comm, parent, fields);
            self.tree.write(&format!("/proc/{pid}/stat"), &line);
        }

        /// One that used so much CPU time, as did its children that ended,
        /// and holds so many pages.
        fn work(&self, pid: i32, parent: i32, own: i64, reaped: i64, pages: i64) {
            let fields = [
                (field::USER_TICKS, own),
                (field::REAPED_SYSTEM_TICKS, reaped),
                (field::RESIDENT_PAGES, pages),
            ];
            self.run(pid, "worker", parent, &fields);
        }

        fn end(&self, pid: i32) {
            self.tree.remove(&format!("/proc/{pid}"));
        }

        fn command(&self, pid: i32, arguments: &str) {
            let path = format!("/proc/{pid}/cmdline");
            self.tree.write(&path, &arguments.replace(' ', "\0"));
        }

        fn read(&mut self, pids: &[i32]) -> Vec<ProcessFacts> {
            let pid = |pid: &i32| Pid::new(i64::from(*pid)).unwrap();
            let pids: Vec<Pid> = pids.iter().map(pid).collect();
            self.processes.read(&pids)
        }

        fn name(&mut self, pid: i32) -> String {
            self.read(&[pid]).remove(0).name
        }

        fn descendants(&mut self, pid: i32) -> DescendantFacts {
            self.read(&[pid])[0].descendants.unwrap()
        }
    }

    /// A training run (42) with two data loaders, one with a helper of its
    /// own, beside another process (60).
    fn training(name: &str) -> Rig {
        let rig = Rig::new(name);
        rig.work(1, 0, 9_999, 0, 1);
        rig.work(42, 1, 500, 40, 1);
        rig.work(50, 42, 120, 0, 1_000);
        rig.work(51, 42, 200, 5, 2_000);
        rig.work(52, 51, 7, 0, 10);
        rig.work(60, 1, 77, 0, 5);
        rig
    }

    #[test]
    fn a_process_is_told_with_what_its_descendants_use() {
        let mut rig = training("family");
        let facts = rig.read(&[60, 42]);
        assert_eq!(
            facts[0].descendants,
            Some(DescendantFacts {
                cpu_ticks: Some(0),
                rss_bytes: Some(0),
                processes: 0,
            })
        );
        let expected = ProcessFacts {
            pid: Pid::new(42).unwrap(),
            start_ticks: 0,
            name: "worker".to_owned(),
            command: String::new(),
            uid: rig.tree.root().owner("/proc/42").ok(),
            state: Some('S'),
            cpu_ticks: 500,
            rss_bytes: Some(PAGE_BYTES),
            descendants: Some(DescendantFacts {
                processes: 3,
                cpu_ticks: Some(40 + 120 + 205 + 7),
                rss_bytes: Some(3_010 * PAGE_BYTES),
            }),
        };
        assert_eq!(facts[1], expected);
    }

    #[test]
    fn a_family_is_who_belongs_to_it_now() {
        let mut rig = training("moves");
        assert_eq!(rig.descendants(42).processes, 3);
        // A loader ended, so its time is 42's, and another one started.
        rig.end(50);
        rig.work(42, 1, 510, 165, 1);
        rig.work(53, 42, 3, 0, 20);
        let expected = DescendantFacts {
            processes: 3,
            cpu_ticks: Some(165 + 205 + 7 + 3),
            rss_bytes: Some(2_030 * PAGE_BYTES),
        };
        assert_eq!(rig.descendants(42), expected);
        // The other ended, and 1 took its helper.
        rig.end(51);
        rig.work(52, 1, 8, 0, 10);
        assert_eq!(rig.descendants(42).processes, 1);
        // 60 took one over while the run goes on.
        rig.work(53, 60, 3, 0, 20);
        assert_eq!(rig.descendants(42).processes, 0);
        assert_eq!(rig.descendants(60).processes, 1);
    }

    #[test]
    fn a_process_is_named_once_until_it_calls_itself_something_else() {
        let mut rig = Rig::new("names");
        rig.run(42, "python3", 1, &[]);
        rig.command(42, "python3 /work/lora/train.py --epochs 3 ");
        let facts = rig.read(&[42]).remove(0);
        assert_eq!(facts.name, "lora/train");
        assert_eq!(facts.command, "python3 /work/lora/train.py --epochs 3");
        rig.command(42, "python3 /work/lora/other.py ");
        assert_eq!(rig.name(42), "lora/train", "nothing says it changed");
        rig.run(42, "pt_main_thread", 1, &[]);
        assert_eq!(rig.name(42), "other");
        // Its number is another process's now.
        rig.command(42, "sleep 9 ");
        rig.run(42, "sleep", 1, &[(field::START_TICKS, 700)]);
        let facts = rig.read(&[42]).remove(0);
        assert_eq!((facts.name.as_str(), facts.start_ticks), ("sleep", 700));
        assert_eq!(facts.command, "sleep 9");
        assert_eq!(rig.processes.known.len(), 1);
    }

    #[test]
    fn a_process_without_a_name_of_its_own_has_its_parents() {
        let mut rig = Rig::new("parents");
        rig.run(42, "python3", 1, &[]);
        rig.command(42, "python3 -m vllm.entrypoints.openai.api_server ");
        for (pid, parent) in [(43, 42), (44, 43)] {
            rig.run(pid, "python3", parent, &[]);
            rig.command(pid, "python3 -c spawn_main() ");
        }
        rig.run(45, "evil\u{1b}[2Jname", 1, &[]);
        assert_eq!(rig.name(43), "vllm.api_server");
        assert_eq!(rig.name(44), "python", "its parent has none either");
        assert_eq!(rig.name(45), "evilname");
    }

    #[test]
    fn a_process_that_is_not_there_is_left_out() {
        let mut rig = training("gone");
        rig.tree.write("/proc/61/stat", "garbage");
        rig.tree.write("/proc/62/status", "");
        let facts = rig.read(&[61, 60, 62, 99, 42]);
        let pids: Vec<i32> = facts.iter().map(|facts| facts.pid.get()).collect();
        assert_eq!(pids, [60, 42]);
        assert_eq!(rig.read(&[99]), []);
    }

    /// The kernel's own list is read from where the last look ended.
    #[test]
    fn a_child_is_counted_as_soon_as_it_runs() {
        let mut processes = Processes::new(&Root::host(), PAGE_BYTES);
        let own = Pid::new(i64::from(std::process::id())).unwrap();
        let mut count = || {
            let facts = processes.read(&[own]);
            facts[0].descendants.unwrap().processes
        };
        assert_eq!(count(), 0);
        let mut child = Command::new("sleep").arg("9").spawn().unwrap();
        assert_eq!(count(), 1);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(count(), 0);
    }
}
