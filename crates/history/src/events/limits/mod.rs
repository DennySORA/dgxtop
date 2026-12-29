//! Follow observed limits, not power draw. A missing adapter is not zero
//! watts, and a request to set a limit is not proof of a changed value.

mod journal;

use dgxtop_core::event::power::{Limit, Trace};
use dgxtop_core::event::system::LimitBaseline;
use dgxtop_core::event::{Event, EventKind, LimitChange, span_words};

pub(super) use self::journal::Hint;
use super::Recorder;

const DIRECT: &str = "sensor";
const JOURNAL: &str = "journal";
/// Driver reads and journal delivery are asynchronous. Correlate observations
/// from different sources only within one polling interval plus a sensor beat.
const NEAR_MS: i64 = super::JOURNAL_MS + 1_000;

#[derive(Clone, Copy)]
enum Reading {
    Sensor,
    Recovered,
    Journal,
}

fn same_watts(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.000_001
}

fn update(
    baseline: &mut LimitBaseline,
    boot: &str,
    at_ms: i64,
    limit: &Limit,
    source: Reading,
) -> Option<LimitChange> {
    if !limit.watts.is_finite() || limit.watts <= 0.0 || limit.id.is_empty() {
        return None;
    }
    if baseline.boot != boot {
        *baseline = LimitBaseline {
            boot: boot.to_owned(),
            ..LimitBaseline::default()
        };
    }
    let Some((previous_ms, before_w)) = baseline.readings.get_mut(&limit.id) else {
        baseline
            .readings
            .insert(limit.id.clone(), (at_ms, limit.watts));
        return None;
    };
    if at_ms < *previous_ms {
        // The wall clock can step backwards. A replay routinely starts
        // before the last commit, so only live readings may start over.
        if !matches!(source, Reading::Recovered) && previous_ms.saturating_sub(at_ms) > NEAR_MS {
            (*previous_ms, *before_w) = (at_ms, limit.watts);
        }
        return None;
    }
    let previous_ms = std::mem::replace(previous_ms, at_ms);
    let before_w = std::mem::replace(before_w, limit.watts);
    if same_watts(before_w, limit.watts) {
        return None;
    }
    Some(LimitChange {
        boot: boot.to_owned(),
        id: limit.id.clone(),
        before_w,
        after_w: limit.watts,
        previous_ms,
        observed_ms: at_ms,
        source: match source {
            Reading::Sensor | Reading::Recovered => DIRECT,
            Reading::Journal => JOURNAL,
        }
        .to_owned(),
    })
}

impl Recorder {
    /// Stable sensor identifiers survive a missing GPU, an index change or
    /// closing dgxtop. A new boot establishes a fresh baseline.
    pub fn observe_limit(&mut self, at_ms: i64, limit: &Limit) {
        let change = update(
            &mut self.progress.limits,
            &self.boot,
            at_ms,
            limit,
            Reading::Sensor,
        );
        if let Some(change) = change {
            self.report_change(&limit.name, change);
        }
    }

    /// The ring can survive a power loss between two regular event commits.
    /// Compare it with the last saved baseline of that boot, never with
    /// the current boot's factory defaults.
    pub(super) fn recover_limits(&mut self, trace: &Trace) {
        let mut baseline = self.progress.limits.clone();
        for frame in &trace.frames {
            for limit in &frame.limits {
                if let Some(change) = update(
                    &mut baseline,
                    &trace.boot,
                    frame.at_ms,
                    limit,
                    Reading::Recovered,
                ) {
                    self.report_change(&limit.name, change);
                }
            }
        }
        if trace.boot == self.boot {
            self.progress.limits = baseline;
        }
    }

    fn report_change(&mut self, name: &str, change: LimitChange) {
        let near = |event: &Event| event.at_ms >= change.observed_ms.saturating_sub(NEAR_MS);
        let mut recent = self
            .log
            .events()
            .iter()
            .rev()
            .take_while(|it| near(&it.event));
        let duplicate = recent.find_map(|it| {
            let known = it.event.limit_change.as_ref()?;
            let same_reading = if known.source == change.source {
                known.id == change.id && known.observed_ms == change.observed_ms
            } else {
                known.observed_ms.abs_diff(change.observed_ms) <= NEAR_MS.unsigned_abs()
                    && journal::slot(&it.event.subject) == journal::slot(name)
            };
            let same = same_reading
                && (known.boot.is_empty() || known.boot == change.boot)
                && same_watts(known.before_w, change.before_w)
                && same_watts(known.after_w, change.after_w);
            same.then_some((it.number, known.source == DIRECT))
        });
        if duplicate.is_some_and(|(_, direct)| direct || change.source == JOURNAL) {
            return;
        }
        let mut event = Event::new(change.observed_ms, name, "");
        event.limit_change = Some(change);
        describe(&mut event, &self.limit_hints);
        if let Some((number, _)) = duplicate {
            // Keep the event order and number when a direct reading arrives
            // after the coarser journal observation.
            self.log.change(number, |old| {
                event.at_ms = old.at_ms;
                event.last_ms = old.last_ms;
                *old = event;
            });
        } else {
            self.log.add(EventKind::PowerLimit, event);
        }
    }
}

fn describe(event: &mut Event, hints: &[Hint]) {
    let Some(change) = event.limit_change.as_ref() else {
        return;
    };
    let (before, after) = (change.before_w, change.after_w);
    let hint = hints
        .iter()
        .filter(|it| it.matches(&event.subject, change))
        .max_by_key(|it| {
            (
                it.kind,
                std::cmp::Reverse(it.at_ms.abs_diff(change.observed_ms)),
            )
        });
    let context = hint.map_or("cause unknown", |it| it.label);
    let delta = ((after - before) * 1e6).round() / 1e6;
    event.summary = format!("{before} W → {after} W ({delta:+} W) · {context}");
    let identity = if change.source == JOURNAL {
        format!("Journal · {} · identified by position", event.subject)
    } else {
        format!("Sensor · {} · {}", change.id, event.subject)
    };
    let gap = change.observed_ms.saturating_sub(change.previous_ms);
    let interval = if gap < 60_000 {
        format!("{gap} ms")
    } else {
        span_words(gap / 1_000)
    };
    let timing = hint.map(|hint| (hint, hint.at_ms.saturating_sub(change.observed_ms)));
    event.lines.clear();
    event.add_line(&identity);
    event.add_line(&format!(
        "Readings {interval} apart · exact time of change unknown"
    ));
    if let Some((hint, offset)) = timing {
        event.add_line(&format!(
            "{offset:+} ms from new reading · {} · cause unconfirmed",
            hint.detail
        ));
    }
}
