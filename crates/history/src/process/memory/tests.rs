//! What each GPU process held, from the tables to the parts of a chart.

use dgxtop_core::testing::{gpu_process, process_table, test_process_key};

use super::tracking::preferred_color;
use super::*;

const SECOND: u64 = NANOS_PER_SECOND;
const GIB: u64 = 1 << 30;
const GPU_A: &str = "gpu:GPU-aaaa";
const GPU_B: &str = "gpu:GPU-bbbb";

fn key(pid: i64) -> ProcessKey {
    test_process_key(pid)
}

fn row(pid: i64, name: &str, held: &[(&str, u64)]) -> ProcessRow {
    let held: Vec<(&str, Option<u64>)> =
        held.iter().map(|(gpu, held)| (*gpu, Some(*held))).collect();
    gpu_process(pid, name, &held)
}

/// `second` on a boot clock that started at UTC 0, so the tests' times are
/// both.
fn utc(second: u64) -> i64 {
    i64::try_from(second * SECOND).unwrap()
}

fn now(second: u64) -> Now {
    Now {
        boot_ns: second * SECOND,
        utc_ns: utc(second),
    }
}

/// Tables read every `period_s` seconds.
struct Rig {
    record: MemoryRecord,
    period_s: u64,
}

impl Rig {
    fn new(period_s: u64) -> Self {
        Self {
            record: MemoryRecord::new(0),
            period_s,
        }
    }

    fn list(&mut self, second: u64, rows: Vec<ProcessRow>) {
        self.list_all(second, rows, Vec::new());
    }

    /// The table of `second`, whose GPUs' lists hold `listed` in all.
    fn list_all(&mut self, second: u64, rows: Vec<ProcessRow>, listed: Vec<(EntityId, u64)>) {
        let mut table = process_table(second * SECOND, rows);
        table.gpu_listed_bytes = listed;
        let stale = second + 3 * self.period_s;
        self.record.record(&table, stale * SECOND, now(second));
    }

    /// How many seconds `pid` was recorded on `gpu` by `second`, and what
    /// it held then on average (GiB).
    fn held(&self, pid: i64, gpu: &str, second: u64) -> (u64, f64) {
        let Some(series) = self
            .record
            .held
            .get(&key(pid))
            .and_then(|held| held.on.get(&gpu.into()))
        else {
            return (0, 0.0);
        };
        let bars = series.window(Tier::OneDay, (0, Tier::OneDay.step_i64()), utc(second));
        let bar = bars[0];
        (bar.covered_ns / SECOND, gib(bar.mean().unwrap()))
    }

    /// The parts of a chart of `gpus` in the minutes from `from` until `to`,
    /// drawn at the end of the last one: color, means in GiB.
    fn parts(&self, gpus: &[&str], (from, to): (u64, u64)) -> Vec<(u8, Vec<Option<f64>>)> {
        let gpus: BTreeSet<EntityId> = gpus.iter().map(|gpu| (*gpu).into()).collect();
        let window = (utc(from * 60), utc(to * 60));
        self.record
            .parts(&gpus, Tier::OneMinute, window, now(to * 60))
            .into_iter()
            .map(|part| {
                let means = part.means.iter().map(|mean| mean.map(gib));
                (part.slot, means.collect())
            })
            .collect()
    }

    fn color(&self, pid: i64) -> Option<u8> {
        self.record.tracking.color_of(&key(pid))
    }
}

fn gib(bytes: f64) -> f64 {
    bytes / GIB.to_f64_lossy()
}

fn in_color_order(mut parts: Vec<(u8, Vec<Option<f64>>)>) -> Vec<(u8, Vec<Option<f64>>)> {
    parts.sort_by_key(|(slot, _)| *slot);
    parts
}

/// What the processes without a color hold is what the table's GPU lists
/// hold in all less the tracked processes' part of the same table: nothing
/// while the tracked processes account for the whole list, however their
/// memory moved since the last table; the rest of a list whose other
/// entries no row carries; no entry for a GPU without a list.
#[test]
fn other_processes_hold_what_the_lists_hold_beyond_the_tracked() {
    let mut rig = Rig::new(1);
    assert!(rig.record.other().is_empty(), "no table yet");
    let (gpu_a, gpu_b) = (EntityId::from(GPU_A), EntityId::from(GPU_B));
    let held = |a: u64| vec![row(9, "python", &[(GPU_A, a * GIB), (GPU_B, GIB)])];
    let mut others = Vec::new();
    // It grows by 5 GiB and its list with it; then GPU A's list holds 2 GiB
    // no row carries.
    for (second, tracked, listed) in [(1, 4, 4), (2, 9, 9), (3, 9, 11)] {
        let lists = vec![(gpu_a.clone(), listed * GIB), (gpu_b.clone(), GIB)];
        rig.list_all(second, held(tracked), lists);
        others.push(rig.record.other().to_vec());
    }
    let nothing = vec![(gpu_a.clone(), 0), (gpu_b.clone(), 0)];
    let on_a = vec![(gpu_a, 2 * GIB), (gpu_b, 0)];
    assert_eq!(others, vec![nothing.clone(), nothing, on_a]);
    rig.list(4, held(9));
    assert!(rig.record.other().is_empty(), "no list was read");
}

/// A table's values hold until the next table, but never beyond three
/// sampling periods: a stalled read leaves a gap, not a stretched value.
#[test]
fn a_value_holds_until_the_next_table_and_at_most_three_periods() {
    let mut rig = Rig::new(1);
    for second in [1, 2, 10] {
        rig.list(second, vec![row(9, "python", &[(GPU_A, 4 * GIB)])]);
    }
    assert_eq!(rig.held(9, GPU_A, 10), (4, 4.0), "1 s, then 3 of 8 s");
    assert_eq!(rig.held(9, GPU_A, 11), (5, 4.0), "the newest, until now");
    let mut slower = Rig::new(5);
    for second in [1, 11] {
        slower.list(second, vec![row(9, "python", &[(GPU_A, GIB)])]);
    }
    assert_eq!(slower.held(9, GPU_A, 11), (10, 1.0));
}

/// A part is a process's share of the time lists were recorded: while it is
/// not listed it counts as 0, so the parts of all processes add up to what
/// they held together; bars without a list are unknown. In color order, and
/// an exited process keeps its place, holding nothing now.
#[test]
fn parts_count_a_time_not_listed_as_zero_and_add_up() {
    let mut rig = Rig::new(20);
    let train = || row(1, "train", &[(GPU_A, 6 * GIB)]);
    for second in [60, 80, 100, 120] {
        rig.list(second, vec![train(), row(2, "serve", &[(GPU_A, 2 * GIB)])]);
    }
    // 1 exits at 140 s, and 2 grows.
    for second in [140, 160] {
        rig.list(second, vec![row(2, "serve", &[(GPU_A, 5 * GIB)])]);
    }
    let (train, serve) = (preferred_color("train"), preferred_color("serve"));
    let expected = vec![
        (train, vec![None, Some(6.0), Some(2.0)]),
        (serve, vec![None, Some(2.0), Some(4.0)]),
    ];
    assert_eq!(rig.parts(&[GPU_A], (0, 3)), in_color_order(expected));
    let mut tracked: Vec<(u8, &str, u64)> = vec![(train, "train", 0), (serve, "serve", 5 * GIB)];
    tracked.sort_unstable();
    let listed = rig.record.tracked();
    let listed: Vec<(u8, &str, u64)> = listed
        .iter()
        .map(|process| {
            (
                process.slot,
                process.name.as_str(),
                process.bytes_on(|_| true),
            )
        })
        .collect();
    assert_eq!(listed, tracked);
}

/// Each GPU keeps its own record: a chart's parts sum the GPUs it covers. A
/// GPU a process let go counts 0 from then on and has no part in a later
/// window, and one without a known figure adds nothing.
#[test]
fn every_gpu_of_a_process_is_recorded_on_its_own() {
    let mut rig = Rig::new(20);
    for second in (60..240).step_by(20) {
        let on_both = [(GPU_A, 3 * GIB), (GPU_B, GIB)];
        let gpus = if second < 120 { 2 } else { 1 };
        let ddp = row(5, "ddp", &on_both[..gpus]);
        let render = gpu_process(6, "render", &[(GPU_A, None)]);
        rig.list(second, vec![ddp, render]);
    }
    let ddp = preferred_color("ddp");
    let part = |means: [f64; 3]| vec![(ddp, means.map(Some).to_vec())];
    assert_eq!(rig.parts(&[GPU_A], (1, 4)), part([3.0, 3.0, 3.0]));
    assert_eq!(rig.parts(&[GPU_B], (1, 4)), part([1.0, 0.0, 0.0]));
    assert_eq!(rig.parts(&[GPU_A, GPU_B], (1, 4)), part([4.0, 3.0, 3.0]));
    assert_eq!(rig.parts(&[GPU_B], (2, 4)), Vec::new());
    assert_eq!(rig.color(6), None, "it holds nothing known");
}

/// A process that appears in the middle of a bar: the bars before have it at
/// 0, and that bar holds it for the part it was listed.
#[test]
fn a_process_that_appears_mid_bar_is_zero_before() {
    let mut rig = Rig::new(5);
    for second in (60..240).step_by(5) {
        let mut rows = vec![row(1, "train", &[(GPU_A, 6 * GIB)])];
        if second >= 140 {
            rows.push(row(2, "serve", &[(GPU_A, 3 * GIB)]));
        }
        rig.list(second, rows);
    }
    let parts = in_color_order(vec![
        (preferred_color("train"), vec![Some(6.0); 3]),
        (
            preferred_color("serve"),
            vec![Some(0.0), Some(2.0), Some(3.0)],
        ),
    ]);
    assert_eq!(rig.parts(&[GPU_A], (1, 4)), parts);
}

/// Only tracked processes are recorded; one that loses its place takes its
/// record along, and a newcomer starts its own.
#[test]
fn a_process_that_loses_its_place_takes_its_record_along() {
    let mut rig = Rig::new(1);
    let small = |pid| row(pid, "small", &[(GPU_A, GIB)]);
    for second in [1, 2] {
        rig.list(second, (1..=9).map(small).collect());
    }
    assert_eq!(rig.record.tracked().len(), 8);
    assert_eq!(rig.color(9), None, "eight colors, one left over");
    // 9 grows past twice the smallest holders: it takes the place of one.
    for second in [3, 4] {
        let mut rows: Vec<ProcessRow> = (1..=8).map(small).collect();
        rows.push(row(9, "big", &[(GPU_A, 8 * GIB)]));
        rig.list(second, rows);
    }
    let gone: Vec<i64> = (1..=9).filter(|pid| rig.color(*pid).is_none()).collect();
    assert_eq!(gone.len(), 1);
    assert_eq!(rig.held(gone[0], GPU_A, 4), (0, 0.0), "its record went too");
    assert_eq!(rig.held(9, GPU_A, 4), (1, 8.0), "since it got a color");
}

/// An exited process keeps its record while new ones come (D-65), until it
/// was not listed for a day.
#[test]
fn an_exited_process_keeps_its_history_for_a_day() {
    let mut rig = Rig::new(1);
    for second in [1, 2] {
        rig.list(second, vec![row(1, "first-job", &[(GPU_A, 6 * GIB)])]);
    }
    for pid in 2..=9 {
        let second = u64::try_from(pid).unwrap() * 2;
        rig.list(second - 1, vec![row(pid, "job", &[(GPU_A, GIB)])]);
        rig.list(second, Vec::new());
    }
    assert_eq!(rig.held(1, GPU_A, 20), (2, 6.0), "until the next table");
    rig.list(2 + 86_401, Vec::new());
    assert_eq!(rig.color(1), None);
    assert_eq!(rig.held(1, GPU_A, 86_410), (0, 0.0));
    assert!(rig.color(9).is_some(), "listed within the day");
}

/// Three hours of tables every two seconds, each with another value, the
/// local clock at UTC+8:30: every bar of every size is the exact mean of
/// what was held in it.
#[test]
fn parts_are_the_exact_means_of_the_bars() {
    let shift_ns = utc(8 * 3_600 + 1_800);
    let mut record = MemoryRecord::new(shift_ns);
    let bytes = |index: u64| (1 + (index * 7) % 37) * (64 << 20);
    let (start, tables) = (100_000_u64, 3 * 1_800_u64);
    let last = start + 2 * tables;
    for index in 0..=tables {
        let at = start + 2 * index;
        let rows = vec![row(1, "train", &[(GPU_A, bytes(index))])];
        let table = process_table(at * SECOND, rows);
        record.record(&table, (at + 6) * SECOND, now(at));
    }
    let gpus = BTreeSet::from([GPU_A.into()]);
    for (tier, columns) in [
        (Tier::OneMinute, 200),
        (Tier::FiveMinutes, 40),
        (Tier::OneHour, 5),
    ] {
        let window = tier.window_ending_at(utc(last) - 1, shift_ns, columns);
        let parts = record.parts(&gpus, tier, window, now(last));
        assert_eq!(parts.len(), 1);
        for (bar, mean) in parts[0].means.iter().enumerate() {
            let from = window.0 + i64::try_from(bar).unwrap() * tier.step_i64();
            assert_eq!((from + shift_ns) % tier.step_i64(), 0, "a local boundary");
            let held = (0..tables).filter(|index| {
                let at = utc(start + 2 * index);
                (from..from + tier.step_i64()).contains(&at)
            });
            let held: Vec<f64> = held.map(|index| bytes(index).to_f64_lossy()).collect();
            let expected = held.iter().sum::<f64>() / held.len().to_f64_lossy();
            match mean {
                Some(mean) => assert!((mean - expected).abs() < 1.0, "{tier:?} bar {bar}"),
                None => assert!(held.is_empty(), "{tier:?} bar {bar}"),
            }
        }
    }
}
