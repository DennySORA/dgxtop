//! What the kernel says of the host, its CPUs, its memory, its disks and its
//! processes, in `/proc` and the parts of `/sys` that belong to it.

mod arm_cores;
mod command;
mod cpu;
mod disk;
mod host;
mod kernel;
mod machine;
mod memory;
mod pressure;
mod probe;
mod process;
mod running;
mod stat;
mod throttle;
mod tree;
mod vmstat;

use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::Pid;
use dgxtop_core::pressure::PressureResource;
use dgxtop_core::reading::{Adapter, Catalog, ReadGroup, Readings};

use self::cpu::Cpus;
use self::disk::Disks;
use self::host::Host;
use self::kernel::Kernel;
use self::memory::Memory;
use self::pressure::Pressure;
pub use self::probe::ProcfsProcessProbe;
use self::process::Processes;
use self::throttle::Throttle;
use crate::files::Root;
use crate::told::Told;

/// Reads `/proc`.
pub struct Procfs {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    page_bytes: u64,
    host: Host,
    cpus: Cpus,
    cpu_pressure: Pressure,
    memory: Memory,
    memory_pressure: Pressure,
    disks: Disks,
    io_pressure: Pressure,
    kernel: Kernel,
    throttle: Throttle,
    /// `None` while nobody asks about one.
    processes: Option<Processes>,
    told: Told,
    buffer: Vec<u8>,
}

impl fmt::Debug for Procfs {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Procfs");
        debug.field("root", &self.root).finish_non_exhaustive()
    }
}

impl Procfs {
    #[must_use]
    pub fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        let page_bytes = rustix::param::page_size() as u64;
        Self {
            host: Host::new(&root),
            cpus: Cpus::new(&root),
            cpu_pressure: Pressure::new(&root, PressureResource::Cpu),
            memory: Memory::new(&root, page_bytes),
            memory_pressure: Pressure::new(&root, PressureResource::Memory),
            disks: Disks::new(&root),
            io_pressure: Pressure::new(&root, PressureResource::Io),
            kernel: Kernel::new(&root),
            throttle: Throttle::default(),
            processes: None,
            told: Told::default(),
            buffer: Vec::new(),
            page_bytes,
            root,
            clock,
        }
    }

    fn read_processes(&mut self, wanted: &[Pid], readings: &mut Readings) {
        if wanted.is_empty() {
            self.processes = None;
            return;
        }
        let new = || Processes::new(&self.root, self.page_bytes);
        readings.processes = self.processes.get_or_insert_with(new).read(wanted);
    }
}

impl Adapter for Procfs {
    fn discover(&mut self) -> Option<Catalog> {
        let mut found = Catalog::default();
        let buffer = &mut self.buffer;
        self.host.discover(&self.root, &mut found);
        self.cpus.discover(&self.root, buffer, &mut found);
        self.cpu_pressure.discover(buffer, &mut found);
        self.memory.discover(buffer, &mut found);
        self.memory_pressure.discover(buffer, &mut found);
        self.disks.discover(&self.root, buffer, &mut found);
        self.io_pressure.discover(buffer, &mut found);
        self.kernel.discover(&mut found);
        self.throttle.discover(&self.root, &self.cpus, &mut found);
        if let Some(processes) = &mut self.processes {
            processes.begin_again();
        }
        self.told.news(found)
    }

    fn read(&mut self, group: ReadGroup, processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        let buffer = &mut self.buffer;
        match group {
            ReadGroup::Cpu => {
                self.cpus.read(buffer, &mut readings);
                self.host.read(buffer, &mut readings);
                self.cpu_pressure.read(buffer, &mut readings);
            }
            ReadGroup::Memory => {
                self.memory.read(buffer, &mut readings);
                self.memory_pressure.read(buffer, &mut readings);
            }
            ReadGroup::Disk => {
                self.disks.read(buffer, &mut readings);
                self.io_pressure.read(buffer, &mut readings);
            }
            ReadGroup::Kernel => {
                self.kernel.read(buffer, &mut readings);
                self.throttle.read(buffer, &mut readings);
            }
            ReadGroup::Process => self.read_processes(processes, &mut readings),
            _ => {}
        }
        readings
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::files::tests::Tree;
    use crate::procfs::stat::tests::stat_line;

    #[test]
    fn a_group_tells_what_was_found_for_it() {
        let tree = Tree::new("procfs");
        for (path, text) in [
            ("sys/kernel/hostname", "spark\n"),
            ("loadavg", "0.5 0.4 0.3 2/300 42\n"),
            ("stat", "cpu  1 1 1 1 1 1 1 1\ncpu0 1 1 1 1 1 1 1 1\n"),
            ("meminfo", "MemTotal: 8 kB\n"),
            ("diskstats", " 8 0 sda 1 0 1 1 1 0 1 1 0 0 0\n"),
            ("42/stat", &stat_line(42, "a", 1, &[])),
        ] {
            tree.write(&format!("/proc/{path}"), text);
        }
        for resource in ["cpu", "memory", "io"] {
            let row = "some avg10=0 avg60=0 avg300=0 total=0\n";
            tree.write(&format!("/proc/pressure/{resource}"), row);
        }
        let clock = FakeClock::new(5);
        let mut procfs = Procfs::new(tree.root(), clock.clone());
        let found = procfs.discover().unwrap();
        assert_eq!(procfs.discover(), None, "no news");
        assert_eq!(found.entities[0].name, "spark");
        let mut told = 0;
        let of_the_host = [
            ReadGroup::Cpu,
            ReadGroup::Memory,
            ReadGroup::Disk,
            ReadGroup::Kernel,
        ];
        for group in of_the_host {
            clock.advance_ns(1);
            let readings = procfs.read(group, &[]);
            assert_eq!(readings.at_ns, clock.now_boot_ns());
            for reading in &readings.values {
                let source = &found.sources[reading.source as usize];
                assert_eq!(source.group, group, "{}", source.id);
            }
            told += readings.values.len();
        }
        assert_eq!(told, found.sources.len(), "each once");
        let pid = Pid::new(42).unwrap();
        let readings = procfs.read(ReadGroup::Process, &[pid]);
        assert_eq!(readings.processes[0].pid, pid);
        assert!(procfs.processes.is_some());
        let readings = procfs.read(ReadGroup::Process, &[]);
        assert_eq!(readings.processes, []);
        assert!(procfs.processes.is_none(), "nobody asks for any");
    }
}
