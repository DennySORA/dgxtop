//! How a boot ended: as it should, or by a sudden stop, and what was seen
//! before that.

use dgxtop_core::event::clues::{Traces, of_a_sudden_stop, power_losses_of};
use dgxtop_core::event::comparison::{AFTER_CRASH, AFTER_HANG};
use dgxtop_core::event::figures::Record;
use dgxtop_core::event::system::{BootSeen, EndedBoot, SystemLine};
use dgxtop_core::event::{Event, EventKind, Logged, span_words};

use super::Recorder;
use super::journal::is_end;

/// Trouble this long before the end of a boot belongs to it.
const LAST_TROUBLE_MS: i64 = 5 * 60_000;
/// Boots of which late lines are still understood.
const MOST_ENDED: usize = 8;

impl Recorder {
    /// After a sudden stop the journal can mix the last lines of the old
    /// boot with the first of the new one.
    pub(super) fn is_of_an_ended_boot(&self, line: &SystemLine) -> bool {
        let mut ended = self.progress.ended.iter();
        line.boot != self.progress.boot.id && ended.any(|it| it.boot.id == line.boot)
    }

    /// Another boot begins with `next`: the one before it ended.
    pub(super) fn end_boot(&mut self, next: &SystemLine, losses: Option<u64>) {
        let begun = BootSeen {
            id: next.boot.clone(),
            last_ms: next.at_ms,
            ..BootSeen::default()
        };
        let ended = std::mem::replace(&mut self.progress.boot, begun);
        self.open = None;
        self.lately.clear();
        if ended.id.is_empty() {
            return;
        }
        // What the end is judged by.
        self.examine();
        let last_lines = self.system.end_of(&ended.id);
        let last_ms = last_lines.iter().map(|(at_ms, _)| *at_ms).max();
        let last_ms = last_ms.unwrap_or(ended.last_ms).max(ended.last_ms);
        // A journal that returns after an outage may explain a stop already
        // seen in the black box. Keep the original readings in that case.
        let provisional = self.progress.provisional_stops.remove(&ended.id);
        let number = if ended.is_closed {
            if self.power.traces.contains_key(&ended.id) {
                self.power.pending.push(ended.id.clone());
            }
            if let Some(number) = provisional {
                self.log.dismiss_stop(number);
            }
            self.add_restart(last_ms, next.at_ms)
        } else if let Some(number) = provisional {
            self.log.change(number, |event| {
                for (_, line) in &last_lines {
                    event.add_line(line);
                }
            });
            number
        } else {
            let lines: Vec<String> = last_lines.into_iter().map(|(_, line)| line).collect();
            self.add_stop(&ended, last_ms, next.at_ms, &lines, losses)
        };
        let all = &mut self.progress.ended;
        all.push(EndedBoot {
            boot: ended,
            number,
        });
        if all.len() > MOST_ENDED {
            all.remove(0);
        }
    }

    fn add_restart(&mut self, last_ms: i64, back_ms: i64) -> i64 {
        let away = span_words((back_ms - last_ms) / 1_000);
        let summary = format!("shut down, back after {away}");
        let mut event = Event::new(last_ms, "machine", summary);
        event.last_ms = back_ms;
        self.log.add(EventKind::Restart, event)
    }

    /// The last line of `boot` came late: it was shut down after all.
    pub(super) fn end_as_it_should(&mut self, boot: &str) {
        let mut ended = self.progress.ended.iter();
        let Some(place) = ended.position(|it| it.boot.id == boot) else {
            return;
        };
        let number = self.progress.ended.get(place).map_or(0, |it| it.number);
        let stop = self.log.find(number);
        let Some(stop) = stop.filter(|it| it.kind == EventKind::SuddenStop) else {
            return;
        };
        let (last_ms, back_ms) = (stop.event.at_ms, stop.event.last_ms);
        self.log.dismiss_stop(number);
        let number = self.add_restart(last_ms, back_ms);
        if let Some(ended) = self.progress.ended.get_mut(place) {
            ended.number = number;
        }
    }

    /// Without the journal the black box alone shows that another boot
    /// ended while dgxtop watched it.
    pub(super) fn find_a_stop_without_the_journal(&mut self, losses: Option<u64>) {
        let boot = &self.boot;
        let mut earlier = self.moments.iter().rev();
        let Some(last) = earlier.find(|moment| moment.boot != *boot) else {
            return;
        };
        let (last_ms, ended) = (last.at_ms, last.boot.clone());
        if last_ms <= self.progress.closed_ms
            || (ended == self.progress.boot.id && self.progress.boot.is_closed)
        {
            return;
        }
        let back = self.moments.iter().find(|moment| moment.boot == *boot);
        let back_ms = back.map_or(last_ms, |moment| moment.at_ms);
        // A final reading may be later than the journal's shutdown line.
        if self.has_an_end_between(last_ms, back_ms) {
            return;
        }
        let ended = BootSeen {
            id: ended,
            ..self.progress.boot.clone()
        };
        let number = self.add_stop(&ended, last_ms, back_ms, &[], losses);
        self.progress.provisional_stops.insert(ended.id, number);
    }

    fn has_an_end_between(&self, from_ms: i64, to_ms: i64) -> bool {
        let ends = self.log.events().iter().rev().filter(|it| is_end(it));
        let mut ends = ends.map(|it| &it.event);
        ends.any(|it| it.at_ms <= to_ms && it.last_ms >= from_ms)
    }

    /// Whether the journal told again of the stop that `logged` is.
    pub(super) fn is_end_known(&self, logged: &Logged) -> bool {
        let event = &logged.event;
        is_end(logged) && self.has_an_end_between(event.at_ms, event.last_ms)
    }

    fn add_stop(
        &mut self,
        ended: &BootSeen,
        last_ms: i64,
        back_ms: i64,
        lines: &[String],
        losses: Option<u64>,
    ) -> i64 {
        // The black box may have seen more than the journal kept.
        let watched = self.moments.iter().filter(|it| it.boot == ended.id);
        let watched_ms = watched.map(|it| it.at_ms).max();
        let fast = self
            .power
            .traces
            .get(&ended.id)
            .and_then(|trace| trace.frames.last())
            .map(|frame| frame.at_ms)
            .filter(|time| *time <= back_ms);
        let at_ms = watched_ms.into_iter().chain(fast).fold(last_ms, i64::max);
        let known = self.known_before(EventKind::SuddenStop, at_ms);
        let recorded_power = known.and_then(|event| event.power.clone());
        // The drives were asked then; since then they counted others.
        let losses = known.map_or(losses, |event| power_losses_of(&event.clues));
        let known = known.and_then(|event| event.record.clone());
        let record = Record::of(&self.minutes_before(at_ms, &ended.id)).or(known);
        let is_of_the_end = |trouble_ms: i64| at_ms - trouble_ms <= LAST_TROUBLE_MS;
        let trouble = ended.trouble.as_ref();
        let trouble = trouble.filter(|(trouble_ms, _)| is_of_the_end(*trouble_ms));
        let incident = ended.incident.filter(|it| is_of_the_end(it.last_ms));
        let incident = incident.and_then(|it| self.log.find(it.number));
        let how = match incident.map(|it| it.kind) {
            Some(EventKind::KernelCrash) => AFTER_CRASH,
            Some(_) => AFTER_HANG,
            None => "no shutdown",
        };
        let away = span_words((back_ms - at_ms) / 1_000);
        let mut event = Event::new(at_ms, "machine", format!("{how}, back after {away}"));
        event.last_ms = back_ms;
        event.versions = ended.versions.clone();
        event.clues = of_a_sudden_stop(&Traces {
            at_ms,
            record: record.as_ref(),
            survived: self.progress.survived,
            power_losses: losses,
            last_trouble: trouble.and_then(|(_, kind)| EventKind::from_id(kind)),
            incident,
            events: self.log.events(),
        });
        event.record = record;
        event.power = self
            .power
            .for_stop(&ended.id, at_ms, back_ms)
            .or(recorded_power);
        for line in lines.iter().chain(&self.system.crash_dump(at_ms)) {
            event.add_line(line);
        }
        self.log.add(EventKind::SuddenStop, event)
    }
}
