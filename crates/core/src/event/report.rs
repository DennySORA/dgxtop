//! The events as one document that explains itself (D-177): for a program
//! or a language model that never saw dgxtop.

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::clues::{Clue, suspects, verdict};
use super::comparison::History;
use super::figures::{Moment, Record, Survived};
use super::timeline::Window;
use super::{Event, EventKind, EventsView, Logged};
use crate::clock::civil_from_days;

const DAY_S: i64 = 86_400;

/// What the document is made of.
#[derive(Debug, Clone, Copy)]
pub struct Told<'a> {
    pub now_ms: i64,
    /// Local time's offset from UTC, seconds east.
    pub utc_offset_s: i32,
    pub events: &'a [Logged],
    pub survived: Survived,
    /// The black box now.
    pub moments: &'a [Moment],
    /// Why the journal cannot be read, where that is so.
    pub trouble: Option<&'a str>,
}

const GUIDE: [&str; 14] = [
    "This is what dgxtop knows of the errors of one machine. Times are local. Fields ending in _ms use Unix milliseconds.",
    "problems: each trouble once. The screen of dgxtop shows equal ones that came one after the other as one row. latest_event is the number of its event. What the kernel says at every start is only among the events.",
    "events: the latest first. times is how often it happened from at to last. lines are the system's own, without registers and other programs' stacks.",
    "trace: what the kernel's own report says: the program, the CPU it kept busy (none: it only waited), the function it was in, the stack with the nearest function first, and the programs that waited.",
    "search_for finds what others wrote of the same trouble; report_to is where the vendor takes a new report.",
    "gpu_memory_full: at how many of the times it happened the memory of a GPU was nearly full.",
    "The incident range includes six hours before the first occurrence and six hours after the last. Its export reads the stored event by number in the same state directory. Only times when dgxtop recorded this machine have samples.",
    "clues: what was seen around a stop, a standstill, a crash or an error of a driver, and how much it speaks for (+) or against (-) a part. They are hints, no proof; judge them against record and lines.",
    "record: the machine's last minutes before the event as a table. A column is named part: metric kept unit; highest and lowest are of the time since the row before.",
    "gpu.power.peak and gpu.power.jump come from the driver's samples of about 20 ms. Shorter swings and the voltages between two readings are not seen.",
    "stood_before: the most load this machine went through without stopping while dgxtop watched.",
    "stop_comparison: every retained sudden stop, grouped by whether a hang or kernel crash preceded it. Peak ranges use the last 30 s. Missing readings are excluded. Program names come from the last full snapshot and count once per stop. Presence alone cannot establish cause.",
    "power_trace: high-frequency readings saved around a stop. Frame times are Unix milliseconds. Each GPU sample gives Unix microseconds and watts. Per-device peaks may occur at different times.",
    "limit_change: previous and observed limits. The transition happened between the two readings. Nearby activity does not establish who changed the setting.",
];

/// The whole document.
#[must_use]
pub fn document(told: &Told<'_>) -> Value {
    let kinds = EventKind::ALL.iter().map(|kind| {
        let facts = json!({
            "title": kind.title(),
            "class": kind.class().title(),
            "meaning": kind.meaning(),
            "kept": kind.keep().words(),
        });
        (kind.id().to_owned(), facts)
    });
    let latest_first: Vec<Logged> = told.events.iter().rev().cloned().collect();
    let view = EventsView::new(latest_first, None, true);
    let problems = view.problems.iter().filter_map(|problem| {
        let latest = view.latest(problem)?;
        Some(json!({
            "kind": problem.kind.id(),
            "class": problem.kind.class().title(),
            "subject": problem.subject,
            "summary": latest.event.summary,
            "times": problem.times,
            "first": iso_time(problem.first_ms, told.utc_offset_s),
            "last": iso_time(problem.last_ms, told.utc_offset_s),
            "latest_event": latest.number,
        }))
    });
    let problems: Vec<Value> = problems.collect();
    let events = view.events.iter();
    let events = events.map(|logged| event(logged, told.utc_offset_s));
    json!({
        "how_to_read": GUIDE,
        "dgxtop": crate::VERSION,
        "written_at": iso_time(told.now_ms, told.utc_offset_s),
        "journal_trouble": told.trouble,
        "stood_before": told.survived,
        "stop_comparison": view.comparison,
        "kinds": kinds.collect::<Map<_, _>>(),
        "problems": problems,
        "events": events.collect::<Vec<_>>(),
        "last_minutes": Record::of(told.moments).map(|it| table(&it, told.utc_offset_s)),
    })
}

/// One event alone, as text to paste.
#[must_use]
pub fn event_text(logged: &Logged, utc_offset_s: i32) -> String {
    event_text_with_history(logged, utc_offset_s, &History::default())
}

/// A copied event and a CLI incident carry the same comparison as the screen.
#[must_use]
pub fn event_text_with_history(logged: &Logged, utc_offset_s: i32, history: &History) -> String {
    let mut document = event_with_history(logged, utc_offset_s, history);
    if let Some(document) = document.as_object_mut() {
        document.insert("meaning".to_owned(), logged.kind.meaning().into());
        document.insert("how_to_read".to_owned(), json!(GUIDE));
    }
    serde_json::to_string_pretty(&document).unwrap_or_default()
}

pub(super) fn event_with_history(logged: &Logged, offset_s: i32, history: &History) -> Value {
    let mut output = event(logged, offset_s);
    let comparison = history.lines(logged);
    if !comparison.is_empty() {
        output["stop_comparison"] = json!(history);
        output["comparison_notes"] = json!(comparison);
    }
    output
}

#[derive(Serialize)]
struct Suspect {
    part: &'static str,
    weight: i32,
}

pub(super) fn event(logged: &Logged, offset_s: i32) -> Value {
    let Logged {
        number,
        kind,
        event,
    } = logged;
    let Event {
        at_ms,
        last_ms,
        times,
        subject,
        summary,
        lines,
        clues,
        record,
        trace,
        versions,
        gpu_memory_full,
        limit_change,
        power,
    } = event;
    let mut told = json!({
        "number": number,
        "kind": kind.id(),
        "at": iso_time(*at_ms, offset_s),
        "last": iso_time(*last_ms, offset_s),
        "times": times,
        "subject": subject,
        "summary": summary,
        "lines": lines,
    });
    if let Some(told) = told.as_object_mut() {
        if let Some(window) = Window::of(logged) {
            let incident = json!({
                "from": iso_time(window.from_ms, offset_s),
                "to": iso_time(window.to_ms, offset_s),
                "from_ms": window.from_ms,
                "to_ms": window.to_ms,
                "export": format!("dgxtop --incident-json {number}"),
            });
            told.insert("incident".to_owned(), incident);
        }
        if let Some(trace) = trace {
            told.insert("trace".to_owned(), json!(trace));
        }
        if let Some(search) = event.search(*kind) {
            told.insert("search_for".to_owned(), json!(search));
        }
        if let Some(tracker) = event.tracker(*kind) {
            told.insert("report_to".to_owned(), json!(tracker));
        }
        if !versions.is_empty() {
            let versions = json!({"kernel": versions.kernel, "nvidia_driver": versions.driver()});
            told.insert("versions".to_owned(), versions);
        }
        if let Some(full) = gpu_memory_full {
            told.insert("gpu_memory_full".to_owned(), json!(full));
        }
        if !clues.is_empty() {
            let suspects = suspects(clues).into_iter().map(|(part, weight)| Suspect {
                part: part.words(),
                weight,
            });
            told.insert("verdict".to_owned(), json!(verdict(clues)));
            told.insert("suspects".to_owned(), json!(suspects.collect::<Vec<_>>()));
            let clues = clues.iter().map(clue);
            told.insert("clues".to_owned(), clues.collect());
        }
        if let Some(record) = record {
            told.insert("record".to_owned(), table(record, offset_s));
        }
        if let Some(change) = limit_change {
            told.insert("limit_change".to_owned(), json!(change));
        }
        if let Some(trace) = power.as_deref() {
            told.insert("power_trace".to_owned(), trace.document());
        }
    }
    told
}

fn clue(clue: &Clue) -> Value {
    let weighs = clue.weighs.iter();
    let weighs = weighs.map(|(part, weight)| (part.words().to_owned(), Value::from(*weight)));
    json!({"seen": clue.seen, "weighs": weighs.collect::<Map<_, _>>()})
}

fn table(record: &Record, offset_s: i32) -> Value {
    let columns = record.columns.iter().map(super::figures::Column::title);
    let columns = std::iter::once("time".to_owned()).chain(columns);
    let rows = record.rows.iter().map(|(at_ms, values)| {
        let time = Value::from(iso_time(*at_ms, offset_s));
        let values = values.iter().map(|value| {
            // Three digits after the point: a float's own tail is noise.
            value.map_or(Value::Null, |value| {
                json!((f64::from(value) * 1e3).round() / 1e3)
            })
        });
        std::iter::once(time).chain(values).collect::<Value>()
    });
    json!({
        "columns": columns.collect::<Vec<_>>(),
        "rows": rows.collect::<Vec<_>>(),
        "programs_at_the_end": record.programs,
        "everything_at_the_end": record.everything,
    })
}

/// `2026-12-26T12:30:18+08:00`
#[must_use]
pub fn iso_time(at_ms: i64, offset_s: i32) -> String {
    let local_s = at_ms.div_euclid(1_000) + i64::from(offset_s);
    let (year, month, day) = civil_from_days(local_s.div_euclid(DAY_S));
    let second = local_s.rem_euclid(DAY_S);
    let (hour, minute, second) = (second / 3_600, second / 60 % 60, second % 60);
    let sign = if offset_s < 0 { '-' } else { '+' };
    let offset = offset_s.unsigned_abs() / 60;
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}:{:02}",
        offset / 60,
        offset % 60
    )
}

#[cfg(test)]
mod tests {
    use super::super::figures::tests::{figure, moment};
    use super::super::figures::{Kept, Moment};
    use super::super::trace::Trace;
    use super::*;
    use crate::metric::Metric;

    #[test]
    fn a_time_says_which_zone_it_is_in() {
        assert_eq!(iso_time(0, 8 * 3_600), "1970-01-01T08:00:00+08:00");
        assert_eq!(iso_time(-1_000, -12_600), "1969-12-31T20:29:59-03:30");
    }

    #[test]
    fn a_document_explains_itself_and_holds_everything() {
        let volts = figure("+12 V", Metric::BoardVoltage, Kept::Lowest, 12.096);
        let moments: [Moment; 1] = [moment(1, vec![volts])];
        let mut stop = Event::new(2_000, "", "it stopped");
        stop.record = Record::of(&moments);
        stop.clues = vec![Clue {
            seen: "a clue".to_owned(),
            weighs: vec![(super::super::clues::Part::Cpu, 2)],
        }];
        let events = [Logged {
            number: 7,
            kind: EventKind::SuddenStop,
            event: stop,
        }];
        let told = Told {
            now_ms: 3_000,
            utc_offset_s: 0,
            events: &events,
            survived: Survived::default(),
            moments: &moments,
            trouble: None,
        };
        let document = document(&told);
        let event = &document["events"][0];
        assert_eq!(event["verdict"], "CPU");
        assert_eq!(
            event["record"]["columns"][1],
            "+12 V: board.voltage lowest V"
        );
        assert_eq!(event["record"]["rows"][0][1], 12.096);
        assert_eq!(
            document["last_minutes"]["rows"][0][0],
            "1970-01-01T00:00:01+00:00"
        );
        let kinds = document["kinds"].as_object().unwrap();
        assert_eq!(kinds.len(), EventKind::ALL.len());
        assert_eq!(document["problems"][0]["latest_event"], 7);
        let text = event_text(&events[0], 0);
        assert!(text.contains("how_to_read") && text.contains("a clue"));
    }

    #[test]
    fn a_standstill_says_where_it_was_what_to_search_and_where_to_report() {
        let mut stuck = Event::new(2_000, "nvidia", "blender is stuck");
        let mut trace = Trace::default();
        trace.step("btreeUnlink", "nvidia");
        stuck.trace = Some(trace);
        let line = "NVRM: loading NVIDIA UNIX Open Kernel Module for x86_64  620.85.02  Release";
        stuck.versions.take(line);
        let logged = Logged {
            number: 1,
            kind: EventKind::Lockup,
            event: stuck,
        };
        let told = event(&logged, 0);
        assert_eq!(told["trace"]["stack"][0], "btreeUnlink [nvidia]");
        assert_eq!(told["search_for"], "btreeUnlink nvidia");
        let tracker = told["report_to"].as_str().unwrap();
        assert!(tracker.contains("open-gpu-kernel-modules"));
        assert_eq!(told["versions"]["nvidia_driver"], "620.85.02 (open)");
    }
}
