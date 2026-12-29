//! The most recent limit transition for each device leading up to a stop.

use std::collections::BTreeMap;

use super::{EventKind, Logged, span_words};

/// Use the last recorded boot boundary. A system without that history can
/// still show the time difference, but cannot claim a common boot.
#[must_use]
pub fn lines(events: &[&Logged], selected: &Logged) -> Vec<String> {
    let end = selected.event.at_ms;
    let since = events
        .iter()
        .filter(|it| matches!(it.kind, EventKind::Restart | EventKind::SuddenStop))
        .filter(|it| it.number != selected.number && it.event.last_ms <= end)
        .map(|it| it.event.last_ms)
        .max();
    let mut latest = BTreeMap::<_, &Logged>::new();
    for &logged in events {
        let event = &logged.event;
        let Some(change) = &event.limit_change else {
            continue;
        };
        if event.at_ms > end || since.is_some_and(|start| event.at_ms < start) {
            continue;
        }
        let slot = latest.entry(&change.id).or_insert(logged);
        if slot.event.at_ms < event.at_ms {
            *slot = logged;
        }
    }
    latest
        .into_values()
        .map(|it| {
            let event = &it.event;
            let seconds = end.saturating_sub(event.at_ms) / 1_000;
            let ago = if seconds >= 48 * 3_600 {
                format!("{} h {} min", seconds / 3_600, seconds / 60 % 60)
            } else {
                span_words(seconds)
            };
            let caveat = if since.is_some() {
                ""
            } else {
                " · boot boundary unknown"
            };
            format!(
                "{} · {} · {ago} before · #{}{caveat}",
                event.subject, event.summary, it.number
            )
        })
        .collect()
}
