use std::sync::{Mutex, PoisonError};

use dgxtop_core::event::Logged;
use dgxtop_core::event::clues::{Part, suspects};
use dgxtop_core::event::figures::{Column, Kept};
use dgxtop_core::event::log::LogChanges;
use dgxtop_core::event::system::StoredEvents;

use super::*;

const S: i64 = 1_000;

/// What the fakes know, shared with the test.
#[derive(Default)]
struct Machine {
    lines: Vec<SystemLine>,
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
