//! What the line at the foot of every view says (D-176), one thing at a
//! time: the answer to what was just done, then the long runs that just
//! ended, each for a while; else what needs the owner, the most serious
//! first, until it is over or hidden.

use std::collections::BTreeSet;
use std::time::Duration;

use dgxtop_core::identity::ProcessKey;
use dgxtop_core::process_history::EndCause;
use dgxtop_core::view::{Alert, FinishedRun, Severity};

/// How long runs that ended well are told of.
const ENDED_STAYS: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Default)]
pub(crate) struct Messages {
    answer: Option<Answer>,
    /// The long runs that ended so far; `None` before the first readings,
    /// whose runs ended before the screen was there.
    known: Option<BTreeSet<ProcessKey>>,
    /// The ones that just ended well, told together.
    ended: Vec<FinishedRun>,
    ended_until: Duration,
    /// How often some were told.
    turns: u64,
    /// The ones that failed, each until it is hidden or opened.
    failed: Vec<FinishedRun>,
    /// What the hidden alerts are about.
    hidden: BTreeSet<String>,
}

/// What a key or a command led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub severity: Severity,
    pub text: String,
    until: Duration,
}

/// What the line says now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Message<'a> {
    Answer(&'a Answer),
    /// The last run that ended well.
    Ended(&'a FinishedRun),
    Failed(&'a FinishedRun),
    Alert(&'a Alert),
}

impl<'a> Message<'a> {
    pub(crate) const fn severity(self) -> Severity {
        match self {
            Self::Answer(answer) => answer.severity,
            Self::Ended(_) => Severity::Info,
            Self::Failed(_) => Severity::Error,
            Self::Alert(alert) => alert.severity,
        }
    }

    /// The run it is about, whose history tells more.
    pub(crate) const fn run(self) -> Option<&'a ProcessKey> {
        match self {
            Self::Answer(_) => None,
            Self::Ended(run) | Self::Failed(run) => Some(&run.key),
            Self::Alert(alert) => alert.run.as_ref(),
        }
    }

    /// Whether it stays until somebody hides it or its cause is over.
    pub(crate) const fn stays(self) -> bool {
        matches!(self, Self::Failed(_) | Self::Alert(_))
    }
}

impl Messages {
    /// Answers what was just done; the last answer counts.
    pub(crate) fn answer(&mut self, severity: Severity, text: impl Into<String>, now: Duration) {
        self.answer = Some(Answer {
            severity,
            text: text.into(),
            until: now + answer_stays(severity),
        });
    }

    /// Takes over the long runs that new readings call ended.
    pub(crate) fn follow(&mut self, finished: &[FinishedRun], now: Duration) {
        let first = self.known.is_none();
        let known = self.known.get_or_insert_default();
        let new = finished.iter().filter(|run| known.insert(run.key.clone()));
        let new: Vec<FinishedRun> = new.filter(|_| !first).cloned().collect();
        let (failed, mut ended): (Vec<_>, Vec<_>) =
            new.into_iter().partition(|run| run.cause.is_failure());
        self.failed.extend(failed);
        // Whoever ended one from here was answered already.
        ended.retain(|run| !matches!(run.cause, EndCause::SignaledByDgxtop(_)));
        if !ended.is_empty() {
            self.turns += u64::from(self.ended.is_empty());
            self.ended.append(&mut ended);
            self.ended_until = now + ENDED_STAYS;
        }
    }

    /// What the line says while `alerts` need the owner, and how much more
    /// there is of its kind.
    pub(crate) fn now<'a>(&'a self, alerts: &'a [Alert]) -> Option<(Message<'a>, usize)> {
        if let Some(answer) = &self.answer {
            return Some((Message::Answer(answer), 0));
        }
        if let Some((last, others)) = self.ended.split_last() {
            return Some((Message::Ended(last), others.len()));
        }
        let shown = alerts
            .iter()
            .filter(|alert| !self.hidden.contains(&alert.subject));
        let (errors, others): (Vec<&Alert>, Vec<&Alert>) =
            shown.partition(|alert| alert.severity == Severity::Error);
        let errors = errors.into_iter().map(Message::Alert);
        let failed = self.failed.iter().rev().map(Message::Failed);
        let others = others.into_iter().map(Message::Alert);
        let mut staying = errors.chain(failed).chain(others);
        staying.next().map(|first| (first, staying.count()))
    }

    /// Lets go what the line says, which was seen. Whether it would have
    /// stayed.
    pub(crate) fn hide(&mut self, alerts: &[Alert]) -> bool {
        let Some((message, _)) = self.now(alerts) else {
            return false;
        };
        let stays = message.stays();
        match message {
            Message::Answer(_) => self.answer = None,
            Message::Ended(_) => self.ended.clear(),
            Message::Failed(_) => drop(self.failed.pop()),
            Message::Alert(alert) => drop(self.hidden.insert(alert.subject.clone())),
        }
        stays
    }

    /// Something goes by itself.
    pub(crate) const fn is_timed(&self) -> bool {
        self.answer.is_some() || !self.ended.is_empty()
    }

    /// Lets go what had its time; whether there was any.
    pub(crate) fn expire(&mut self, now: Duration) -> bool {
        let answered = self.answer.take_if(|answer| answer.until <= now);
        let told = !self.ended.is_empty() && self.ended_until <= now;
        if told {
            self.ended.clear();
        }
        told || answered.is_some()
    }

    /// The last run that just ended well, and which time some did.
    pub(crate) fn just_ended(&self) -> Option<(&FinishedRun, u64)> {
        self.ended.last().map(|run| (run, self.turns))
    }
}

const fn answer_stays(severity: Severity) -> Duration {
    match severity {
        Severity::Info => Duration::from_secs(4),
        Severity::Warning => Duration::from_secs(7),
        Severity::Error => Duration::from_secs(12),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::action::Signal;

    use super::*;
    use crate::test_fixtures::finished_run;

    const START: Duration = Duration::from_secs(100);

    fn ran(pid: i64, cause: EndCause) -> FinishedRun {
        FinishedRun {
            cause,
            ..finished_run(pid)
        }
    }

    fn alert(severity: Severity, subject: &str) -> Alert {
        Alert {
            severity,
            text: subject.to_owned(),
            subject: subject.to_owned(),
            run: None,
        }
    }

    /// What the line says and how much waits behind it: `heat +1`.
    fn said(messages: &Messages, alerts: &[Alert]) -> String {
        let Some((message, others)) = messages.now(alerts) else {
            return String::new();
        };
        let text = match message {
            Message::Answer(answer) => &answer.text,
            Message::Ended(run) | Message::Failed(run) => &run.name,
            Message::Alert(alert) => &alert.text,
        };
        format!("{text} +{others}")
    }

    /// One thing at a time: an answer goes before the runs that ended, and
    /// these before what stays, of which the most serious comes first.
    #[test]
    fn each_waits_for_its_turn() {
        let alerts = [
            alert(Severity::Error, "heat"),
            alert(Severity::Warning, "full"),
        ];
        let mut messages = Messages::default();
        messages.follow(&[], START);
        assert_eq!(said(&messages, &[]), "");
        assert_eq!(said(&messages, &alerts), "heat +1");
        let ended = [
            ran(1, EndCause::Exit(1)),
            ran(2, EndCause::Exit(0)),
            ran(3, EndCause::NotVisible),
        ];
        messages.follow(&ended, START);
        messages.answer(Severity::Info, "saved", START);
        assert_eq!(said(&messages, &alerts), "saved +0");
        assert!(messages.expire(START + Duration::from_secs(4)));
        assert_eq!(said(&messages, &alerts), "job-3 +1");
        assert!(!messages.expire(START + Duration::from_secs(7)));
        assert!(messages.is_timed());
        assert!(messages.expire(START + Duration::from_secs(8)));
        assert!(!messages.is_timed(), "the rest stays");
        for expected in ["heat +2", "job-1 +1", "full +0"] {
            assert_eq!(said(&messages, &alerts), expected);
            assert!(messages.hide(&alerts));
        }
        assert_eq!(said(&messages, &alerts), "");
        assert!(!messages.hide(&alerts));
        let again = [alert(Severity::Error, "heat on another")];
        assert_eq!(said(&messages, &again), "heat on another +0");
    }

    /// Those from before the screen was there are not told, each other one
    /// once, and none that was ended from here.
    #[test]
    fn a_run_that_ends_is_told_once() {
        let mut messages = Messages::default();
        let mut finished = vec![ran(1, EndCause::Exit(1))];
        messages.follow(&finished, START);
        finished.push(ran(2, EndCause::SignaledByDgxtop(Signal::Sigterm)));
        messages.follow(&finished, START);
        assert_eq!(said(&messages, &[]), "");
        finished.push(ran(3, EndCause::Exit(0)));
        messages.follow(&finished, START);
        assert_eq!(said(&messages, &[]), "job-3 +0");
        assert!(!messages.hide(&[]), "it would have gone by itself");
        messages.follow(&finished, START);
        assert_eq!(said(&messages, &[]), "");
    }
}
