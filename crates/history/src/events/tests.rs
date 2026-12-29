use std::sync::{Mutex, PoisonError};

use dgxtop_core::event::Logged;
use dgxtop_core::event::clues::{Clue, Part, suspects, verdict};
use dgxtop_core::event::figures::{Column, Kept, full_name};
use dgxtop_core::event::log::LogChanges;
use dgxtop_core::event::system::{DriveCounters, LineOf, StoredEvents, SystemLine, SystemLines};

use super::*;

const S: i64 = 1_000;

/// What the fakes know, shared with the test.
#[derive(Default)]
struct Machine {
    lines: Vec<SystemLine>,
    policy: Vec<SystemLine>,
    drives: Vec<DriveCounters>,
    is_mute: bool,
    stored: StoredEvents,
    expire_before_ms: i64,
    fail_save: bool,
    fail_sample: bool,
}

type Shared = Arc<Mutex<Machine>>;

fn of(shared: &Shared) -> std::sync::MutexGuard<'_, Machine> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Fake(Shared);

impl SystemLog for Fake {
    fn power_after(&mut self, cursor: Option<&str>) -> SystemLines {
        let machine = of(&self.0);
        let from: usize = cursor.map_or(0, |value| value.parse().unwrap());
        SystemLines {
            lines: machine.policy[from..].to_vec(),
            cursor: Some(machine.policy.len().to_string()),
        }
    }

    fn after(&mut self, cursor: Option<&str>) -> Result<SystemLines, InfraError> {
        let machine = of(&self.0);
        if machine.is_mute {
            return Ok(SystemLines::default());
        }
        let from: usize = cursor.map_or(0, |cursor| cursor.parse().unwrap());
        Ok(SystemLines {
            lines: machine.lines[from..].to_vec(),
            cursor: Some(machine.lines.len().to_string()),
        })
    }

    fn end_of(&mut self, boot: &str) -> Vec<(i64, String)> {
        let lines = of(&self.0).lines.clone().into_iter();
        let lines = lines.filter(|line| line.boot == boot);
        let end = lines.map(|line| (line.at_ms + S, format!("sshd: {}", line.text)));
        end.collect()
    }

    fn drives(&mut self) -> Vec<DriveCounters> {
        of(&self.0).drives.clone()
    }

    fn crash_dump(&mut self, _from_ms: i64) -> Vec<String> {
        Vec::new()
    }
}

impl EventStore for Fake {
    fn load(&mut self) -> Result<StoredEvents, InfraError> {
        Ok(of(&self.0).stored.clone())
    }

    fn keep(&mut self, moment: &Moment, from_ms: i64) -> Result<(), InfraError> {
        let mut machine = of(&self.0);
        machine.expire_before_ms = from_ms;
        if std::mem::take(&mut machine.fail_sample) {
            return Err(InfraError::Database("sample failed".to_owned()));
        }
        let moments = &mut machine.stored.moments;
        moments.retain(|moment| moment.at_ms >= from_ms);
        moments.push(moment.clone());
        drop(machine);
        Ok(())
    }

    fn moments(&mut self, window: Window, is_full: bool) -> Result<Vec<Moment>, InfraError> {
        let mut found = of(&self.0).stored.moments.clone();
        found.retain(|it| (window.from_ms..=window.to_ms).contains(&it.at_ms));
        for moment in found.iter_mut().filter(|_| !is_full) {
            moment.everything.clear();
            moment.programs.clear();
        }
        Ok(found)
    }

    fn save(&mut self, changes: &LogChanges, progress: &Progress) -> Result<(), InfraError> {
        let mut machine = of(&self.0);
        if std::mem::take(&mut machine.fail_save) {
            return Err(InfraError::Database("save failed".to_owned()));
        }
        let stored = &mut machine.stored;
        let is_new = |number: i64| {
            changes.gone.contains(&number) || changes.put.iter().any(|it| it.number == number)
        };
        stored.events.retain(|logged| !is_new(logged.number));
        stored.events.extend(changes.put.iter().cloned());
        stored.progress = progress.clone();
        drop(machine);
        Ok(())
    }
}

fn line(at_s: i64, boot: &str, of: LineOf, text: &str) -> SystemLine {
    SystemLine {
        at_ms: at_s * S,
        boot: boot.to_owned(),
        of,
        priority: 6,
        unit: String::new(),
        text: text.to_owned(),
    }
}

fn recorder(shared: &Shared, boot: &str) -> Recorder {
    let fake = || Fake(Arc::clone(shared));
    Recorder::open(boot, Box::new(fake()), Some(Box::new(fake()))).unwrap()
}

fn moment(at_s: i64, boot: &str, watts: f64) -> Moment {
    let figure = |metric, part: &str, value| {
        let part = part.to_owned();
        let kept = Kept::Highest;
        (Column { part, metric, kept }, value)
    };
    Moment {
        at_ms: at_s * S,
        boot: boot.to_owned(),
        figures: vec![
            figure(Metric::HostPowerTotal, "machine", watts),
            figure(Metric::BoardVoltage, "+12 V", 12.1),
        ],
        ..Moment::default()
    }
}

fn drive(unsafe_stops: u64) -> DriveCounters {
    DriveCounters {
        name: "nvme0".to_owned(),
        serial: "S1".to_owned(),
        unsafe_stops,
        ..DriveCounters::default()
    }
}

fn kinds(events: &[Logged]) -> Vec<EventKind> {
    events.iter().map(|logged| logged.kind).collect()
}

/// The last limit change was still in the ring when the machine went down.
/// The journal saw it as well. Preserve the UUID and just one event even
/// if writing both the event and its cursor fails on the first attempt.
#[test]
fn a_recovered_limit_survives_a_failed_commit_and_a_second_restart() {
    use dgxtop_core::event::power::{Frame, Limit, Trace};

    let shared = Shared::default();
    let policy = |at, text| line(at, "a", LineOf::HardwareWatch, text);
    of(&shared)
        .lines
        .push(line(1, "a", LineOf::JournalStarted, "boot"));
    of(&shared).policy.push(policy(
        2,
        "CPU long/short W: [65, 80] | Card A 90 W, Card B 75 W",
    ));
    let card = |watts| Limit {
        id: "GPU-f1".to_owned(),
        name: "GPU 1 Card B · 0000:02:00.0".to_owned(),
        watts,
    };
    let mut first = recorder(&shared, "a");
    first.observe_limit(2 * S, &card(75.0));
    first.take(moment(3, "a", 20.0)).unwrap();
    drop(first);
    of(&shared).policy.extend([
        policy(
            4,
            "power limits (CPU long, CPU short, GPUs) are now [65, 80, 90] W",
        ),
        policy(50, "[gpu-passthrough] Returning 0000:02:00.0 to host"),
        policy(
            51,
            "power limits (CPU long, CPU short, GPUs) are now [65, 80, 90, 120] W",
        ),
    ]);
    of(&shared)
        .lines
        .push(line(100, "b", LineOf::JournalStarted, "boot"));
    let trace = Trace {
        boot: "a".to_owned(),
        frames: vec![Frame {
            at_ms: 51 * S,
            limits: vec![card(120.0)],
            ..Frame::default()
        }],
    };
    let mut second = recorder(&shared, "b");
    second.recover_power(vec![trace.clone()]);
    second.observe_limit(101 * S, &card(75.0));
    of(&shared).fail_save = true;
    assert!(second.take(moment(101, "b", 20.0)).is_err());
    assert_eq!(second.committed_power(), Vec::<String>::new());
    assert_eq!(of(&shared).stored.events, []);
    second.take(moment(102, "b", 20.0)).unwrap();
    assert_eq!(second.committed_power(), ["a"]);
    second.close().unwrap();
    let mut again = recorder(&shared, "b");
    again.recover_power(vec![trace]);
    again.take(moment(103, "b", 20.0)).unwrap();
    let machine = of(&shared);
    let stop = machine
        .stored
        .events
        .iter()
        .find(|it| it.kind == EventKind::SuddenStop)
        .unwrap();
    assert!(stop.event.power.is_some());
    assert_eq!(stop.event.at_ms, 51 * S);
    let mut changes = machine
        .stored
        .events
        .iter()
        .filter(|it| it.kind == EventKind::PowerLimit);
    let event = &changes.next().unwrap().event;
    assert_eq!(event.limit_change.as_ref().unwrap().id, "GPU-f1");
    assert!(event.summary.contains("75 W → 120 W (+45 W) · VM handoff"));
    assert!(changes.next().is_none());
    drop(machine);
}

#[test]
fn the_first_look_finds_how_every_earlier_boot_ended() {
    let shared = Shared::default();
    of(&shared).lines = vec![
        line(1, "a", LineOf::JournalStarted, "started"),
        line(2, "a", LineOf::JournalStopped, "the first root's"),
        line(3, "a", LineOf::JournalStarted, "started"),
        line(9, "a", LineOf::JournalStopped, "stopped"),
        line(90, "b", LineOf::JournalStarted, "started"),
        line(95, "b", LineOf::Kernel, "usb 1-2: new device"),
        line(200, "c", LineOf::JournalStarted, "started"),
    ];
    let mut recorder = recorder(&shared, "c");
    recorder.take(moment(300, "c", 50.0)).unwrap();
    let news = recorder.news().unwrap();
    assert!(news.is_ready && news.trouble.is_none());
    assert_eq!(
        kinds(&news.events),
        [EventKind::SuddenStop, EventKind::Restart]
    );
    let stop = &news.events[0].event;
    assert_eq!(stop.at_ms, 96 * S, "the last line of anybody");
    assert_eq!(stop.summary, "no shutdown, back after 104 s");
    assert_eq!(stop.lines.last().unwrap(), "sshd: usb 1-2: new device");
    assert!(stop.record.is_none());
    assert_eq!(recorder.news(), None, "nothing new");

    // The next start goes on where this one was.
    drop(recorder);
    let mut again = self::recorder(&shared, "c");
    again.take(moment(400, "c", 50.0)).unwrap();
    assert_eq!(again.news().unwrap().events.len(), 2);
}

#[test]
fn a_sudden_stop_gets_the_minutes_before_it_and_what_the_drives_count() {
    let shared = Shared::default();
    of(&shared).lines = vec![line(1, "a", LineOf::JournalStarted, "started")];
    of(&shared).drives = vec![drive(84)];
    let mut before = recorder(&shared, "a");
    for at_s in (0..=4_000).step_by(10) {
        let watts = if at_s > 3_980 { 480.0 } else { 200.0 };
        before.take(moment(at_s, "a", watts)).unwrap();
    }
    // The power goes: nothing is closed.
    drop(before);
    of(&shared).drives = vec![drive(85)];
    of(&shared)
        .lines
        .push(line(4_050, "b", LineOf::JournalStarted, "started"));
    let mut after = recorder(&shared, "b");
    after.take(moment(4_060, "b", 40.0)).unwrap();
    let news = after.news().unwrap();
    assert_eq!(kinds(&news.events), [EventKind::SuddenStop]);
    let stop = &news.events[0].event;
    assert_eq!(
        stop.at_ms,
        4_000 * S,
        "the black box saw more than the journal"
    );
    let record = stop.record.as_ref().unwrap();
    assert_eq!(record.rows.len(), 31, "five minutes, none of the next boot");
    assert_eq!(suspects(&stop.clues)[0].0, Part::PowerSupply);
    let seen: Vec<_> = stop.clues.iter().map(|clue| clue.seen.as_str()).collect();
    assert!(
        seen.iter().any(|it| it.contains("count a power loss")),
        "{seen:?}"
    );
    assert!(seen.iter().any(|it| it.contains("(200 W)")), "{seen:?}");
}

#[test]
fn without_the_journal_the_black_box_alone_shows_a_stop() {
    let shared = Shared::default();
    of(&shared).is_mute = true;
    let mut before = recorder(&shared, "4b-1c");
    before.take(moment(10, "4b-1c", 200.0)).unwrap();
    assert!(before.news().unwrap().trouble.is_some());
    drop(before);
    let mut after = recorder(&shared, "77");
    after.take(moment(60, "77", 40.0)).unwrap();
    after.take(moment(70, "77", 40.0)).unwrap();
    assert_eq!(
        kinds(&after.news().unwrap().events),
        [EventKind::SuddenStop]
    );

    // One that was closed before the machine went down saw nothing.
    after.close().unwrap();
    let mut last = recorder(&shared, "99");
    last.take(moment(120, "99", 40.0)).unwrap();
    assert_eq!(last.news().unwrap().events.len(), 1);
}

#[test]
fn a_report_of_the_kernel_stays_together() {
    let shared = Shared::default();
    of(&shared).lines = vec![
        line(
            1,
            "a",
            LineOf::Kernel,
            "python3 invoked oom-killer: gfp_mask=0x1",
        ),
        line(1, "a", LineOf::Kernel, "[  42]  1000  42 9000000 python3"),
        line(
            2,
            "a",
            LineOf::Kernel,
            "Out of memory: Killed process 42 (python3)",
        ),
        line(3, "a", LineOf::Kernel, "oom_reaper: reaped process 42"),
        line(60, "a", LineOf::Kernel, "usb 1-2: new device"),
    ];
    let mut recorder = recorder(&shared, "a");
    recorder.take(moment(61, "a", 50.0)).unwrap();
    let news = recorder.news().unwrap();
    assert_eq!(kinds(&news.events), [EventKind::OutOfMemory]);
    let event = &news.events[0].event;
    assert_eq!(event.subject, "python3");
    assert_eq!(event.lines.len(), 4);
    assert!(event.lines[1].contains("9000000"), "who held it");
}

#[test]
fn a_voltage_that_is_off_and_a_gpu_that_is_held_back_are_seen_at_once() {
    let shared = Shared::default();
    let mut recorder = recorder(&shared, "a");
    let mut moment = moment(10, "a", 300.0);
    moment.figures[1].1 = 11.2;
    let reasons = Column {
        part: "GPU 0".to_owned(),
        metric: Metric::GpuThrottleReasons,
        kept: Kept::Last,
    };
    moment.figures.push((reasons, 128.0));
    recorder.take(moment).unwrap();
    let news = recorder.news().unwrap();
    assert_eq!(
        kinds(&news.events),
        [EventKind::GpuHeldBack, EventKind::VoltageOff]
    );
    assert_eq!(news.events[1].event.summary, "+12 V is at 11.20 V");
    assert!(news.events[1].event.record.is_some());
}

#[test]
fn a_drive_that_cannot_read_its_data_is_told_once() {
    let shared = Shared::default();
    of(&shared).lines = vec![line(1, "a", LineOf::JournalStarted, "started")];
    of(&shared).drives = vec![drive(1)];
    let mut recorder = recorder(&shared, "a");
    recorder.take(moment(10, "a", 50.0)).unwrap();
    of(&shared).drives[0].media_errors = 3;
    recorder.take(moment(4_000, "a", 50.0)).unwrap();
    recorder.take(moment(8_000, "a", 50.0)).unwrap();
    let news = recorder.news().unwrap();
    assert_eq!(kinds(&news.events), [EventKind::DriveError]);
    assert_eq!(news.events[0].event.times, 1);
}

#[test]
fn even_days_later_expiry_waits_for_the_stop_and_cursor_to_commit() {
    let shared = Shared::default();
    of(&shared)
        .lines
        .push(line(1, "a", LineOf::JournalStarted, "started"));
    recorder(&shared, "a").take(moment(10, "a", 420.0)).unwrap();
    let back = 3 * DAY_MS / S;
    of(&shared)
        .lines
        .push(line(back, "b", LineOf::JournalStarted, "started"));
    of(&shared).fail_save = true;
    let mut after = recorder(&shared, "b");
    assert!(after.take(moment(back, "b", 40.0)).is_err());
    assert_eq!(of(&shared).expire_before_ms, i64::MIN);
    assert_eq!(of(&shared).stored.progress.cursor.as_deref(), Some("1"));
    assert_eq!(of(&shared).stored.events, []);
    assert!(after.news().unwrap().trouble.is_some());
    after.take(moment(back + 2, "b", 40.0)).unwrap();
    assert_eq!(of(&shared).expire_before_ms, i64::MIN);
    assert_eq!(of(&shared).stored.moments[0].at_ms, 10 * S);
    assert_eq!(of(&shared).stored.progress.cursor.as_deref(), Some("2"));
    assert_eq!(kinds(&of(&shared).stored.events), [EventKind::SuddenStop]);
    assert_eq!(of(&shared).stored.events[0].event.at_ms, 10 * S);
    assert!(after.news().unwrap().trouble.is_none());
    after.take(moment(back + 4, "b", 40.0)).unwrap();
    assert_eq!(of(&shared).expire_before_ms, back * S - DAY_MS);
}

#[test]
fn failed_sample_and_live_alarm_are_retried_with_the_latest_repeat() {
    let shared = Shared::default();
    of(&shared)
        .lines
        .push(line(1, "a", LineOf::JournalStarted, "started"));
    of(&shared).fail_sample = true;
    of(&shared).fail_save = true;
    let mut recorder = recorder(&shared, "a");
    let mut first = moment(10, "a", 300.0);
    first.figures[1].1 = 11.2;
    assert!(recorder.take(first.clone()).is_err());
    first.at_ms += 2 * S;
    recorder.take(first).unwrap();
    let machine = of(&shared);
    assert_eq!(machine.stored.moments.len(), 2);
    assert_eq!(kinds(&machine.stored.events), [EventKind::VoltageOff]);
    let event = &machine.stored.events[0].event;
    assert_eq!(
        (event.at_ms, event.last_ms, event.times),
        (10 * S, 12 * S, 2)
    );
    drop(machine);
}

#[test]
fn when_only_this_boot_has_a_journal_the_previous_reading_still_reveals_a_stop() {
    let shared = Shared::default();
    of(&shared).is_mute = true;
    recorder(&shared, "a").take(moment(10, "a", 300.0)).unwrap();
    // Quitting before the first beat cannot mark the previous boot closed.
    recorder(&shared, "b").close().unwrap();
    of(&shared).is_mute = false;
    of(&shared)
        .lines
        .push(line(90, "b", LineOf::JournalStarted, "started"));
    let mut after = recorder(&shared, "b");
    after.take(moment(100, "b", 60.0)).unwrap();
    assert_eq!(kinds(&of(&shared).stored.events), [EventKind::SuddenStop]);
    assert_eq!(of(&shared).stored.events[0].event.at_ms, 10 * S);
}

#[test]
fn the_journal_can_confirm_a_stop_or_correct_it_after_another_restart() {
    for closed in [false, true] {
        let shared = Shared::default();
        of(&shared)
            .lines
            .push(line(1, "a", LineOf::JournalStarted, "started"));
        recorder(&shared, "a").take(moment(10, "a", 300.0)).unwrap();
        of(&shared).is_mute = true;
        recorder(&shared, "b").take(moment(90, "b", 60.0)).unwrap();
        let number = of(&shared).stored.events[0].number;
        assert_eq!(of(&shared).stored.progress.cursor.as_deref(), Some("1"));
        assert_eq!(of(&shared).stored.progress.provisional_stops["a"], number);
        if closed {
            of(&shared)
                .lines
                .push(line(8, "a", LineOf::JournalStopped, "stopped"));
        }
        of(&shared).is_mute = false;
        of(&shared)
            .lines
            .push(line(80, "b", LineOf::JournalStarted, "started"));
        recorder(&shared, "b").take(moment(110, "b", 40.0)).unwrap();
        let machine = of(&shared);
        assert!(machine.stored.progress.provisional_stops.is_empty());
        let events = &machine.stored.events;
        if closed {
            assert_eq!(kinds(events), [EventKind::Restart]);
        } else {
            assert_eq!(kinds(events), [EventKind::SuddenStop]);
            assert_eq!(events[0].number, number);
            assert!(events[0].event.record.is_some());
            assert_ne!(events[0].event.lines, [] as [String; 0]);
        }
        drop(machine);
    }
}

/// One restart, and the journal has a line of the old boot among the first
/// ones of the new boot, as it has after a power loss.
#[test]
fn one_restart_is_one_stop_though_the_journal_mixes_its_lines() {
    let shared = Shared::default();
    of(&shared).lines = vec![
        line(1, "a", LineOf::JournalStarted, "started"),
        line(50, "a", LineOf::Kernel, "usb 1-2: new device"),
        line(100, "b", LineOf::JournalStarted, "started"),
        line(51, "a", LineOf::Kernel, "usb 1-3: new device"),
        line(101, "b", LineOf::Kernel, "usb 1-2: new device"),
    ];
    let mut first = recorder(&shared, "b");
    first.take(moment(110, "b", 50.0)).unwrap();
    assert_eq!(
        kinds(&first.news().unwrap().events),
        [EventKind::SuddenStop]
    );
    // A late last line can also show that it was shut down as it should.
    of(&shared)
        .lines
        .push(line(52, "a", LineOf::JournalStopped, "stopped"));
    first.take(moment(120, "b", 50.0)).unwrap();
    let news = first.news().unwrap();
    assert_eq!(kinds(&news.events), [EventKind::Restart]);
    assert_eq!(news.events[0].event.last_ms, 100 * S);
}

const FAILED: &str = "NVRM: GPU1 nvAssertFailedNoLog: Assertion failed: NV_OK == status @ gpu_";
const GIB: f64 = 1_073_741_824.0;

/// A GPU of 16 GiB that holds `used` GiB.
fn holding(at_s: i64, used: f64) -> Moment {
    let mut moment = moment(at_s, "a", 200.0);
    let memory = Column {
        part: "GPU 0".to_owned(),
        metric: Metric::GpuMemoryFbUsed,
        kept: Kept::Highest,
    };
    moment.figures.push((memory, used * GIB));
    let total = full_name("GPU 0", Metric::GpuMemoryFbTotal.id(), "gpu");
    moment.everything.insert(total, 16.0 * GIB);
    moment.programs = vec![format!("blender 77 · CPU 99 % · GPU 0 20 % {used:.1} GiB")];
    moment
}

/// What the kernel writes when a program does not come back from NVIDIA's
/// driver and others wait for it.
fn standstill(from_s: i64) -> Vec<SystemLine> {
    let kernel = |at_s: i64, text: &str| line(from_s + at_s, "a", LineOf::Kernel, text);
    let mut lines = vec![kernel(
        0,
        "watchdog: BUG: soft lockup - CPU#15 stuck for 26s! [blender:77]",
    )];
    lines.extend(
        [
            "RIP: 0010:btreeUnlink+0x1df/0x360 [nvidia]",
            "RAX: ffff88db5c5ebe50 RBX: ffff88cde90b6198",
            " intermapDelDmaMapping+0xb3/0x160 [nvidia]",
        ]
        .map(|text| kernel(0, text)),
    );
    for at_s in [28, 56, 84] {
        let text = format!("watchdog: BUG: soft lockup - CPU#15 stuck for {at_s}s! [blender:77]");
        lines.push(kernel(at_s, &text));
    }
    for (task, at_s) in [("chrome:9", 120), ("nvidia-smi:8", 121), ("chrome:7", 240)] {
        let text = format!("INFO: task {task} blocked for more than 120 seconds.");
        lines.push(kernel(at_s, &text));
        let mut echo = kernel(
            at_s,
            "\"echo 0 > /proc/sys/kernel/hung_task\" disables this",
        );
        echo.priority = 3;
        lines.push(echo);
    }
    lines
}

/// The whole way of a trouble nobody knew before: the driver's first errors,
/// the standstill, and the restart that ends it.
#[test]
fn a_driver_that_hangs_is_one_event_that_says_where_who_and_what_came_before() {
    let shared = Shared::default();
    let loading = "NVRM: loading NVIDIA UNIX Open Kernel Module for x86_64  620.85.02  Release";
    of(&shared).lines = vec![
        line(1, "a", LineOf::JournalStarted, "started"),
        line(2, "a", LineOf::Kernel, "Linux version 6.12.122 (gcc)"),
        line(3, "a", LineOf::Kernel, loading),
    ];
    of(&shared).drives = vec![drive(1)];
    let mut before = recorder(&shared, "a");
    let failed = |at_s, place: &str| line(at_s, "a", LineOf::Kernel, &format!("{FAILED}{place}"));
    for at_s in (10..=1_000).step_by(10) {
        // Full only when the driver reports errors, and at the end.
        let is_full = at_s == 400 || at_s == 700 || at_s > 980;
        if at_s == 400 || at_s == 700 {
            let mut machine = of(&shared);
            machine.lines.push(failed(at_s, "a.c:1"));
            machine.lines.push(failed(at_s, "a.c:2"));
            machine.lines.push(failed(at_s, "other.c:3"));
        }
        let used = if is_full { 15.7 } else { 9.0 };
        before.take(holding(at_s, used)).unwrap();
    }
    of(&shared).lines.extend(standstill(1_005));
    before.take(holding(1_250, 15.7)).unwrap();
    let news = before.news().unwrap();
    assert_eq!(
        kinds(&news.events),
        [EventKind::Lockup, EventKind::DriverError]
    );
    let errors = &news.events[1].event;
    assert_eq!((errors.times, errors.lines.len()), (2, 2), "{errors:?}");
    assert_eq!(errors.gpu_memory_full.unwrap().times, 2);
    assert_eq!(errors.versions.driver().unwrap(), "620.85.02 (open)");

    let stuck = &news.events[0].event;
    assert_eq!((stuck.at_ms, stuck.times), (1_005 * S, 7));
    assert_eq!(stuck.subject, "nvidia");
    assert_eq!(
        stuck.summary,
        "blender is stuck in NVIDIA's driver (btreeUnlink) · 84 s · 2 programs wait"
    );
    assert_eq!(stuck.lines.len(), 5, "what is told again adds nothing");
    let record = stuck.record.as_ref().unwrap();
    assert_eq!(record.rows.last().unwrap().0, 1_000 * S, "its beginning");
    let seen: Vec<_> = stuck.clues.iter().map(|clue| clue.seen.as_str()).collect();
    for part in ["98 % full", "errors twice, the first 10 min before"] {
        assert!(seen.iter().any(|it| it.contains(part)), "{part}: {seen:?}");
    }

    // The machine is switched off by its button, which its drives count.
    drop(before);
    of(&shared).drives = vec![drive(2)];
    of(&shared)
        .lines
        .push(line(1_300, "b", LineOf::JournalStarted, "started"));
    let mut after = recorder(&shared, "b");
    after.take(moment(1_310, "b", 40.0)).unwrap();
    let news = after.news().unwrap();
    let stop = &news.events[0].event;
    assert_eq!(
        stop.summary,
        "restarted after a standstill, back after 50 s"
    );
    assert_eq!(
        verdict(&stop.clues).unwrap(),
        "software",
        "{:?}",
        stop.clues
    );
}

#[test]
fn a_driver_that_keeps_a_question_hangs_before_the_kernel_says_so() {
    let shared = Shared::default();
    of(&shared).lines = vec![line(1, "a", LineOf::JournalStarted, "started")];
    let mut recorder = recorder(&shared, "a");
    recorder.take(moment(10, "a", 50.0)).unwrap();
    for at_s in [40, 50] {
        let mut silent = moment(at_s, "a", 50.0);
        silent.silent_since_ms = Some(30 * S);
        recorder.take(silent).unwrap();
    }
    let news = recorder.news().unwrap();
    assert_eq!(kinds(&news.events), [EventKind::Lockup]);
    let event = &news.events[0].event;
    assert_eq!(event.at_ms, 30 * S);
    assert_eq!(event.summary, "NVIDIA's driver does not answer · 20 s");
    of(&shared).lines.extend(standstill(55));
    recorder.take(moment(300, "a", 50.0)).unwrap();
    let news = recorder.news().unwrap();
    assert_eq!(kinds(&news.events), [EventKind::Lockup], "the same one");
    assert!(news.events[0].event.summary.starts_with("blender is stuck"));
}

/// What was stored by a dgxtop that understood less is told again from the
/// journal; what the journal does not have stays.
#[test]
fn a_journal_that_is_understood_better_is_read_again() {
    let shared = Shared::default();
    let stored = |number, kind, at_s: i64, line: &str| {
        let mut event = Event::new(at_s * S, "x", format!("of {at_s}"));
        event.last_ms = event.at_ms + 40 * S;
        if !line.is_empty() {
            event.add_line(line);
        }
        Logged {
            number,
            kind,
            event,
        }
    };
    let power_went = "the drives count a power loss without warning: the power did go away";
    let mut stop = stored(8, EventKind::SuddenStop, 300, "its last line");
    stop.event.clues = vec![Clue {
        seen: power_went.to_owned(),
        weighs: vec![],
    }];
    of(&shared).stored.events = vec![
        stored(3, EventKind::SuddenStop, 20, "of a journal that is gone"),
        stored(4, EventKind::VoltageOff, 150, ""),
        stored(5, EventKind::KernelMessage, 200, "detail of a standstill"),
        stop,
        stored(9, EventKind::SuddenStop, 301, "the same stop again"),
    ];
    of(&shared).stored.progress.cursor = Some("9".to_owned());
    of(&shared).lines = vec![line(100, "a", LineOf::JournalStarted, "started")];
    of(&shared).lines.extend(standstill(200));
    of(&shared)
        .lines
        .push(line(700, "b", LineOf::JournalStarted, "started"));
    // Nothing is given up for a journal that cannot be read now.
    of(&shared).is_mute = true;
    let mut recorder = recorder(&shared, "b");
    recorder.take(moment(710, "b", 50.0)).unwrap();
    assert_eq!(recorder.news().unwrap().events.len(), 5);
    of(&shared).is_mute = false;
    of(&shared).fail_save = true;
    assert!(recorder.take(moment(720, "b", 50.0)).is_err());
    assert_eq!(of(&shared).stored.events.len(), 5, "all or nothing");
    recorder.take(moment(730, "b", 50.0)).unwrap();
    let mut events = of(&shared).stored.events.clone();
    events.sort_by_key(|logged| logged.event.at_ms);
    assert_eq!(
        kinds(&events),
        [
            EventKind::SuddenStop,
            EventKind::VoltageOff,
            EventKind::Lockup,
            EventKind::SuddenStop
        ]
    );
    let numbers: Vec<i64> = events.iter().map(|logged| logged.number).collect();
    assert_eq!(numbers, [3, 4, 10, 11]);
    assert_eq!(of(&shared).stored.progress.rules, RULES);
}
