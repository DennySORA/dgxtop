//! The process table (AT09, D-150): the processes the kernel lists, joined
//! with what each GPU's driver lists.
//!
//! A process is read once and stands in one row, however many GPUs it
//! uses. A GPU's list names PIDs only, and the kernel hands a PID out
//! again: a row gets its GPUs only when its process had started before the
//! list was read.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::{EntityId, Pid, ProcessKey};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::process_table::{ProcessDescendants, ProcessGpuLink, ProcessRow, ProcessTable};
use dgxtop_core::reading::{DescendantFacts, GpuProcess, ProcessFacts};
use dgxtop_core::snapshot::Host;

use crate::change::per_second;

/// Processes a table holds at most.
const MAX_ROWS: usize = 256;
/// Uses of a GPU a table holds at most.
const MAX_LINKS: usize = 1024;

/// How the times of this host's processes are counted.
#[derive(Debug, Clone, Copy)]
pub struct Clock<'a> {
    pub host: &'a Host,
    /// Clock ticks in a second, as the kernel counts CPU time and starts.
    /// Without it no time says anything.
    pub ticks_per_second: Option<u64>,
}

/// A process: a PID and when it started.
type Instance = (Pid, u64);

/// CPU time spent until a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spent {
    ticks: u64,
    at_ns: u64,
}

/// The CPU time each process and its descendants had spent when they were
/// read last: what the next reading's percentages count from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CpuTimes {
    spent: BTreeMap<Instance, (Spent, Option<Spent>)>,
    window_ns: u64,
}

/// The processes read at `at_ns`, without their GPUs, and the times the
/// next reading counts from.
///
/// A process has no percentage in its first reading, nor in one more than
/// `window_ns` after the last: the host may have slept between them.
#[must_use]
pub fn rows(
    clock: Clock<'_>,
    facts: Vec<ProcessFacts>,
    at_ns: u64,
    before: &CpuTimes,
    window_ns: u64,
) -> (Vec<ProcessRow>, CpuTimes) {
    let mut times = CpuTimes {
        spent: BTreeMap::new(),
        window_ns,
    };
    let longest_ns = window_ns.max(before.window_ns);
    let percent = |before: Option<Spent>, now: Spent| {
        let before = before?;
        let elapsed_ns = now.at_ns.checked_sub(before.at_ns).filter(|ns| *ns > 0)?;
        let ticks = now.ticks.checked_sub(before.ticks)?;
        let whole = clock.ticks_per_second.filter(|ticks| *ticks > 0)?;
        (elapsed_ns <= longest_ns)
            .then(|| per_second(ticks, elapsed_ns) / whole.to_f64_lossy() * 100.0)
    };
    let rows = facts
        .into_iter()
        .map(|process| {
            let instance = (process.pid, process.start_ticks);
            let (own_before, below_before) = before.spent.get(&instance).copied().unzip();
            let below_before = below_before.flatten();
            let own = Spent {
                ticks: process.cpu_ticks,
                at_ns,
            };
            let below = process
                .descendants
                .and_then(|below| below.cpu_ticks)
                .map(|ticks| Spent { ticks, at_ns });
            // An unknown sum leaves the last known one to count from.
            times.spent.insert(instance, (own, below.or(below_before)));
            ProcessRow {
                key: key_of(clock.host, instance),
                name: process.name,
                command: process.command,
                uid: process.uid,
                state: process.state,
                cpu_percent: percent(own_before, own),
                rss_bytes: process.rss_bytes,
                gpus: Vec::new(),
                descendants: process.descendants.map(|facts: DescendantFacts| {
                    ProcessDescendants {
                        processes: facts.processes,
                        // Time that left the tree unreaped makes the sum
                        // smaller: no percentage then.
                        cpu_percent: below.and_then(|below| percent(below_before, below)),
                        rss_bytes: facts.rss_bytes,
                    }
                }),
            }
        })
        .collect();
    (rows, times)
}

fn key_of(host: &Host, (pid, start_time_ticks): Instance) -> ProcessKey {
    ProcessKey {
        host_id: host.id.clone(),
        boot_id: host.boot.clone(),
        pid_namespace: host.pid_namespace.clone(),
        pid,
        start_time_ticks,
    }
}

/// The processes a GPU's driver listed at one moment, each once.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuList {
    pub processes: Vec<GpuProcess>,
    pub at_ns: u64,
}

/// The table of `rows`, read at `read_ns`, with what each of them uses of
/// the GPUs in `lists`.
#[must_use]
pub fn table(
    clock: Clock<'_>,
    mut rows: Vec<ProcessRow>,
    read_ns: u64,
    lists: &BTreeMap<EntityId, GpuList>,
) -> ProcessTable {
    let by_pid: BTreeMap<Pid, usize> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| (row.key.pid, index))
        .collect();
    for (gpu, list) in lists {
        for process in &list.processes {
            let row = by_pid
                .get(&process.pid)
                .and_then(|index| rows.get_mut(*index));
            if let Some(row) = row
                && had_started(clock, &row.key, list.at_ns)
            {
                row.gpus.push(link(gpu, process));
            }
        }
    }
    rows.sort_by(first_shown);
    let truncated = rows.len() > MAX_ROWS;
    rows.truncate(MAX_ROWS);
    let mut room = MAX_LINKS;
    let mut gpu_links_truncated = false;
    for row in &mut rows {
        gpu_links_truncated |= row.gpus.len() > room;
        row.gpus.truncate(room);
        room -= row.gpus.len();
    }
    ProcessTable {
        rows,
        truncated,
        gpu_links_truncated,
        read_ns,
        gpu_listed_bytes: lists
            .iter()
            .filter(|(_, list)| !list.processes.is_empty())
            .map(|(gpu, list)| (gpu.clone(), held(list)))
            .collect(),
    }
}

/// Whether the process of `key` had started at `at_ns`. A recording's
/// starts are on the clock of another host, so nothing says it had not;
/// without the length of a tick nothing says it had.
fn had_started(clock: Clock<'_>, key: &ProcessKey, at_ns: u64) -> bool {
    let Some(ticks) = clock.ticks_per_second.filter(|ticks| *ticks > 0) else {
        return false;
    };
    let start_ns = u128::from(key.start_time_ticks) * u128::from(NANOS_PER_SECOND);
    clock.host.is_replay || start_ns / u128::from(ticks) <= u128::from(at_ns)
}

fn link(gpu: &EntityId, process: &GpuProcess) -> ProcessGpuLink {
    ProcessGpuLink {
        gpu: gpu.clone(),
        usage: process.usage,
        utilization_percent: process.utilization_percent,
        encoder_percent: process.encoder_percent,
        decoder_percent: process.decoder_percent,
        memory_bytes: process.memory_bytes,
    }
}

/// The memory of every process of `list` that tells it, also of one without
/// a row.
fn held(list: &GpuList) -> u64 {
    list.processes
        .iter()
        .filter_map(|process| process.memory_bytes)
        .fold(0, u64::saturating_add)
}

/// The processes on a GPU first, then the busiest, then the largest: no
/// reading before the others changes that order.
fn first_shown(left: &ProcessRow, right: &ProcessRow) -> Ordering {
    let cpu = |row: &ProcessRow| row.cpu_percent.unwrap_or(-1.0);
    (right.gpus.is_empty().cmp(&left.gpus.is_empty()))
        .reverse()
        .then_with(|| cpu(right).total_cmp(&cpu(left)))
        .then_with(|| right.rss_bytes.cmp(&left.rss_bytes))
        .then_with(|| left.key.cmp(&right.key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::process_table::GpuUsageKind;
    use dgxtop_core::testing::host;

    const SECOND: u64 = NANOS_PER_SECOND;
    const LONG: u64 = 3 * SECOND;

    fn facts(pid: i64, start_ticks: u64, cpu_ticks: u64) -> ProcessFacts {
        ProcessFacts {
            pid: Pid::new(pid).unwrap(),
            start_ticks,
            name: format!("p{pid}"),
            command: String::new(),
            uid: Some(1000),
            state: Some('S'),
            cpu_ticks,
            rss_bytes: Some(u64::try_from(pid).unwrap()),
            descendants: None,
        }
    }

    const fn below(cpu_ticks: Option<u64>) -> DescendantFacts {
        DescendantFacts {
            processes: 2,
            cpu_ticks,
            rss_bytes: None,
        }
    }

    fn uses(pid: i64, memory_bytes: Option<u64>) -> GpuProcess {
        GpuProcess {
            pid: Pid::new(pid).unwrap(),
            usage: GpuUsageKind::Compute,
            memory_bytes,
            utilization_percent: None,
            encoder_percent: None,
            decoder_percent: None,
        }
    }

    fn lists(gpu: &str, at_ns: u64, processes: Vec<GpuProcess>) -> BTreeMap<EntityId, GpuList> {
        BTreeMap::from([(gpu.into(), GpuList { processes, at_ns })])
    }

    /// CPU% is of one core and counts from the same process's last reading;
    /// another process behind its PID starts anew.
    #[test]
    fn a_percentage_counts_from_the_same_process() {
        let host = host();
        let clock = Clock {
            host: &host,
            ticks_per_second: Some(100),
        };
        let first = vec![facts(7, 50, 1_000), facts(8, 50, 10)];
        let (rows_1, times) = rows(clock, first, SECOND, &CpuTimes::default(), LONG);
        assert_eq!(rows_1[0].cpu_percent, None, "no zero before it is known");
        let second = vec![facts(7, 50, 1_250), facts(8, 51, 500)];
        let (rows_2, times) = rows(clock, second, 2 * SECOND, &times, LONG);
        assert_eq!(rows_2[0].cpu_percent, Some(250.0), "2.5 cores");
        assert_eq!(rows_2[1].cpu_percent, None, "PID 8 is another process");
        // After a sleep of the host nothing is known of the present.
        let (rows_3, _) = rows(clock, vec![facts(7, 50, 1_300)], 9 * SECOND, &times, LONG);
        assert_eq!(rows_3[0].cpu_percent, None);
        let no_ticks = Clock {
            ticks_per_second: None,
            ..clock
        };
        let (rows_4, _) = rows(
            no_ticks,
            vec![facts(7, 50, 1_300)],
            3 * SECOND,
            &times,
            LONG,
        );
        assert_eq!(rows_4[0].cpu_percent, None);
    }

    #[test]
    fn descendants_count_from_their_last_known_sum() {
        let host = host();
        let clock = Clock {
            host: &host,
            ticks_per_second: Some(100),
        };
        let mut times = CpuTimes::default();
        let mut read = |at: u64, ticks: Option<u64>| {
            let mut process = facts(7, 50, 0);
            process.descendants = Some(below(ticks));
            let (rows, next) = rows(clock, vec![process], at * SECOND, &times, LONG);
            times = next;
            rows[0].descendants.unwrap()
        };
        assert_eq!(read(1, Some(100)).cpu_percent, None);
        assert_eq!(read(2, None).cpu_percent, None);
        assert_eq!(read(3, Some(300)).cpu_percent, Some(100.0), "since 1 s");
        assert_eq!(read(4, Some(200)).cpu_percent, None, "one left the tree");
        let last = read(5, Some(250));
        assert_eq!(last.cpu_percent, Some(50.0));
        assert_eq!((last.processes, last.rss_bytes), (2, None));
    }

    #[test]
    fn a_list_joins_only_the_process_that_ran_when_it_was_read() {
        let mut host = host();
        let read = |host: &Host, start_ticks: u64, ticks_per_second| {
            let clock = Clock {
                host,
                ticks_per_second,
            };
            let times = CpuTimes::default();
            let (rows, _) = rows(clock, vec![facts(7, start_ticks, 0)], SECOND, &times, LONG);
            let lists = lists(
                "gpu:GPU-a",
                SECOND,
                vec![uses(7, Some(5)), uses(99, Some(3))],
            );
            table(clock, rows, SECOND, &lists)
        };
        let joined = read(&host, 100, Some(100));
        assert_eq!(joined.rows[0].gpus[0].memory_bytes, Some(5));
        assert_eq!(joined.read_ns, SECOND);
        // PID 99 has no row: its memory still belongs to the whole.
        assert_eq!(joined.gpu_listed_bytes, [("gpu:GPU-a".into(), 8)]);
        let reused = read(&host, 101, Some(100));
        assert_eq!(reused.rows[0].gpus, []);
        assert_eq!(read(&host, 100, None).rows[0].gpus, []);
        host.is_replay = true;
        let replayed = read(&host, 1_000_000, Some(100));
        assert_eq!(replayed.rows[0].gpus.len(), 1, "another host's clock");
    }

    #[test]
    fn processes_on_a_gpu_come_first_and_are_never_cut_for_others() {
        let host = host();
        let clock = Clock {
            host: &host,
            ticks_per_second: Some(100),
        };
        let all = 1..=i64::try_from(MAX_ROWS).unwrap() + 10;
        let read = |ticks: u64, at_ns: u64, times: &CpuTimes| {
            let facts = all
                .clone()
                .map(|pid| facts(pid, 1, if pid == 3 { ticks } else { 0 }));
            rows(clock, facts.collect(), at_ns, times, LONG)
        };
        let (_, times) = read(0, SECOND, &CpuTimes::default());
        let (rows, _) = read(90, 2 * SECOND, &times);
        let lists = lists("gpu:GPU-a", SECOND, vec![uses(1, None), uses(2, Some(0))]);
        let table = table(clock, rows, SECOND, &lists);
        assert!(table.truncated && !table.gpu_links_truncated);
        assert!(!table.gpu_rows_incomplete());
        assert_eq!(table.rows.len(), MAX_ROWS);
        let first: Vec<i32> = table.rows[..4]
            .iter()
            .map(|row| row.key.pid.get())
            .collect();
        assert_eq!(first, [2, 1, 3, 266], "on a GPU, then busy, then large");
        assert_eq!(table.gpu_listed_bytes, [("gpu:GPU-a".into(), 0)]);
    }
}
