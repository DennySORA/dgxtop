use dgxtop_core::event::Event;
use dgxtop_core::event::figures::{Column, Kept};
use dgxtop_core::metric::Metric;
use dgxtop_core::ports::NullLogger;

use super::*;
use crate::scratch::Scratch;

fn moment(at_ms: i64) -> Moment {
    let column = Column {
        part: "+12 V".to_owned(),
        metric: Metric::BoardVoltage,
        kept: Kept::Lowest,
    };
    Moment {
        at_ms,
        boot: "b".to_owned(),
        figures: vec![(column, 12.1)],
        ..Moment::default()
    }
}

#[test]
fn what_was_kept_is_there_after_a_sudden_end() {
    let folder = Scratch::new();
    let path = folder.path("events.sqlite3");
    assert!(EventFile::look(&path).unwrap().is_none());
    let mut file = EventFile::new(path.clone(), Arc::new(NullLogger));
    assert_eq!(file.load().unwrap().events, []);
    let logged = |number, kind| Logged {
        number,
        kind,
        event: Event::new(number + 100_000_000, "sdb", "no answer"),
    };
    let progress = Progress {
        cursor: Some("s=1".to_owned()),
        ..Progress::default()
    };
    let changes = LogChanges {
        put: vec![
            logged(1, EventKind::DriveError),
            logged(2, EventKind::SuddenStop),
        ],
        gone: Vec::new(),
    };
    file.save(&changes, &progress).unwrap();
    let gone = LogChanges {
        put: Vec::new(),
        gone: vec![1],
    };
    file.save(&gone, &progress).unwrap();
    for at_ms in [10, 20, 30] {
        file.keep(&moment(at_ms), 15).unwrap();
    }
    // The writer still has it open, as when the machine stops.
    let stored = EventFile::look(&path).unwrap().unwrap();
    assert_eq!(stored.events, [logged(2, EventKind::SuddenStop)]);
    assert_eq!(stored.progress, progress);
    assert_eq!(stored.moments, [moment(20), moment(30)]);
}

/// What led up to an older event is looked up in the same file (D-181), its
/// programs only where they are asked for.
#[test]
fn the_moments_of_a_window_are_found_again() {
    let folder = Scratch::new();
    let mut file = EventFile::new(folder.path("events.sqlite3"), Arc::new(NullLogger));
    file.load().unwrap();
    let full = |at_ms| Moment {
        programs: vec!["blender 42 · GPU 0 3.7 GiB".to_owned()],
        ..moment(at_ms)
    };
    for at_ms in [10, 20, 30] {
        file.keep(&full(at_ms), 0).unwrap();
    }
    let window = Window {
        from_ms: 10,
        to_ms: 20,
    };
    assert_eq!(file.moments(window, true).unwrap(), [full(10), full(20)]);
    let without = [moment(10), moment(20)];
    assert_eq!(file.moments(window, false).unwrap(), without);
}

fn all(path: &Path) -> Vec<Moment> {
    let mut found = Vec::new();
    let window = Window {
        from_ms: i64::MIN,
        to_ms: i64::MAX,
    };
    EventFile::visit(path, window, |sample| {
        found.push(sample);
        true
    })
    .unwrap();
    found
}

#[test]
fn prior_rows_are_kept_in_place_and_their_incidents_protect_new_samples() {
    let folder = Scratch::new();
    let path = folder.path("events.sqlite3");
    let old = Format {
        tables: include_str!("schema.sql"),
        tables_version: 1,
        version: 1,
        upgrade: None,
        archive_catalog: None,
    };
    let mut database = Database::new(path.clone(), old, Arc::new(NullLogger));
    let event = Event::new(10, "sdb", "disk error");
    database
        .transaction("old rows", |tx| {
            tx.execute(
                "INSERT INTO events VALUES(1,'drive_error',?1)",
                [packed(&event).unwrap()],
            )?;
            tx.execute(
                "INSERT INTO moments VALUES(10,?1)",
                [packed(&moment(10)).unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
    drop(database);
    assert_eq!(all(&path), [moment(10)]);
    let mut file = EventFile::new(path.clone(), Arc::new(NullLogger));
    let stored = file.load().unwrap();
    assert_eq!(stored.events[0].event, event);
    assert_eq!(stored.moments, [moment(10)]);
    let mut sample = moment(11);
    sample
        .everything
        .insert("test".to_owned(), f64::MIN_POSITIVE);
    sample.programs.push("active program".to_owned());
    file.keep(&sample, i64::MIN).unwrap();
    file.keep(&moment(100_000_000), 99_000_000).unwrap();
    assert_eq!(all(&path), [moment(10), sample, moment(100_000_000)]);
    assert_eq!(
        EventFile::look(&path).unwrap().unwrap().moments,
        [moment(100_000_000)]
    );
    assert_eq!(EventFile::find(&path, 1).unwrap().unwrap().event, event);
    assert_eq!(
        folder.names().len(),
        3,
        "database, WAL and shared memory only"
    );
}

#[test]
fn overlapping_windows_share_samples_across_a_long_outage_and_release_them_individually() {
    use dgxtop_core::event::timeline::{DAY_MS, INCIDENT_MS};

    let folder = Scratch::new();
    let path = folder.path("events.sqlite3");
    let stop = DAY_MS;
    let back = stop + 2 * DAY_MS;
    let from = stop - INCIDENT_MS;
    let to = back + INCIDENT_MS;
    let open = || EventFile::new(path.clone(), Arc::new(NullLogger));
    let mut file = open();
    for at_ms in [from - 1, from, stop] {
        file.keep(&moment(at_ms), i64::MIN).unwrap();
    }
    drop(file);
    let mut file = open();
    file.keep(&moment(back), i64::MIN).unwrap();
    // A second outage after the first new reading but before the journal.
    drop(file);
    let mut file = open();
    assert_eq!(file.load().unwrap().moments.len(), 4);
    let mut event = Event::new(stop, "machine", "stopped");
    event.last_ms = back;
    let changes = LogChanges {
        put: vec![
            Logged {
                number: 1,
                kind: EventKind::SuddenStop,
                event,
            },
            Logged {
                number: 2,
                kind: EventKind::DriveError,
                event: Event::new(back + 1, "sdb", "error"),
            },
        ],
        gone: vec![],
    };
    let progress = Progress::default();
    file.save(&changes, &progress).unwrap();
    for at_ms in [to, to + 1, to + 2] {
        file.keep(&moment(at_ms), at_ms - DAY_MS).unwrap();
    }
    drop(file);
    let mut file = open();
    let later = to + 2 * DAY_MS;
    let times = || {
        all(&path)
            .into_iter()
            .map(|sample| sample.at_ms)
            .collect::<Vec<_>>()
    };
    file.keep(&moment(later), later - DAY_MS).unwrap();
    assert_eq!(times(), [from, stop, back, to, to + 1, later]);
    file.save(
        &LogChanges {
            put: vec![],
            gone: vec![1],
        },
        &progress,
    )
    .unwrap();
    file.keep(&moment(later + 1), later - DAY_MS).unwrap();
    assert_eq!(times(), [back, to, to + 1, later, later + 1]);
    file.save(
        &LogChanges {
            put: vec![],
            gone: vec![2],
        },
        &progress,
    )
    .unwrap();
    file.keep(&moment(later + 2), later - DAY_MS).unwrap();
    assert_eq!(times(), [later, later + 1, later + 2]);
}

#[test]
fn a_damaged_payload_does_not_discard_the_next_readings() {
    let folder = Scratch::new();
    let path = folder.path("events.sqlite3");
    let mut file = EventFile::new(path.clone(), Arc::new(NullLogger));
    file.keep(&moment(1), i64::MIN).unwrap();
    file.keep(&moment(2), i64::MIN).unwrap();
    file.database
        .transaction("damage one row", |tx| {
            tx.execute("UPDATE moments SET details = X'ABCD' WHERE at_ms = 1", [])
        })
        .unwrap();
    drop(file);
    let mut file = EventFile::new(path.clone(), Arc::new(NullLogger));
    assert_eq!(file.load().unwrap().moments, [moment(2)]);
    file.keep(&moment(3), i64::MIN).unwrap();
    assert_eq!(file.load().unwrap().moments, [moment(2), moment(3)]);
    let window = Window {
        from_ms: 1,
        to_ms: 3,
    };
    assert!(EventFile::visit(&path, window, |_| true).is_err());
}
