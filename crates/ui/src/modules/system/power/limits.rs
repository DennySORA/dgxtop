//! How near each part came to what it may draw (D-187), and what changed
//! that: a limit counts for the time that is shown, not for what it is now.

use dgxtop_core::event::power::{Limit, Trace};
use dgxtop_core::event::{EventKind, EventsView, LimitChange};
use ratatui::style::Style;
use ratatui::text::Span;

use super::{is_of, part};
use crate::format::{format_local_short, gpu_number};
use crate::modules::Show;
use crate::modules::system::events::utc_ns;
use crate::modules::system::sections::Section;
use crate::modules::system::words::Told;
use crate::theme::{Subject, ThemePalette};

const KEYS: &[&str] = &["c changes"];
/// The latest changes of a limit that are told where nothing is sampled.
const MOST_CHANGES: usize = 6;

/// What is known of the limits before now.
#[derive(Clone, Copy)]
pub(super) struct Changes<'a>(pub &'a EventsView);

impl<'a> Changes<'a> {
    /// Those of `device`, the latest first.
    fn of(self, device: &str) -> impl Iterator<Item = &'a LimitChange> {
        let events = self.0.events.iter().map(|logged| &logged.event);
        let of_it = events.filter(move |event| is_same(device, &event.subject));
        of_it.filter_map(|event| event.limit_change.as_ref())
    }

    /// The highest limit that `device` had from `from_ms` to `to_ms`; `now_w`
    /// is what it has now. What a driver begins with for a moment before it
    /// is told its limit does not count.
    pub(super) fn highest(self, device: &str, now_w: f64, (from_ms, to_ms): (i64, i64)) -> f64 {
        let first = self
            .of(device)
            .find(|change| change.observed_ms <= from_ms)
            .map(|change| change.after_w)
            .or_else(|| self.of(device).last().map(|change| change.before_w));
        let within = self.of(device);
        let within =
            within.filter(|change| change.observed_ms > from_ms && change.observed_ms <= to_ms);
        within
            .map(|change| change.after_w)
            .fold(first.unwrap_or(now_w), f64::max)
    }
}

/// How near a part came to one of its limits.
pub(super) struct Reached<'a> {
    pub limit: &'a Limit,
    /// What it was allowed in the time shown, and the most it drew.
    pub allowed_w: f64,
    pub peak_w: Option<f64>,
    /// `was 360 W until 12-29 20:38`
    pub note: Option<(&'static str, f64, &'static str, i64)>,
}

/// `GPU 0 RTX 5080  ▆▆▆▆▆▆▆░░  244 of 300 W`: how near each part came to
/// its limit, in a pane of so many `columns`.
pub(super) fn section(
    mut limits: Vec<Reached<'_>>,
    columns: u16,
    show: &Show<'_>,
) -> Option<Section> {
    let theme = show.theme;
    let mut section = titled(columns, theme);
    limits.sort_by(|left, right| left.limit.name.cmp(&right.limit.name));
    for reached in limits {
        let allowed = reached.allowed_w;
        let share = reached.peak_w.map_or(0.0, |peak| peak / allowed.max(1.0));
        let of = reached.peak_w.map(|peak| format!("{peak:.0} of "));
        let value = format!("{}{allowed:.0} W", of.unwrap_or_default());
        let name = part(whole_name(&reached.limit.name), theme);
        let level = theme.level_color(share);
        section.gauge(name, (share.min(1.0), level), value);
        if let Some((was, watts, until, at_ms)) = reached.note {
            let when = format_local_short(utc_ns(at_ms), show.model.utc_offset_s);
            section.under(vec![
                theme.aside(format!("  {was} ")),
                Span::styled(format!("{watts:.0} W"), Style::new().fg(theme.warning)),
                theme.aside(format!(" {until} {when}")),
            ]);
        }
    }
    (!section.is_empty()).then_some(section)
}

fn titled(columns: u16, theme: &ThemePalette) -> Section {
    let title = Span::styled("Power limits", theme.subject_title(Subject::Power));
    Section::new(vec![title], columns).keys(KEYS)
}

/// The limits in `trace` against its peaks, each with what it was before
/// those seconds: what came long after them says nothing of them.
pub(super) fn of_the_trace(trace: &Trace, columns: u16, show: &Show<'_>) -> Option<Section> {
    let end_ms = trace.frames.last().map_or(i64::MAX, |frame| frame.at_ms);
    let drawn = trace.drawn();
    let limits = trace.limits().into_iter().map(|limit| {
        let peak = drawn.iter().find(|drawn| is_of(limit, drawn.name));
        let mut changes = Changes(&show.model.events).of(&limit.name);
        let last = changes.find(|change| change.observed_ms <= end_ms);
        Reached {
            limit,
            allowed_w: limit.watts,
            peak_w: peak.map(|drawn| drawn.peak),
            note: last.map(|it| ("was", it.before_w, "until", it.observed_ms)),
        }
    });
    section(limits.collect(), columns, show)
}

/// Since when a limit is what it is now.
pub(super) fn since(limit: &Limit, changes: Changes<'_>) -> Option<i64> {
    changes.of(&limit.name).next().map(|it| it.observed_ms)
}

/// The last changes of any limit, all that a machine without fast samples
/// can tell of them.
pub(super) fn latest(columns: u16, show: &Show<'_>) -> Option<Section> {
    let theme = show.theme;
    let mut section = titled(columns, theme);
    let changes = show.model.events.events.iter();
    let changes = changes.filter(|it| it.kind == EventKind::PowerLimit);
    for logged in changes.take(MOST_CHANGES) {
        let event = &logged.event;
        let time = format_local_short(utc_ns(event.at_ms), show.model.utc_offset_s);
        let lead = vec![
            theme.aside(format!("{time}  ")),
            part(whole_name(&event.subject), theme),
            Span::raw("  "),
        ];
        section.told(lead, &Told::new(&event.summary, theme.text_style(), theme));
    }
    (!section.is_empty()).then_some(section)
}

/// `GPU 0 RTX 5080` of `GPU 0 RTX 5080 · 0000:01:00.0`: the slot says
/// nothing here.
fn whole_name(name: &str) -> &str {
    name.split_once(" · ").map_or(name, |(name, _)| name)
}

/// Whether two names are of one device: the system's journal knows a GPU by
/// its number, not by its slot.
fn is_same(device: &str, subject: &str) -> bool {
    let number = gpu_number(device);
    (number.is_some() && number == gpu_number(subject)) || whole_name(device) == whole_name(subject)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::event::{Event, Logged};

    use super::*;

    const DEVICE: &str = "GPU 1 · RTX 3060";

    fn change(at_ms: i64, before_w: f64, after_w: f64) -> Logged {
        let mut event = Event::new(at_ms, "GPU 1 RTX 3060", "");
        event.limit_change = Some(LimitChange {
            boot: "boot".to_owned(),
            id: "GPU 1".to_owned(),
            before_w,
            after_w,
            previous_ms: at_ms - 100,
            observed_ms: at_ms,
            source: "journal".to_owned(),
        });
        Logged {
            number: at_ms,
            kind: EventKind::PowerLimit,
            event,
        }
    }

    fn highest(changes: Vec<Logged>, time: (i64, i64)) -> f64 {
        Changes(&EventsView::new(changes, None, true)).highest(DEVICE, 100.0, time)
    }

    /// What was drawn under 170 W is not measured against the 100 W of now,
    /// nor against the 360 W that a driver starts with for a moment.
    #[test]
    fn a_limit_counts_for_the_time_shown() {
        let changes = || {
            vec![
                change(9_000, 360.0, 100.0),
                change(5_000, 100.0, 170.0),
                change(1_000, 360.0, 100.0),
            ]
        };
        for (time, watts) in [
            ((9_500, 10_000), 100.0),
            ((6_000, 10_000), 170.0),
            ((6_000, 7_000), 170.0),
            ((2_000, 4_000), 100.0),
            ((2_000, 6_000), 170.0),
            // Before the first change that is known it was what that says.
            ((0, 500), 360.0),
        ] {
            let found = highest(changes(), time);
            assert!((found - watts).abs() < f64::EPSILON, "{time:?}: {found}");
        }
        let unknown = highest(Vec::new(), (0, 10_000));
        assert!((unknown - 100.0).abs() < f64::EPSILON, "{unknown}");
    }

    #[test]
    fn a_device_is_known_with_and_without_its_slot() {
        assert!(is_same("GPU 1 RTX 3060 · 0000:05:00.0", "GPU 1 RTX 3060"));
        assert!(is_same(DEVICE, "GPU 1"));
        assert!(is_same("CPU 0 PL1", "CPU 0 PL1"));
        assert!(!is_same("CPU 0 PL1", "CPU 0 PL2"));
        assert!(!is_same(DEVICE, "GPU 0 RTX 5080"));
    }
}
