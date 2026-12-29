//! The rows of a page (D-187): equal troubles that came one after the other
//! are one row, however many they were.
//!
//! [`problems`](super::problems) keeps apart what has a cause and minutes of
//! its own, as each stop has. Seven of them in a row that say the same are
//! still one thing to look at.

use std::collections::HashMap;

use super::clues::verdict;
use super::log::without_numbers;
use super::problems::Problem;
use super::timeline::DAY_MS;
use super::{EventClass, EventKind, EventsView, Logged};

/// For so long something that happened is news.
const NEWS_MS: i64 = 7 * DAY_MS;

/// How much a row, or a whole page, asks to be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    /// Nothing of it is of the last days.
    Past,
    Recent,
    /// It is recent, and the machine or a part of it failed.
    Grave,
}

/// One row of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// The number of its first trouble: it stays while more of them come.
    pub number: i64,
    pub kind: EventKind,
    /// Its troubles, the latest first, by their places in
    /// [`EventsView::problems`].
    members: Vec<usize>,
    pub times: u64,
    pub first_ms: i64,
    pub last_ms: i64,
}

impl Fold {
    fn of(place: usize, problem: &Problem) -> Self {
        Self {
            number: problem.number,
            kind: problem.kind,
            members: vec![place],
            times: problem.times,
            first_ms: problem.first_ms,
            last_ms: problem.last_ms,
        }
    }

    /// Takes in one more, from before all the others.
    fn take(&mut self, place: usize, problem: &Problem) {
        self.number = problem.number;
        self.members.push(place);
        self.times += problem.times;
        self.first_ms = self.first_ms.min(problem.first_ms);
        self.last_ms = self.last_ms.max(problem.last_ms);
    }

    /// The troubles in it, each with a cause and minutes of its own.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.members.len()
    }

    #[must_use]
    pub const fn urgency(&self, now_ms: i64) -> Urgency {
        if self.last_ms < now_ms - NEWS_MS {
            Urgency::Past
        } else if self.kind.is_serious() {
            Urgency::Grave
        } else {
            Urgency::Recent
        }
    }
}

/// The rows of `problems`, which come the latest first: one kind of trouble
/// after the other on each page, and in such a run what one part went
/// through again and again in the same words.
pub(super) fn folds(problems: &[Problem], events: &[Logged]) -> Vec<Fold> {
    let mut rows: Vec<Fold> = Vec::new();
    for class in EventClass::ALL {
        let mut run: Option<EventKind> = None;
        // The row each part of the machine had last, and what it said.
        let mut last = HashMap::<&str, (usize, String)>::new();
        let listed = problems.iter().enumerate();
        for (place, problem) in listed.filter(|(_, it)| it.kind.class() == class) {
            if run.replace(problem.kind) != Some(problem.kind) {
                last.clear();
            }
            let latest = problem.latest().and_then(|at| events.get(at));
            let said = latest.and_then(words);
            let same = last.get(problem.subject.as_str());
            let same = same.filter(|(_, before)| said.as_ref() == Some(before));
            if let Some(row) = same.and_then(|(row, _)| rows.get_mut(*row)) {
                row.take(place, problem);
                continue;
            }
            last.insert(&problem.subject, (rows.len(), said.unwrap_or_default()));
            rows.push(Fold::of(place, problem));
        }
    }
    rows
}

/// What a trouble says, but for the figures that are new each time; `None`
/// for what is one row already however often it came.
fn words(logged: &Logged) -> Option<String> {
    let event = &logged.event;
    let suspect = || verdict(&event.clues).unwrap_or_default();
    match logged.kind {
        EventKind::SuddenStop => Some(format!("{} {}", event.how(), suspect())),
        EventKind::KernelCrash | EventKind::Lockup => {
            let how: String = without_numbers(&event.summary).collect();
            Some(format!("{how} {}", suspect()))
        }
        // Its figures are what happened.
        EventKind::PowerLimit => Some(event.summary.clone()),
        _ => None,
    }
}

impl EventsView {
    /// The rows of the page of `class`, the latest first.
    pub fn rows(&self, class: EventClass) -> impl Iterator<Item = &Fold> {
        self.folds
            .iter()
            .filter(move |row| row.kind.class() == class)
    }

    /// The trouble at `place` in `row`, 0 the latest, or its first one.
    #[must_use]
    pub fn member(&self, row: &Fold, place: usize) -> Option<&Problem> {
        let place = row.members.get(place).or_else(|| row.members.last())?;
        self.problems.get(*place)
    }

    /// The troubles in `row`, the latest first.
    pub fn members(&self, row: &Fold) -> impl Iterator<Item = &Problem> {
        row.members
            .iter()
            .filter_map(|place| self.problems.get(*place))
    }

    /// How much the page of `class` asks to be looked at; `None` while there
    /// is nothing on it.
    #[must_use]
    pub fn urgency(&self, class: EventClass, now_ms: i64) -> Option<Urgency> {
        self.rows(class).map(|row| row.urgency(now_ms)).max()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Event;
    use super::super::clues::{Clue, Part};
    use super::*;

    /// Kind, day, subject, summary and suspect of an event.
    type Told = (EventKind, i64, &'static str, String, Option<Part>);

    /// `events` come the earliest first, as they are numbered.
    fn view(events: &[Told]) -> EventsView {
        let numbered = (1..).zip(events);
        let logged = numbered.map(|(number, (kind, day, subject, summary, suspect))| {
            let mut event = Event::new(day * DAY_MS, *subject, summary.as_str());
            event.clues.extend(suspect.map(|part| Clue {
                seen: "it was seen".to_owned(),
                weighs: vec![(part, 3)],
            }));
            Logged {
                number,
                kind: *kind,
                event,
            }
        });
        let mut logged: Vec<Logged> = logged.collect();
        logged.reverse();
        EventsView::new(logged, None, true)
    }

    fn stop(day: i64, away: &str, suspect: Part) -> Told {
        let summary = format!("no shutdown{}{away}", super::super::AWAY);
        (
            EventKind::SuddenStop,
            day,
            "machine",
            summary,
            Some(suspect),
        )
    }

    fn counts(view: &EventsView, class: EventClass) -> Vec<(i64, usize)> {
        let rows = view.rows(class);
        rows.map(|row| (row.number, row.count())).collect()
    }

    #[test]
    fn equal_stops_in_a_row_are_one_row() {
        let view = view(&[
            stop(1, "42 s", Part::PowerSupply),
            stop(2, "2 min", Part::PowerSupply),
            stop(3, "50 s", Part::Software),
            stop(4, "48 s", Part::PowerSupply),
        ]);
        // What is between them, and another suspect, keep them apart.
        assert_eq!(counts(&view, EventClass::Crashes), [(4, 1), (3, 1), (1, 2)]);
        let row = view.rows(EventClass::Crashes).last().unwrap();
        assert_eq!((row.first_ms, row.last_ms), (DAY_MS, 2 * DAY_MS));
        assert_eq!(row.times, 2);
        let numbers: Vec<i64> = view.members(row).map(|it| it.number).collect();
        assert_eq!(numbers, [2, 1], "the latest first");
        assert_eq!(view.member(row, 1).unwrap().number, 1);
        assert_eq!(view.member(row, 9).unwrap().number, 1, "the last there is");
        assert_eq!(view.problems.len(), 4, "the export has each of them");
    }

    #[test]
    fn another_kind_between_them_ends_a_row() {
        let stuck = (
            EventKind::Lockup,
            2,
            "nvidia",
            "blender is stuck".to_owned(),
            None,
        );
        let view = view(&[
            stop(1, "42 s", Part::PowerSupply),
            stuck,
            stop(3, "42 s", Part::PowerSupply),
        ]);
        assert_eq!(counts(&view, EventClass::Crashes), [(3, 1), (2, 1), (1, 1)]);
    }

    /// Two GPUs get their limits back at every start: each has a row, and
    /// the one time it was another limit stands between.
    #[test]
    fn each_part_has_rows_of_its_own() {
        let limit = |day, gpu, words: &str| -> Told {
            (EventKind::PowerLimit, day, gpu, words.to_owned(), None)
        };
        let view = view(&[
            limit(1, "GPU 0", "360 W to 300 W"),
            limit(1, "GPU 1", "170 W to 100 W"),
            limit(2, "GPU 0", "360 W to 300 W"),
            limit(2, "GPU 1", "170 W to 100 W"),
            limit(3, "GPU 1", "100 W to 170 W"),
            limit(4, "GPU 0", "360 W to 300 W"),
            limit(4, "GPU 1", "170 W to 100 W"),
        ]);
        assert_eq!(
            counts(&view, EventClass::Hardware),
            [(7, 1), (1, 3), (5, 1), (2, 2)]
        );
    }

    #[test]
    fn a_page_is_as_urgent_as_its_gravest_news() {
        let service = |day| -> Told {
            let failed = "exit-code".to_owned();
            (EventKind::ServiceFailure, day, "a.service", failed, None)
        };
        let view = view(&[stop(1, "42 s", Part::PowerSupply), service(20)]);
        let at = |class, day| view.urgency(class, day * DAY_MS);
        assert_eq!(at(EventClass::Crashes, 2), Some(Urgency::Grave));
        assert_eq!(at(EventClass::Crashes, 20), Some(Urgency::Past));
        assert_eq!(at(EventClass::Programs, 20), Some(Urgency::Recent));
        assert_eq!(at(EventClass::Gpu, 20), None, "nothing is on it");
    }
}
