//! Procfs `process` group: identity, values, descendants and what is read
//! how often. One record per process the plan names (D-79): its CPU ticks,
//! the rest of its `stat` and what its descendants use as tags.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

#[expect(dead_code, reason = "each suite uses its part of the shared helpers")]
#[path = "fixtures/adapters_a/support.rs"]
mod support;

use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dgxtop_adapters::common::SystemFiles;
use dgxtop_adapters::procfs::{HostConstants, ProcfsAdapter};
use dgxtop_adapters::registry::AdapterOptions;
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{BootId, ProcessKey};
use dgxtop_core::metric::ids;
use dgxtop_core::observation::{BatchStatus, Observation, PAGE_CONTINUES, ReadPlan};
use dgxtop_core::ports::TelemetryPort;
use dgxtop_core::process_stat::{self, DescendantStat, ProcessStat};
use dgxtop_core::quality::{Quality, ReadStatus};
use dgxtop_core::testing::{FakeClock, boot_id, host_id};
use support::*;

const HOST: HostConstants = HostConstants {
    clk_tck: Some(100),
    page_size: Some(4096),
};

fn adapter(tree: &FakeTree) -> ProcfsAdapter {
    adapter_of(tree.files())
}

fn adapter_of(files: Arc<dyn SystemFiles>) -> ProcfsAdapter {
    ProcfsAdapter::with_host_constants(
        FakeClock::new(1_000_000_000),
        host_id("test-host"),
        files,
        AdapterOptions::default(),
        HOST,
    )
}

fn process_tree(label: &str) -> FakeTree {
    let tree = FakeTree::new(label);
    write_namespaces(&tree);
    write_process(&tree, 1, "systemd", 10, 5, 1, "100");
    write_process(&tree, 7, "kworker/0:1H", 0, 3, 2, "0");
    write_process(&tree, 42, "my (weird) prog", 250, 50, 90_100, "789");
    tree
}

/// The one record of process `pid`.
fn by_pid(records: &[Observation], pid: u32) -> &Observation {
    let path = format!("/proc/{pid}");
    let mut found = records
        .iter()
        .filter(|record| record.provenance.device_path == path);
    let record = found
        .next()
        .unwrap_or_else(|| panic!("no record for pid {pid}"));
    assert!(found.next().is_none(), "one record per process");
    record
}

fn stat_of(record: &Observation) -> ProcessStat {
    ProcessStat::from_reason_codes(&record.reason_codes)
}

/// The display name before the command line in a record's channel.
fn name_of(record: &Observation) -> String {
    dgxtop_core::naming::split_process_channel(&record.provenance.channel)
        .0
        .to_owned()
}

#[test]
fn process_records_carry_identity_basename_and_values() {
    let tree = process_tree("process-identity");
    let batches = read_processes(&mut adapter(&tree), &[42, 1, 7], 1);
    assert_eq!(batches[0].status, BatchStatus::Ok);
    let records = records(&batches);
    let pids: Vec<&str> = records
        .iter()
        .map(|record| record.provenance.device_path.as_str())
        .collect();
    assert_eq!(
        pids,
        ["/proc/42", "/proc/1", "/proc/7"],
        "as the plan names them"
    );

    let ticks = by_pid(&records, 42);
    assert_eq!(ticks.key.metric_id.as_str(), ids::PROCESS_CPU_TICKS);
    assert_eq!(u64_value(ticks), 300, "utime + stime");
    assert_eq!(ticks.native_unit.as_str(), "ticks");
    assert_eq!(ticks.quality, Quality::Verified);
    assert_eq!(ticks.key.scope.as_str(), "process");
    assert_eq!(
        ticks.key.entity_id.as_str(),
        "process:pid:[4026531836]:42:90100"
    );
    assert_eq!(ticks.provenance.channel, "my (weird) prog");
    assert_eq!(
        ticks.provenance.source_id.as_str(),
        "procfs:pid42.90100:cpu.ticks"
    );
    let key = ProcessKey::from_entity_id(
        &host_id("test-host"),
        &boot_id("fake-boot"),
        ticks.key.entity_id.as_str(),
    )
    .unwrap();
    assert_eq!(key.pid.get(), 42);
    assert_eq!(key.start_time_ticks, 90_100);
    assert_eq!(key.pid_namespace.as_str(), PID_NAMESPACE);
    assert_eq!(key.entity_id().unwrap(), ticks.key.entity_id);

    let owner = std::fs::metadata(tree.path("/proc/42")).unwrap().uid();
    assert_eq!(
        stat_of(ticks),
        ProcessStat {
            rss_bytes: Some(789 * 4096),
            uid: Some(owner),
            state: Some('S'),
            descendants: Some(DescendantStat {
                processes: 0,
                cpu_ticks: Some(0),
                rss_bytes: Some(0),
            }),
        }
    );

    let kernel_thread = by_pid(&records, 7);
    assert_eq!(
        stat_of(kernel_thread).rss_bytes,
        Some(0),
        "a real zero stays zero"
    );
    // Convention: the sanitized command name travels in the channel. `comm`
    // is not a path, so a kernel thread name keeps its `/`.
    assert_eq!(kernel_thread.provenance.channel, "kworker/0:1H");
    for record in &records {
        record.validate().unwrap();
    }
}

/// Nobody asked for a process: nothing is read, not even the list of them.
#[test]
fn a_read_that_names_no_process_reads_nothing() {
    let tree = process_tree("process-nobody");
    let files = tree.faulty();
    let mut adapter = adapter_of(files.clone());
    let batches = read_processes(&mut adapter, &[], 1);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].status, BatchStatus::Ok);
    assert_eq!(records(&batches), []);
    assert_eq!(files.reads_of("/proc"), 0);
}

/// The owner of `/proc/<pid>` is read once per process instance, not
/// every cycle; a new instance of the PID is read again.
#[test]
fn owners_are_read_once_per_process() {
    let tree = process_tree("process-owners");
    let files = tree.faulty();
    let mut adapter = adapter_of(files.clone());
    let owner = std::fs::metadata(tree.path("/proc/42")).unwrap().uid();
    for cycle in 1..=3 {
        let records = records(&read_processes(&mut adapter, &[42], cycle));
        assert_eq!(stat_of(by_pid(&records, 42)).uid, Some(owner));
    }
    assert_eq!(files.reads_of("/proc/42"), 1);
    write_process(&tree, 42, "reused", 1, 1, 95_000, "1");
    let records = records(&read_processes(&mut adapter, &[42], 4));
    assert_eq!(stat_of(by_pid(&records, 42)).uid, Some(owner));
    assert_eq!(
        files.reads_of("/proc/42"),
        2,
        "another instance, read again"
    );
}

/// The `stat` of process `pid` under `parent`: its own and its reaped
/// children's ticks and its resident pages, each as the kernel's text.
fn write_child(tree: &FakeTree, pid: u32, parent: u32, own: &str, reaped: &str, pages: &str) {
    let stat_line = format!(
        "{pid} (worker) S {parent} {pid} {pid} 0 -1 4194560 100 0 0 0 {own} 0 {reaped} 0 20 0 1 0 {pid} 1234567 {pages} 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0\n"
    );
    tree.write(&format!("/proc/{pid}/stat"), &stat_line);
}

/// A training process (42) with two data loaders, one with a helper of its
/// own, beside an unrelated process (60).
fn training(label: &str) -> FakeTree {
    let tree = FakeTree::new(label);
    write_namespaces(&tree);
    write_child(&tree, 1, 0, "9999", "0", "1");
    write_child(&tree, 42, 1, "500", "40", "1");
    write_child(&tree, 50, 42, "120", "0", "1000");
    write_child(&tree, 51, 42, "200", "5", "2000");
    write_child(&tree, 52, 51, "7", "0", "10");
    write_child(&tree, 60, 1, "77", "0", "5");
    tree
}

fn descendants_of(adapter: &mut ProcfsAdapter, pid: i32, cycle: u64) -> DescendantStat {
    let records = records(&read_processes(adapter, &[pid], cycle));
    stat_of(&records[0]).descendants.unwrap()
}

/// The descendants at any depth, their CPU time with what reaped ones
/// left, and their memory (D-77).
#[test]
fn a_record_sums_what_its_descendants_use() {
    let tree = training("process-descendants");
    let mut adapter = adapter(&tree);
    assert_eq!(
        descendants_of(&mut adapter, 42, 1),
        DescendantStat {
            processes: 3,
            cpu_ticks: Some(40 + 120 + 205 + 7),
            rss_bytes: Some(3_010 * 4096),
        }
    );
    // 50 ended and was reaped by 42, a new loader 53 started.
    tree.remove("/proc/50");
    write_child(&tree, 42, 1, "510", "165", "1");
    write_child(&tree, 53, 42, "3", "0", "20");
    assert_eq!(
        descendants_of(&mut adapter, 42, 2),
        DescendantStat {
            processes: 3,
            cpu_ticks: Some(165 + 205 + 7 + 3),
            rss_bytes: Some(2_030 * 4096),
        }
    );
    // 51 ended: its helper 52 now belongs to 1.
    tree.remove("/proc/51");
    write_child(&tree, 52, 1, "8", "0", "10");
    assert_eq!(descendants_of(&mut adapter, 42, 3).processes, 1, "only 53");
}

/// A descendant that moved to another parent while its old one still runs
/// (a subreaper took it) is not counted under the old one.
#[test]
fn a_descendant_that_moved_is_not_counted() {
    let tree = training("process-moved");
    let mut adapter = adapter(&tree);
    assert_eq!(descendants_of(&mut adapter, 42, 1).processes, 3);
    write_child(&tree, 50, 60, "120", "0", "1000");
    assert_eq!(descendants_of(&mut adapter, 42, 2).processes, 2);
    assert_eq!(descendants_of(&mut adapter, 60, 3).processes, 1);
}

/// A descendant's ticks, reaped time or memory the kernel line does not
/// hold as a number make that sum unknown, never smaller.
#[test]
fn an_unknown_part_makes_the_sum_unknown() {
    let tree = training("process-unknown-part");
    write_child(&tree, 50, 42, "x", "0", "1000");
    let used = descendants_of(&mut adapter(&tree), 42, 1);
    assert_eq!((used.processes, used.cpu_ticks), (3, None));
    assert_eq!(used.rss_bytes, Some(3_010 * 4096));
    write_child(&tree, 50, 42, "120", "x", "?");
    let used = descendants_of(&mut adapter(&tree), 42, 1);
    assert_eq!((used.cpu_ticks, used.rss_bytes), (None, None));
}

/// The processes nobody asked about are read when they appear, not every
/// second; the asked one and its family are.
#[test]
fn other_processes_are_read_once() {
    let tree = training("process-read-once");
    let files = tree.faulty();
    let mut adapter = adapter_of(files.clone());
    for cycle in 1..=5 {
        assert_eq!(descendants_of(&mut adapter, 42, cycle).processes, 3);
    }
    assert_eq!(files.reads_of("/proc/60/stat"), 1);
    assert_eq!(files.reads_of("/proc/1/stat"), 1);
    assert_eq!(files.reads_of("/proc/60/cmdline"), 0, "nobody shows it");
    assert_eq!(files.reads_of("/proc/42/stat"), 6, "each time, and as new");
    assert_eq!(files.reads_of("/proc/52/stat"), 6);
}

#[test]
fn hostile_command_names_are_sanitized() {
    let tree = FakeTree::new("process-hostile");
    write_namespaces(&tree);
    write_process(&tree, 9, "evil\u{1b}[2Jname", 1, 1, 5, "1");
    let records = records(&read_processes(&mut adapter(&tree), &[9], 1));
    assert_eq!(records[0].provenance.channel, "evilname");
}

/// D-65: an interpreter's process is named by what it runs, never by an
/// option value; a child whose command line names no program takes its
/// parent's name; a generic name takes its project folder. D-73: the
/// record's channel also carries the command line after the separator;
/// the command line is read once per process.
#[test]
fn processes_are_named_by_what_they_run_and_command_lines_are_read_once() {
    const NAMED: [i32; 4] = [1, 50, 51, 60];
    let tree = FakeTree::new("process-names");
    write_namespaces(&tree);
    write_process(&tree, 1, "systemd", 10, 5, 1, "100");
    write_process(&tree, 50, "python", 1, 1, 500, "10");
    tree.write(
        "/proc/50/cmdline",
        "/venv/bin/python\0-u\0-m\0acme_llm.training.train\0--token\0SECRET\0",
    );
    tree.write(
        "/proc/51/stat",
        "51 (python) S 50 51 51 0 -1 4194560 100 0 0 0 1 1 0 0 20 0 1 0 600 1234567 10 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0\n",
    );
    tree.write(
        "/proc/51/cmdline",
        "python\0-c\0from multiprocessing.spawn import spawn_main\0--multiprocessing-fork\0",
    );
    write_process(&tree, 60, "pt_main_thread", 1, 1, 700, "10");
    tree.write("/proc/60/cmdline", "python3\0main.py\0--listen\0");
    tree.symlink("/proc/60/cwd", "/home/u/ComfyUI");
    let files = tree.faulty();
    let mut adapter = adapter_of(files.clone());
    for cycle in 1..=2 {
        let records = records(&read_processes(&mut adapter, &NAMED, cycle));
        let name = |pid: u32| name_of(by_pid(&records, pid));
        assert_eq!(
            [name(1), name(50), name(51), name(60)],
            [
                "systemd",
                "acme_llm.train",
                "acme_llm.train",
                "ComfyUI/main"
            ]
        );
        // No name holds an option value; the command line is shown as it is.
        assert!(!name(50).contains("SECRET"));
        assert_eq!(
            by_pid(&records, 50).provenance.channel,
            format!(
                "acme_llm.train{}/venv/bin/python -u -m acme_llm.training.train --token SECRET",
                dgxtop_core::naming::PROCESS_COMMAND_SEPARATOR
            )
        );
        assert_eq!(
            by_pid(&records, 1).provenance.channel,
            "systemd",
            "no command line, no separator"
        );
    }
    assert_eq!(
        files.reads_of("/proc/51/cmdline"),
        1,
        "read once per process"
    );
    assert_eq!(files.reads_of("/proc/60/cwd"), 1);
    // A program that sets its title changes its comm: its name is read again.
    write_process(&tree, 50, "VLLM::Worker", 1, 1, 500, "10");
    tree.write("/proc/50/cmdline", "VLLM::Worker\0");
    let records = records(&read_processes(&mut adapter, &NAMED, 3));
    assert_eq!(name_of(by_pid(&records, 50)), "VLLM::Worker");
}

#[test]
fn paging_is_consistent_within_a_cycle_and_reads_again_the_next_cycle() {
    let tree = FakeTree::new("process-paging");
    write_namespaces(&tree);
    let pids: Vec<i32> = (1..=9).collect();
    for pid in 1..=9u32 {
        write_process(&tree, pid, "worker", 1, 1, u64::from(pid), "1");
    }
    let mut adapter = ProcfsAdapter::with_host_constants(
        FakeClock::new(1_000_000_000),
        host_id("test-host"),
        tree.files(),
        AdapterOptions {
            page_size: 4,
            ..AdapterOptions::default()
        },
        HOST,
    );
    let mut page = |cycle, page| {
        adapter.read(&ReadPlan {
            processes: pids.clone(),
            ..read_plan("procfs", "process", cycle, page, Vec::new())
        })
    };
    let first = page(1, 0);
    assert_eq!(first.records.len(), 4);
    assert_eq!(first.status, BatchStatus::Partial);
    assert_eq!(first.error_code.as_deref(), Some(PAGE_CONTINUES));
    write_process(&tree, 9, "changed", 50, 1, 9, "1");
    let second = page(1, 1);
    let third = page(1, 2);
    assert_eq!(second.records.len(), 4);
    assert!(second.continues());
    assert_eq!(third.records.len(), 1);
    assert_eq!(third.status, BatchStatus::Ok);
    assert_eq!(
        u64_value(&third.records[0]),
        2,
        "later pages slice the page-0 snapshot"
    );
    assert_eq!(first.started_boot_ns, third.started_boot_ns);
    page(2, 0);
    page(2, 1);
    assert_eq!(u64_value(&page(2, 2).records[0]), 51);
}

#[test]
fn vanished_and_unparsable_processes_are_not_error_records() {
    let tree = process_tree("process-vanished");
    tree.mkdir("/proc/60");
    tree.write("/proc/61/stat", "garbage");
    tree.mkdir("/proc/self");
    tree.mkdir("/proc/sys");
    let batches = read_processes(&mut adapter(&tree), &[1, 7, 42, 60, 61, 99], 1);
    let records = records(&batches);
    assert_eq!(records.len(), 3);
    assert!(
        records
            .iter()
            .all(|record| record.read_status == ReadStatus::Ok)
    );
    assert_eq!(
        batches[0].error_code.as_deref(),
        Some("PROCESS_STAT_UNPARSABLE")
    );
}

#[test]
fn overflowing_values_become_error_records() {
    let tree = FakeTree::new("process-overflow");
    write_namespaces(&tree);
    write_process(&tree, 70, "big", u64::MAX, 1, 3, "18446744073709551615");
    let records = records(&read_processes(&mut adapter(&tree), &[70], 1));
    let ticks = by_pid(&records, 70);
    assert_eq!(ticks.read_status, ReadStatus::Error);
    assert_eq!(ticks.value, None);
    assert_eq!(ticks.reason_codes[0], "CPU_TICKS_OVERFLOW");
    assert!(
        ticks
            .reason_codes
            .contains(&process_stat::RSS_BYTES_OVERFLOW.to_owned())
    );
    let stat = stat_of(ticks);
    assert_eq!(stat.rss_bytes, None, "an overflow is no value");
    assert_eq!(stat.state, Some('S'), "the rest of the stat stays");
    ticks.validate().unwrap();
}

#[test]
fn unknown_page_size_is_unsupported_not_zero() {
    let tree = process_tree("process-pagesize");
    let mut adapter = ProcfsAdapter::with_host_constants(
        FakeClock::new(1),
        host_id("test-host"),
        tree.files(),
        AdapterOptions::default(),
        HostConstants {
            clk_tck: None,
            page_size: None,
        },
    );
    let records = records(&read_processes(&mut adapter, &[42], 1));
    let record = by_pid(&records, 42);
    assert_eq!(record.read_status, ReadStatus::Ok, "the ticks still count");
    assert_eq!(stat_of(record).rss_bytes, None);
    assert!(
        record
            .reason_codes
            .contains(&process_stat::PAGE_SIZE_UNKNOWN.to_owned())
    );
}

#[test]
fn missing_pid_namespace_fails_the_process_group() {
    let tree = FakeTree::new("process-nons");
    write_process(&tree, 42, "x", 1, 1, 1, "1");
    let batches = read_processes(&mut adapter(&tree), &[42], 1);
    assert_eq!(batches[0].status, BatchStatus::Failed);
    assert_eq!(
        batches[0].error_code.as_deref(),
        Some("PID_NAMESPACE_UNKNOWN")
    );
}

/// Clock that advances 1 ms on every reading, so a long look around hits
/// its deadline.
struct SteppingClock {
    now: AtomicU64,
}

impl TimeProvider for SteppingClock {
    fn boot_id(&self) -> BootId {
        boot_id("fake-boot")
    }

    fn now_boot_ns(&self) -> u64 {
        self.now.fetch_add(1_000_000, Ordering::SeqCst)
    }

    fn now_utc_ns(&self) -> i128 {
        0
    }
}

/// The first look at every process of the machine stops at the deadline:
/// the named process keeps its own figures, half a tree is no family, and
/// the next read starts over.
#[test]
fn the_look_around_stops_at_the_deadline() {
    let tree = training("process-deadline");
    for pid in 100..=400u32 {
        write_child(&tree, pid, 1, "1", "0", "1");
    }
    let clock = Arc::new(SteppingClock {
        now: AtomicU64::new(1_000_000_000),
    });
    let mut adapter = ProcfsAdapter::with_host_constants(
        clock,
        host_id("test-host"),
        tree.files(),
        AdapterOptions::default(),
        HOST,
    );
    let plan = |cycle, deadline_boot_ns| ReadPlan {
        processes: vec![42],
        deadline_boot_ns,
        ..read_plan("procfs", "process", cycle, 0, Vec::new())
    };
    let late = adapter.read(&plan(1, 1_000_000_000 + 4 * 1_000_000));
    assert_eq!(late.error_code.as_deref(), Some("PROCESS_SCAN_DEADLINE"));
    assert_eq!(late.records.len(), 1);
    assert_eq!(u64_value(&late.records[0]), 500);
    assert_eq!(stat_of(&late.records[0]).descendants, None);
    let next = adapter.read(&plan(2, u64::MAX));
    assert_eq!(stat_of(&next.records[0]).descendants.unwrap().processes, 3);
}
