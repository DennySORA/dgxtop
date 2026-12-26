//! The events that are kept (D-177): what is the same is counted, and what
//! is too old goes.

use std::collections::BTreeSet;

use super::timeline::{DAY_MS, HOUR_MS, Window};
use super::{Event, EventKind, Keep, Logged};

/// The same thing within this is one event that happened again.
const SAME_MS: i64 = HOUR_MS;
/// The latest that stay of a kind that is not kept for good.
const MOST_OF_A_KIND: usize = 500;
/// Of one that is, before a drive that fails for years fills the file.
const MOST_FOR_GOOD: usize = 5_000;

/// The events, the earliest first, and what is not written down yet.
#[derive(Debug, Default)]
pub struct EventLog {
    events: Vec<Logged>,
    last_number: i64,
    changed: BTreeSet<i64>,
    gone: Vec<i64>,
}

/// What is to be written down.
#[derive(Debug, Default, PartialEq)]
pub struct LogChanges {
    pub put: Vec<Logged>,
    pub gone: Vec<i64>,
}

impl EventLog {
    #[must_use]
    pub fn new(mut events: Vec<Logged>) -> Self {
        events.sort_by_key(|logged| (logged.event.at_ms, logged.number));
        let last_number = events.iter().map(|logged| logged.number).max();
        Self {
            last_number: last_number.unwrap_or(0),
            events,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn events(&self) -> &[Logged] {
        &self.events
    }

    /// Takes in an event and returns its number: of the one before it where
    /// the same thing happened again.
    pub fn add(&mut self, kind: EventKind, event: Event) -> i64 {
        if let Some(number) = self.count(kind, &event) {
            return number;
        }
        self.last_number += 1;
        let number = self.last_number;
        let place = self
            .events
            .partition_point(|logged| logged.event.at_ms <= event.at_ms);
        self.events.insert(
            place,
            Logged {
                number,
                kind,
                event,
            },
        );
        self.changed.insert(number);
        number
    }

    fn count(&mut self, kind: EventKind, event: &Event) -> Option<i64> {
        if !kind.is_counted() {
            return None;
        }
        let same = self.events.iter_mut().rev().find(|logged| {
            let known = &logged.event;
            logged.kind == kind
                && (event.at_ms - known.last_ms).abs() <= SAME_MS
                && known.subject == event.subject
                && without_numbers(&known.summary).eq(without_numbers(&event.summary))
        })?;
        let known = &mut same.event;
        known.times = known.times.saturating_add(event.times);
        known.last_ms = known.last_ms.max(event.last_ms);
        known.summary.clone_from(&event.summary);
        for line in &event.lines {
            known.add_line(line);
        }
        if event.record.is_some() {
            known.record.clone_from(&event.record);
        }
        self.changed.insert(same.number);
        Some(same.number)
    }

    /// Changes the event of `number`.
    pub fn change(&mut self, number: i64, change: impl FnOnce(&mut Event)) {
        let mut events = self.events.iter_mut().rev();
        if let Some(logged) = events.find(|logged| logged.number == number) {
            change(&mut logged.event);
            self.changed.insert(number);
        }
    }

    /// The journal eventually confirmed a clean shutdown for a boot
    /// previously seen only by the recorder.
    pub fn dismiss_stop(&mut self, number: i64) {
        let before = self.events.len();
        self.events
            .retain(|it| it.number != number || it.kind != EventKind::SuddenStop);
        if self.events.len() != before {
            self.changed.remove(&number);
            self.gone.push(number);
        }
    }

    /// Lets go what was kept long enough at `now_ms`.
    pub fn prune(&mut self, now_ms: i64) {
        let mut kept_of = vec![0_usize; EventKind::ALL.len()];
        let mut gone = BTreeSet::new();
        for logged in self.events.iter().rev() {
            // A burst of failures must not evict an incident while its
            // recovery window is still being recorded.
            if Window::of(logged).is_some_and(|window| window.to_ms >= now_ms) {
                continue;
            }
            let (is_old, most) = match logged.kind.keep() {
                Keep::Forever => (false, MOST_FOR_GOOD),
                Keep::Days(days) => {
                    let age_ms = now_ms.saturating_sub(logged.event.last_ms);
                    (age_ms > i64::from(days) * DAY_MS, MOST_OF_A_KIND)
                }
            };
            let Some(count) = kept_of.get_mut(logged.kind as usize) else {
                continue;
            };
            if is_old || *count == most {
                gone.insert(logged.number);
            } else {
                *count += 1;
            }
        }
        self.events.retain(|logged| !gone.contains(&logged.number));
        self.changed.retain(|number| !gone.contains(number));
        self.gone.extend(gone);
    }

    /// What changed since the last call; `None` when nothing did.
    pub fn take_changes(&mut self) -> Option<LogChanges> {
        if self.changed.is_empty() && self.gone.is_empty() {
            return None;
        }
        let changed = std::mem::take(&mut self.changed);
        let put = self.events.iter();
        let put = put.filter(|logged| changed.contains(&logged.number));
        Some(LogChanges {
            put: put.cloned().collect(),
            gone: std::mem::take(&mut self.gone),
        })
    }

    /// A failed transaction did not advance the cursor or protect any of
    /// these events. Retry their latest versions, including further repeats.
    pub fn retry(&mut self, changes: LogChanges) {
        self.changed
            .extend(changes.put.into_iter().map(|it| it.number));
        self.gone.extend(changes.gone);
    }
}

/// The same message about another address or process is the same message.
fn without_numbers(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|it| !it.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = SAME_MS;

    #[test]
    fn the_same_thing_again_is_counted() {
        let mut log = EventLog::default();
        let error = |at_ms, sector: u32| {
            let mut event = Event::new(at_ms, "sdb", format!("no answer at sector {sector}"));
            event.add_line(&format!("line of {sector}"));
            event
        };
        let first = log.add(EventKind::DriveError, error(0, 17));
        assert_eq!(log.add(EventKind::DriveError, error(HOUR, 4)), first);
        assert_eq!(log.events().len(), 1);
        let event = &log.events()[0].event;
        assert_eq!((event.at_ms, event.last_ms, event.times), (0, HOUR, 2));
        assert_eq!(event.lines, ["line of 17", "line of 4"]);
        let later = log.add(EventKind::DriveError, error(3 * HOUR, 4));
        let other = Event::new(3 * HOUR, "sdc", "no answer at sector 4");
        let other = log.add(EventKind::DriveError, other);
        assert_eq!((later, other), (2, 3));
    }

    #[test]
    fn each_sudden_stop_counts_for_itself() {
        let mut log = EventLog::default();
        for at_ms in [10, 5] {
            log.add(EventKind::SuddenStop, Event::new(at_ms, "", "stopped"));
        }
        let at: Vec<i64> = log.events().iter().map(|it| it.event.at_ms).collect();
        assert_eq!(at, [5, 10], "in the order in which they happened");
    }

    #[test]
    fn what_is_serious_stays_and_the_rest_goes_in_time() {
        let mut log = EventLog::default();
        log.add(EventKind::SuddenStop, Event::new(0, "", "stopped"));
        let old = log.add(EventKind::KernelMessage, Event::new(0, "", "a"));
        log.add(EventKind::KernelMessage, Event::new(5 * DAY_MS, "", "g"));
        let put = log.take_changes().unwrap().put.len();
        assert_eq!((put, log.take_changes()), (3, None));
        log.prune(8 * DAY_MS);
        assert_eq!(log.events().len(), 2);
        let changes = log.take_changes().unwrap();
        assert_eq!((changes.put.len(), changes.gone), (0, vec![old]));
        log.prune(4_000 * DAY_MS);
        assert_eq!(log.events().len(), 1);
        assert_eq!(log.events()[0].kind, EventKind::SuddenStop);
    }

    #[test]
    fn a_service_that_fails_all_the_time_leaves_room() {
        let mut log = EventLog::default();
        for number in 0..600 {
            let at_ms = number * 1_000;
            let service = format!("unit-{number}");
            log.add(EventKind::ServiceFailure, Event::new(at_ms, service, "z"));
        }
        log.prune(1_000_000);
        assert_eq!(log.events().len(), 600, "all are still recording");
        log.prune(DAY_MS);
        assert_eq!(log.events().len(), MOST_OF_A_KIND);
        assert_eq!(log.events()[0].event.subject, "unit-100");
        let again = EventLog::new(log.events().to_vec());
        assert_eq!(again.last_number, 600);
    }
}
