//! Boot-specific fast traces and the measurements used in the longer
//! timeline. Hand off the recovery files only after the event transaction.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dgxtop_core::event::figures::{Column, Kept, Moment};
use dgxtop_core::event::power::{Frame, Trace, WINDOW_MS};
use dgxtop_core::event::{Event, EventKind};
use dgxtop_core::metric::Metric;

use super::Recorder;

#[derive(Debug, Default)]
pub(super) struct Recovered {
    pub(super) traces: BTreeMap<String, Arc<Trace>>,
    pub(super) pending: Vec<String>,
    saved: Vec<String>,
    alarms: BTreeSet<String>,
}

impl Recovered {
    pub(super) fn for_stop(&mut self, id: &str, at_ms: i64, back_ms: i64) -> Option<Arc<Trace>> {
        let trace = self.traces.get(id)?;
        self.pending.push(id.to_owned());
        let end = trace.frames.last()?.at_ms;
        // dgxtop may have been closed for hours before the actual failure.
        if end > back_ms || at_ms.saturating_sub(end) > WINDOW_MS {
            return None;
        }
        Some(Arc::clone(trace))
    }

    pub(super) fn committed(&mut self) {
        self.saved.append(&mut self.pending);
    }
}

impl Recorder {
    /// The fast writer does not depend on the journal being available.
    /// Load the unclaimed boots before asking the journal to close them.
    pub fn recover_power(&mut self, traces: Vec<Trace>) {
        for trace in traces {
            self.recover_limits(&trace);
            if trace.boot == self.boot {
                continue;
            }
            let id = trace.boot.clone();
            let closed = trace.frames.last().is_none_or(|last| {
                last.at_ms <= self.progress.closed_ms && self.progress.boot.id == id
            });
            let known = self.progress.ended.iter().find(|it| it.boot.id == id);
            let number = known
                .map(|it| it.number)
                .or_else(|| self.progress.provisional_stops.get(&id).copied());
            self.power.traces.insert(id.clone(), Arc::new(trace));
            if let Some(logged) = number.and_then(|n| self.log.find(n)) {
                if logged.kind == EventKind::SuddenStop && logged.event.power.is_none() {
                    if let Some(power) =
                        self.power
                            .for_stop(&id, logged.event.at_ms, logged.event.last_ms)
                    {
                        self.log
                            .change(logged.number, |event| event.power = Some(power));
                    }
                } else {
                    self.power.pending.push(id);
                }
            } else if closed {
                self.power.pending.push(id);
            }
        }
    }

    /// Files the caller may release. A failed save leaves them in place.
    pub fn committed_power(&mut self) -> Vec<String> {
        let saved = std::mem::take(&mut self.power.saved);
        for boot in &saved {
            self.power.traces.remove(boot);
        }
        saved
    }

    /// Preserve the actual voltage extrema even between regular readings.
    /// A latched chip alarm may have no out-of-range voltage by the next poll.
    pub fn watch_power(&mut self, moment: &mut Moment, frames: &[Frame]) {
        for frame in frames {
            for limit in &frame.limits {
                self.observe_limit(frame.at_ms, limit);
            }
            for rail in &frame.rails {
                if frame.at_ms <= moment.at_ms {
                    extreme(moment, &rail.name, rail.volts, Kept::Lowest);
                    extreme(moment, &rail.name, rail.volts, Kept::Highest);
                }
                if rail.alarm == Some(false) {
                    self.power.alarms.remove(&rail.name);
                } else if rail.alarm == Some(true) && self.power.alarms.insert(rail.name.clone()) {
                    let message = format!("board alarm · sampled {:.3} V", rail.volts);
                    let event = Event::new(frame.at_ms, &rail.name, message);
                    self.log.add(EventKind::VoltageOff, event);
                }
            }
        }
    }
}

fn extreme(moment: &mut Moment, part: &str, volts: f64, kept: Kept) {
    let metric = Metric::BoardVoltage;
    let known = moment
        .figures
        .iter_mut()
        .find(|(col, _)| col.metric == metric && col.kept == kept && col.part == part);
    if let Some((_, value)) = known {
        *value = if kept == Kept::Lowest {
            value.min(volts)
        } else {
            value.max(volts)
        };
    } else {
        moment.figures.push((
            Column {
                part: part.to_owned(),
                metric,
                kept,
            },
            volts,
        ));
    }
}
