//! What the screen lists of the events (D-182): each trouble once, however
//! often it came, and nothing that this machine says all the time. The
//! export has every event.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use super::log::without_numbers;
use super::timeline::DAY_MS;
use super::{EventClass, EventKind, EventsView, Logged};

/// For so long something is worth a look on the first page.
const FINDING_MS: i64 = 7 * DAY_MS;
/// Stands for the part of a name that is another one each time.
const ANY: &str = "*";
/// Random letters that could still be a word are fewer.
const HEX_NAME: usize = 6;
/// `tmpyGHoLL`: what programs call their temporary things.
const TEMPORARY: (&str, usize) = ("tmp", 8);

/// The same trouble, however often it came: one row of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The number of its first event: it stays while more of them come.
    pub number: i64,
    pub kind: EventKind,
    /// The place of its latest event in [`EventsView::events`].
    pub latest: usize,
    /// What it happened to: `backup-job-*-*.service`.
    pub subject: String,
    pub times: u64,
    pub first_ms: i64,
    pub last_ms: i64,
}

impl Problem {
    /// How soon it is to be looked at, 0 first; `None` for what has its page
    /// and is no trouble of the machine.
    const fn rank(&self) -> Option<u8> {
        match self.kind {
            kind if kind.is_serious() => Some(0),
            EventKind::DriverError => Some(1),
            kind if matches!(kind.class(), EventClass::Programs) => None,
            _ => Some(2),
        }
    }
}

/// What makes two events the same trouble.
type Key = (EventKind, String, String);

/// The troubles among `events`, both the latest first.
pub(super) fn problems(events: &[Logged]) -> Vec<Problem> {
    let mut places = HashMap::<Key, usize>::new();
    let mut found: Vec<(Problem, usize)> = Vec::new();
    let listed = events.iter().enumerate();
    // A restart as it should be is no trouble.
    for (latest, logged) in listed.filter(|(_, it)| it.kind != EventKind::Restart) {
        let (kind, event) = (logged.kind, &logged.event);
        let subject = pattern(&event.subject);
        let (first_ms, last_ms) = (event.at_ms, event.last_ms.max(event.at_ms));
        let times = u64::from(event.times);
        match places.entry((kind, subject.clone(), what(logged))) {
            Entry::Vacant(place) => {
                place.insert(found.len());
                let problem = Problem {
                    number: logged.number,
                    kind,
                    latest,
                    subject,
                    times,
                    first_ms,
                    last_ms,
                };
                found.push((problem, 1));
            }
            Entry::Occupied(place) => {
                if let Some((problem, separate)) = found.get_mut(*place.get()) {
                    problem.number = logged.number;
                    problem.times += times;
                    problem.first_ms = problem.first_ms.min(first_ms);
                    problem.last_ms = problem.last_ms.max(last_ms);
                    *separate += 1;
                }
            }
        }
    }
    // What nobody here knows, and what the machine lives with each time it
    // comes back, is its everyday talk.
    let is_told = |(problem, separate): &(Problem, usize)| {
        problem.kind != EventKind::KernelMessage || *separate == 1
    };
    let mut told: Vec<Problem> = found.into_iter().filter(is_told).map(|it| it.0).collect();
    told.sort_by_key(|problem| (Reverse(problem.last_ms), problem.latest));
    told
}

/// What happened, where one thing can have several troubles.
fn what(logged: &Logged) -> String {
    use EventKind::{
        DriverError, GpuFailure, GpuProgramError, HardwareError, KernelCrash, KernelMessage,
        Lockup, PowerLimit, SuddenStop,
    };
    match logged.kind {
        // Each has its own minutes before it and its own cause.
        SuddenStop | KernelCrash | Lockup | PowerLimit => logged.number.to_string(),
        DriverError | GpuFailure | GpuProgramError | HardwareError | KernelMessage => {
            without_numbers(&logged.event.summary).collect()
        }
        _ => String::new(),
    }
}

/// `backup-job-a81c0076017003-5b2e90.service` is one of
/// `backup-job-*-*.service`.
fn pattern(name: &str) -> String {
    let is_between = |it: char| matches!(it, '-' | '.' | '_' | '@');
    // Only what systemd runs has names that are made up.
    if !name.contains(['-', '@']) || name.contains(' ') {
        return name.to_owned();
    }
    let parts = name.split_inclusive(is_between).map(|part| {
        let word = part.trim_end_matches(is_between);
        let end = part.strip_prefix(word).unwrap_or_default();
        format!("{}{end}", if is_made_up(word) { ANY } else { word })
    });
    parts.collect()
}

fn is_made_up(word: &str) -> bool {
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let is_hex = word.len() >= HEX_NAME && word.bytes().all(|it| it.is_ascii_hexdigit());
    let (temporary, shortest) = TEMPORARY;
    let is_temporary = word.starts_with(temporary) && word.len() >= shortest;
    is_hex || is_temporary || (digits > 0 && digits * 2 >= word.len())
}

impl EventsView {
    /// `events`, the latest first, and what the pages list of them.
    #[must_use]
    pub fn new(events: Vec<Logged>, trouble: Option<String>, is_ready: bool) -> Self {
        Self {
            problems: problems(&events),
            comparison: super::comparison::History::of(&events),
            events,
            trouble,
            is_ready,
        }
    }

    /// The troubles on the page of `class`.
    pub fn of(&self, class: EventClass) -> impl Iterator<Item = &Problem> {
        let problems = self.problems.iter();
        problems.filter(move |problem| problem.kind.class() == class)
    }

    #[must_use]
    pub fn latest(&self, problem: &Problem) -> Option<&Logged> {
        self.events.get(problem.latest)
    }

    /// The troubles of the machine in the last days up to `now_ms`, the
    /// gravest first.
    #[must_use]
    pub fn findings(&self, now_ms: i64) -> Vec<&Problem> {
        self.gravest(now_ms - FINDING_MS)
    }

    /// Those since `from_ms`.
    pub(super) fn gravest(&self, from_ms: i64) -> Vec<&Problem> {
        let recent = self.problems.iter();
        let recent = recent.filter(|problem| problem.last_ms >= from_ms);
        let mut ranked: Vec<_> = recent
            .filter_map(|problem| Some((problem.rank()?, problem)))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        ranked.into_iter().map(|(_, problem)| problem).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Event;
    use super::*;

    fn view(events: &[(EventKind, i64, &str, &str)]) -> EventsView {
        let events = events.iter().rev().zip(1..);
        let logged = events.map(|(&(kind, day, subject, summary), number)| Logged {
            number,
            kind,
            event: Event::new(day * DAY_MS, subject, summary),
        });
        EventsView::new(logged.collect(), None, true)
    }

    fn rows(view: &EventsView, class: EventClass) -> Vec<(&str, u64)> {
        let rows = view.of(class);
        rows.map(|it| (it.subject.as_str(), it.times)).collect()
    }

    #[test]
    fn the_same_trouble_is_one_row_with_its_first_and_last_time() {
        let view = view(&[
            (
                EventKind::ServiceFailure,
                1,
                "backup-job-a81c00760-5b2e90.service",
                "exit-code",
            ),
            (
                EventKind::ServiceFailure,
                2,
                "backup-job-a18306510-eebcae.service",
                "timeout",
            ),
            (
                EventKind::ServiceFailure,
                3,
                "tests-tmpyGHoLL-main.service",
                "signal",
            ),
            (
                EventKind::ServiceFailure,
                4,
                "fail2ban-server.service",
                "signal",
            ),
        ]);
        assert_eq!(
            rows(&view, EventClass::Programs),
            [
                ("fail2ban-server.service", 1),
                ("tests-*-main.service", 1),
                ("backup-job-*-*.service", 2)
            ]
        );
        let both = view.problems.last().unwrap();
        assert_eq!((both.first_ms, both.last_ms), (DAY_MS, 2 * DAY_MS));
        assert_eq!(both.number, 4, "of its first event");
        assert!(
            view.latest(both)
                .unwrap()
                .event
                .subject
                .contains("a18306510")
        );
    }

    #[test]
    fn every_stop_stands_for_itself_and_an_orderly_restart_is_no_trouble() {
        let view = view(&[
            (
                EventKind::SuddenStop,
                1,
                "machine",
                "no shutdown, back after 50 s",
            ),
            (
                EventKind::Restart,
                2,
                "machine",
                "shut down, back after 50 s",
            ),
            (
                EventKind::SuddenStop,
                3,
                "machine",
                "no shutdown, back after 40 s",
            ),
        ]);
        assert_eq!(
            rows(&view, EventClass::Crashes),
            [("machine", 1), ("machine", 1)]
        );
    }

    #[test]
    fn what_each_start_brings_is_left_out_and_what_is_new_is_not() {
        let acpi = "ACPI Error: Aborting method \\_SB.PC00, 0x1f";
        let view = view(&[
            (EventKind::KernelMessage, 1, "ACPI Error", acpi),
            (
                EventKind::KernelMessage,
                2,
                "ACPI Error",
                "ACPI Error: Aborting method \\_SB.PC00, 0x2e",
            ),
            (
                EventKind::KernelMessage,
                2,
                "watchdog",
                "watchdog0: watchdog did not stop!",
            ),
            (
                EventKind::DriverError,
                1,
                "nvidia",
                "NVRM: it failed at 0x1",
            ),
            (
                EventKind::DriverError,
                2,
                "nvidia",
                "NVRM: it failed at 0x2",
            ),
        ]);
        assert_eq!(rows(&view, EventClass::Hardware), [("watchdog", 1)]);
        assert_eq!(rows(&view, EventClass::Gpu), [("nvidia", 2)]);
    }

    #[test]
    fn the_gravest_of_the_last_days_comes_first() {
        let view = view(&[
            (EventKind::SuddenStop, 1, "machine", "no shutdown"),
            (EventKind::Lockup, 20, "nvidia", "stuck"),
            (
                EventKind::KernelMessage,
                21,
                "usb 1-2",
                "usb 1-2: something new",
            ),
            (EventKind::DriverError, 21, "nvidia", "NVRM: it failed"),
            (EventKind::ServiceFailure, 22, "a.service", "exit-code"),
        ]);
        let kinds = |now_day| {
            let found = view.findings(now_day * DAY_MS);
            found.iter().map(|it| it.kind).collect::<Vec<_>>()
        };
        assert_eq!(
            kinds(22),
            [
                EventKind::Lockup,
                EventKind::DriverError,
                EventKind::KernelMessage
            ]
        );
        assert_eq!(kinds(40), []);
    }
}
