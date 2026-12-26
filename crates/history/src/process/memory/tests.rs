//! What each GPU process holds, from the tables to the bars' parts.

use dgxtop_core::testing::{gpu_process, process_table, test_process_key};

use super::*;

const GIB: u64 = 1 << 30;
const GPU_A: &str = "gpu:GPU-aaaa";
const GPU_B: &str = "gpu:GPU-bbbb";

fn row(pid: i64, name: &str, held: &[(&str, u64)]) -> ProcessRow {
    let held: Vec<(&str, Option<u64>)> =
        held.iter().map(|(gpu, held)| (*gpu, Some(*held))).collect();
    gpu_process(pid, name, &held)
}

/// The table of `second`, whose GPUs' lists hold `listed` in all.
fn list(record: &mut MemoryRecord, second: u64, rows: Vec<ProcessRow>, listed: &[(&str, u64)]) {
    let mut table = process_table(second * NANOS_PER_SECOND, rows);
    let listed = listed.iter().map(|(gpu, bytes)| ((*gpu).into(), *bytes));
    table.gpu_listed_bytes = listed.collect();
    assert_eq!(
        record.is_behind(&table),
        record.listed != table.gpu_listed_bytes
    );
    record.record(&table);
    assert!(!record.is_behind(&table));
}

/// What the processes without a color hold is what the table's GPU lists
/// hold in all less the tracked processes' part of the same table: nothing
/// while the tracked processes account for the whole list, however their
/// memory moved since the last table; the rest of a list whose other
/// entries no row carries; no entry for a GPU without a list.
#[test]
fn other_processes_hold_what_the_lists_hold_beyond_the_tracked() {
    let mut record = MemoryRecord::default();
    let held = |a: u64| vec![row(9, "python", &[(GPU_A, a * GIB), (GPU_B, GIB)])];
    let mut others: Vec<Vec<u64>> = Vec::new();
    // It grows by 5 GiB and its list with it; then GPU A's list holds 2 GiB
    // no row carries.
    for (second, tracked, listed) in [(1, 4, 4), (2, 9, 9), (3, 9, 11)] {
        let lists = [(GPU_A, listed * GIB), (GPU_B, GIB)];
        list(&mut record, second, held(tracked), &lists);
        others.push(record.other().iter().map(|(_, bytes)| *bytes).collect());
    }
    assert_eq!(others, [vec![0, 0], vec![0, 0], vec![2 * GIB, 0]]);
    list(&mut record, 4, held(9), &[]);
    assert_eq!(record.other(), [], "no list was read");
}

/// In color order, and an exited process keeps its place, holding nothing
/// now, until it was not listed for a day.
#[test]
fn an_exited_process_keeps_its_color_for_a_day() {
    let mut record = MemoryRecord::default();
    let serve = |gib: u64| row(2, "serve", &[(GPU_A, gib * GIB)]);
    let render = gpu_process(6, "render", &[(GPU_A, None)]);
    let train = row(1, "train", &[(GPU_A, 6 * GIB)]);
    list(&mut record, 60, vec![train, serve(2), render], &[]);
    list(&mut record, 80, vec![serve(5)], &[]);
    let listed = |record: &MemoryRecord| -> Vec<(u8, String, u64)> {
        let tracked = record.tracked().into_iter();
        let held = |process: &TrackedProcess| process.bytes_on(|_| true);
        tracked
            .map(|process| (process.slot, process.name.clone(), held(&process)))
            .collect()
    };
    let (train, serve_color) = (preferred_color("train"), preferred_color("serve"));
    let mut expected = vec![
        (train, "train".to_owned(), 0),
        (serve_color, "serve".to_owned(), 5 * GIB),
    ];
    expected.sort_unstable();
    assert_eq!(listed(&record), expected);
    let nobody_knows = record.color_of(&test_process_key(6));
    assert_eq!(nobody_knows, None, "what it holds is not known");
    list(&mut record, 60 + 86_401, vec![serve(5)], &[]);
    assert_eq!(
        listed(&record),
        [(serve_color, "serve".to_owned(), 5 * GIB)]
    );
}

/// Eight colors; a newcomer that holds much more takes the place of one that
/// holds little.
#[test]
fn the_ones_that_hold_the_most_have_a_color() {
    let mut record = MemoryRecord::default();
    let small = |pid| row(pid, "small", &[(GPU_A, GIB)]);
    let without = |record: &MemoryRecord| {
        let color = |pid: &i64| record.color_of(&test_process_key(*pid));
        (1..=9)
            .filter(|pid| color(pid).is_none())
            .collect::<Vec<i64>>()
    };
    list(&mut record, 1, (1..=9).map(small).collect(), &[]);
    assert_eq!(without(&record), [9]);
    let mut rows: Vec<ProcessRow> = (1..=8).map(small).collect();
    rows.push(row(9, "big", &[(GPU_A, 8 * GIB)]));
    list(&mut record, 2, rows, &[]);
    assert_eq!(record.tracked().len(), 8);
    assert!(!without(&record).contains(&9));
}
