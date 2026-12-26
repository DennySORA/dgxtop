//! What needs the owner (D-176), for the one line that every view keeps for
//! it: a history that is not kept, a GPU in trouble, a job that may hang and
//! what runs full. What is normal is not told, however often it happens.

use std::cmp::Reverse;

use dgxtop_core::clock::NANOS_PER_MILLI;
use dgxtop_core::event::clues::suspects;
use dgxtop_core::event::trace::Trace;
use dgxtop_core::event::{EventKind, Logged};
use dgxtop_core::gpu_error::{GpuError, ReportedError, gpu_error};
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::{Alert, DiskHistory, Severity};

use super::Moment;
use super::gpus::label_of;
use super::labels::{label_text, note_text};
use crate::watch::{Brake, BrakeCause, Filling, Rest, Room};

const MAX_ALERTS: usize = 8;
/// What the driver reports of an error it has no number for.
const UNKNOWN_ERROR: u16 = 999;
/// An event is told for an hour after it, or after the machine was back.
const EVENT_TOLD_MS: i64 = 3_600_000;
/// The kernel tells of a standstill at least this often while it lasts.
const GOES_ON_MS: i64 = 3 * 60_000;
/// A stop so soon after the last word of a standstill ended it.
const ENDED_BY_MS: i64 = 5 * 60_000;
const GIB: f64 = 1_073_741_824.0;
/// With less time left it is urgent.
const URGENT_MINUTES: f64 = 60.0;

/// The most serious first.
pub(super) fn alerts(moment: &Moment<'_>) -> Vec<Alert> {
    let watched = moment.watched;
    let mut alerts = Vec::new();
    if let DiskHistory::Failed(why) = moment.disk_history {
        let text = note_text(&format!("history is not saved: {why}"));
        alerts.push(alert(Severity::Error, text, "history".to_owned()));
    }
    let errors = watched.errors.iter();
    alerts.extend(errors.map(|error| error_alert(moment, error)));
    let brakes = watched.brakes.iter();
    alerts.extend(brakes.map(|brake| brake_alert(moment, brake)));
    let rests = watched.rests.iter();
    alerts.extend(rests.map(|rest| rest_alert(moment, rest)));
    let filling = watched.filling.iter();
    alerts.extend(filling.map(|filling| filling_alert(moment, filling)));
    alerts.extend(event_alerts(moment));
    alerts.sort_by_key(|alert| Reverse(alert.severity));
    alerts.truncate(MAX_ALERTS);
    alerts
}

const fn alert(severity: Severity, text: String, subject: String) -> Alert {
    Alert {
        severity,
        text,
        subject,
        run: None,
    }
}

/// What went badly wrong with the machine within the last hour (D-177). The
/// driver's errors of a GPU are told above.
fn event_alerts(moment: &Moment<'_>) -> impl Iterator<Item = Alert> {
    let now_ns = moment.present.utc_ns_of(moment.now_ns);
    let since_ms = now_ns / NANOS_PER_MILLI.cast_signed() - EVENT_TOLD_MS;
    let events = &moment.events.events;
    let new = events.iter().filter(move |logged| {
        let kind = logged.kind;
        let is_told_with_the_standstill = kind == EventKind::SuddenStop
            && events
                .iter()
                .any(|it| stop_after(events, it).is_some_and(|stop| stop.number == logged.number));
        kind.is_serious()
            && kind != EventKind::GpuFailure
            && logged.event.last_ms >= since_ms
            && !is_told_with_the_standstill
    });
    new.map(|logged| event_alert(moment, logged))
}

const fn is_standstill(kind: EventKind) -> bool {
    matches!(kind, EventKind::Lockup | EventKind::KernelCrash)
}

/// The restart that ended a standstill or a crash.
fn stop_after<'a>(events: &'a [Logged], incident: &Logged) -> Option<&'a Logged> {
    let mut stops = events.iter().filter(|it| it.kind == EventKind::SuddenStop);
    let since = |stop: &Logged| stop.event.at_ms - incident.event.last_ms;
    let stop = stops.find(|stop| (0..=ENDED_BY_MS).contains(&since(stop)));
    stop.filter(|_| is_standstill(incident.kind))
}

/// `NVIDIA's driver hangs since 16:32 · restart the machine · see System`
fn standstill_words(moment: &Moment<'_>, logged: &Logged, trace: &Trace) -> String {
    let event = &logged.event;
    let at = |ms: i64| moment.time_of_day(ms * NANOS_PER_MILLI.cast_signed());
    let (owner, since) = (label_text(&trace.owner()), at(event.at_ms));
    let is_crash = logged.kind == EventKind::KernelCrash;
    if let Some(stop) = stop_after(&moment.events.events, logged) {
        let what = if is_crash { "failed" } else { "hung" };
        let back = at(stop.event.last_ms);
        return format!("{owner} {what} at {since}, back since {back} · see System");
    }
    let now_ms = moment.present.utc_ns_of(moment.now_ns) / NANOS_PER_MILLI.cast_signed();
    if is_crash {
        format!("the kernel crashed at {since} in {owner} · see System")
    } else if now_ms - event.last_ms > GOES_ON_MS {
        format!(
            "{owner} hung from {since} to {} · see System",
            at(event.last_ms)
        )
    } else if trace.is_of_nvidia() {
        format!("{owner} hangs since {since} · restart the machine · see System")
    } else {
        format!("{owner} hangs since {since} · see System")
    }
}

/// `the machine stopped suddenly at 12:30 · suspect: power supply`
fn trouble_words(moment: &Moment<'_>, logged: &Logged) -> String {
    let event = &logged.event;
    let at = |ms: i64| moment.time_of_day(ms * NANOS_PER_MILLI.cast_signed());
    if logged.kind != EventKind::SuddenStop {
        let (title, what) = (logged.kind.title(), label_text(&event.subject));
        return format!("{title}: {what} · {} · see System", at(event.last_ms));
    }
    let suspect = suspects(&event.clues).first().map(|(part, _)| part.words());
    let suspect = suspect.map(|part| format!(" · suspect: {part}"));
    format!(
        "the machine stopped suddenly at {}{}",
        at(event.at_ms),
        suspect.unwrap_or_default()
    )
}

fn event_alert(moment: &Moment<'_>, logged: &Logged) -> Alert {
    let trace = logged.event.trace.as_ref();
    let trace = trace.filter(|_| is_standstill(logged.kind));
    let text = trace.map_or_else(
        || trouble_words(moment, logged),
        |trace| standstill_words(moment, logged, trace),
    );
    let subject = format!("event:{}", logged.number);
    alert(Severity::Error, text, subject)
}

/// `GPU 0: it is gone from the PCIe bus (Xid 79) · check the card and its
/// power · 14:02`; a program's own fault is told with that program.
fn error_alert(moment: &Moment<'_>, error: &ReportedError) -> Alert {
    let ReportedError { gpu, label, .. } = error;
    let at = moment.time_of_day(moment.present.utc_ns_of(error.at_ns));
    let (severity, text) = match (gpu_error(error.code), error.code) {
        (Some(GpuError::OfGpu(what, remedy)), code) => {
            let helps = remedy.words();
            let text = format!("{label}: {what} (Xid {code}) · {helps} · {at}");
            (Severity::Error, text)
        }
        (_, UNKNOWN_ERROR) => {
            let text = format!("{label}: its driver reported an unknown error · {at}");
            (Severity::Warning, text)
        }
        (_, code) => {
            let text = format!(
                "{label}: its driver reported Xid {code}, which NVIDIA's list explains · {at}"
            );
            (Severity::Warning, text)
        }
    };
    alert(severity, text, format!("error:{gpu}:{}", error.at_ns))
}

/// `GPU 0 is slowed by heat: 91 °C, 1500 of 3090 MHz · check its cooling`
fn brake_alert(moment: &Moment<'_>, brake: &Brake) -> Alert {
    let gpu = label_of(moment.snapshot, &brake.gpu);
    let (by, helps) = match brake.cause {
        BrakeCause::Heat => ("heat", "check its cooling"),
        BrakeCause::PowerSupply => ("the power supply", "check it and its cables"),
        BrakeCause::Protection => ("its own protection", "check its cooling and power"),
    };
    let degrees = brake.temperature_c.filter(|_| {
        // What the temperature says of the others would only mislead.
        brake.cause == BrakeCause::Heat
    });
    let clock = brake.clock_mhz;
    let figures: Vec<String> = [
        degrees.map(|celsius| format!("{celsius:.0} °C")),
        clock.map(|(now, maximum)| format!("{now:.0} of {maximum:.0} MHz")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let figures = if figures.is_empty() {
        String::new()
    } else {
        format!(": {}", figures.join(", "))
    };
    let text = format!("{gpu} is slowed by {by}{figures} · {helps}");
    let subject = format!("brake:{}:{:?}", brake.gpu, brake.cause);
    alert(Severity::Error, text, subject)
}

/// `python 4242 rests since 14:02 and still holds 14.2 GiB · it may hang`
fn rest_alert(moment: &Moment<'_>, rest: &Rest) -> Alert {
    let ProcessKey { pid, .. } = rest.process;
    let name = label_text(&rest.name);
    let since = moment.time_of_day(moment.present.utc_ns_of(rest.since_ns));
    let held = rest.memory_bytes.to_f64_lossy() / GIB;
    let text =
        format!("{name} {pid} rests since {since} and still holds {held:.1} GiB · it may hang");
    Alert {
        run: Some(rest.process.clone()),
        ..alert(
            Severity::Warning,
            text,
            format!("rest:{pid}:{}", rest.since_ns),
        )
    }
}

/// `RAM is full in about 2 h at this pace`
fn filling_alert(moment: &Moment<'_>, filling: &Filling) -> Alert {
    let entity = &filling.series.entity;
    let what = match filling.room {
        Room::Ram => "RAM".to_owned(),
        Room::GpuMemory => format!("the memory of {}", label_of(moment.snapshot, entity)),
        Room::FileSystem => {
            let mounted = moment.snapshot.entity(entity);
            mounted.map_or_else(|| "a disk".to_owned(), |mounted| label_text(&mounted.name))
        }
    };
    let minutes = filling.minutes_left;
    let left = if minutes < 90.0 {
        format!("{:.0} min", (minutes / 5.0).ceil() * 5.0)
    } else {
        format!("{:.0} h", minutes / 60.0)
    };
    let severity = if minutes < URGENT_MINUTES {
        Severity::Error
    } else {
        Severity::Warning
    };
    let text = format!("{what} is full in about {left} at this pace");
    alert(
        severity,
        text,
        format!("filling:{entity}:{}", filling.since_ns),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::entity::{Entity, EntityKind, MEMORY, SCOPE_HOST, attributes};
    use dgxtop_core::event::clues::{Clue, Part};
    use dgxtop_core::event::{Event, EventsView};
    use dgxtop_core::identity::Series;
    use dgxtop_core::metric::Metric;
    use dgxtop_core::reading::AdapterId;
    use dgxtop_core::testing::{add, test_process_key};
    use dgxtop_core::view::{ReaderState, ReaderStatus};

    use super::*;
    use crate::presentation::testkit::Stage;

    const GPU: &str = "gpu:GPU-aaaa1111";
    const MINUTE_NS: u64 = 60_000_000_000;
    /// What fits beside the keys of a 136-column terminal.
    const BESIDE_THE_KEYS: usize = 72;

    /// Half a minute after [`MINUTE_NS`], which was at 15:12.
    fn stage() -> Stage {
        let mut stage = Stage::new();
        let gpu = Entity::new(GPU, EntityKind::Gpu, "NVIDIA GB10");
        add(&mut stage.snapshot, gpu.with(attributes::NVML_INDEX, "0"));
        stage
    }

    fn told(stage: &Stage) -> Vec<(Severity, String)> {
        let alerts = alerts(&stage.moment()).into_iter();
        alerts.map(|alert| (alert.severity, alert.text)).collect()
    }

    #[test]
    fn nothing_is_told_of_a_host_that_is_well() {
        assert_eq!(told(&stage()), []);
    }

    /// The header names a reader in trouble.
    #[test]
    fn a_history_that_is_not_kept_is_told_and_a_reader_that_starts_again_is_not() {
        let mut stage = stage();
        stage.disk_history = DiskHistory::Failed("disk full".to_owned());
        stage.readers = vec![ReaderStatus {
            state: ReaderState::Restarting,
            ..ReaderStatus::starting(AdapterId::Hwmon)
        }];
        let lost = "history is not saved: disk full".to_owned();
        assert_eq!(told(&stage), [(Severity::Error, lost)]);
    }

    fn error(code: u16) -> Alert {
        let error = ReportedError {
            gpu: GPU.into(),
            label: "GPU 0".to_owned(),
            code,
            at_ns: MINUTE_NS,
        };
        error_alert(&stage().moment(), &error)
    }

    #[test]
    fn an_error_says_what_it_means_and_what_helps() {
        let gone = error(79);
        assert_eq!(gone.severity, Severity::Error);
        assert_eq!(
            gone.text,
            "GPU 0: it is gone from the PCIe bus (Xid 79) · check the card and its power · 15:12"
        );
        assert_eq!(error(123).severity, Severity::Warning);
        assert_eq!(
            error(999).text,
            "GPU 0: its driver reported an unknown error · 15:12"
        );
    }

    #[test]
    fn a_brake_says_what_slows_the_gpu_and_what_to_check() {
        let brake = |cause, clock_mhz| {
            let brake = Brake {
                gpu: GPU.into(),
                cause,
                clock_mhz,
                temperature_c: Some(91.0),
            };
            brake_alert(&stage().moment(), &brake)
        };
        let heat = brake(BrakeCause::Heat, Some((1_500.0, 3_090.0)));
        assert_eq!(
            heat.text,
            "GPU 0 is slowed by heat: 91 °C, 1500 of 3090 MHz · check its cooling"
        );
        let supply = brake(BrakeCause::PowerSupply, None);
        assert_eq!(
            supply.text,
            "GPU 0 is slowed by the power supply · check it and its cables"
        );
        assert!(heat.text.chars().count() <= BESIDE_THE_KEYS);
        assert_ne!(heat.subject, supply.subject, "hidden each by itself");
    }

    #[test]
    fn a_rest_leads_to_its_run() {
        let rest = Rest {
            process: test_process_key(4242),
            name: "python".to_owned(),
            since_ns: MINUTE_NS,
            memory_bytes: 15 << 30,
        };
        let told = rest_alert(&stage().moment(), &rest);
        assert_eq!(
            told.text,
            "python 4242 rests since 15:12 and still holds 15.0 GiB · it may hang"
        );
        assert!(told.text.chars().count() <= BESIDE_THE_KEYS);
        assert_eq!(told.run, Some(rest.process));
    }

    #[test]
    fn a_room_that_runs_full_says_which_and_when() {
        let filling = |room, entity: &str, minutes_left| {
            let filling = Filling {
                room,
                series: Series::new(Metric::MemoryAvailable, entity, SCOPE_HOST),
                since_ns: MINUTE_NS,
                minutes_left,
            };
            let alert = filling_alert(&stage().moment(), &filling);
            assert!(alert.text.chars().count() <= BESIDE_THE_KEYS);
            (alert.severity, alert.text)
        };
        let ram = "RAM is full in about 2 h at this pace".to_owned();
        assert_eq!(filling(Room::Ram, MEMORY, 131.0), (Severity::Warning, ram));
        let gpu = "the memory of GPU 0 is full in about 45 min at this pace".to_owned();
        assert_eq!(filling(Room::GpuMemory, GPU, 41.0), (Severity::Error, gpu));
    }

    #[test]
    fn a_sudden_stop_is_told_for_an_hour_and_what_is_minor_never() {
        let mut stage = stage();
        let utc_ns = stage.moment().present.utc_ns_of(stage.moment().now_ns);
        let present_ms = utc_ns / NANOS_PER_MILLI.cast_signed();
        let logged = |kind, minutes: i64| {
            let mut event = Event::new(present_ms - minutes * 60_000, "nvme0", "it");
            event.clues = vec![Clue {
                seen: String::new(),
                weighs: vec![(Part::PowerSupply, 2)],
            }];
            Logged {
                number: minutes,
                kind,
                event,
            }
        };
        let events = vec![
            logged(EventKind::ProgramCrash, 1),
            logged(EventKind::SuddenStop, 12),
            logged(EventKind::DriveError, 90),
        ];
        stage.events = Arc::new(EventsView::new(events, None, true));
        let text = "the machine stopped suddenly at 15:01 · suspect: power supply".to_owned();
        assert_eq!(told(&stage), [(Severity::Error, text)]);
    }

    /// While it hangs it says what helps; the restart that ended it is no
    /// second trouble.
    #[test]
    fn a_driver_that_hangs_is_told_until_after_the_restart() {
        let mut stage = stage();
        let utc_ns = stage.moment().present.utc_ns_of(stage.moment().now_ns);
        let now_ms = utc_ns / NANOS_PER_MILLI.cast_signed();
        let logged = |kind, from: i64, to: i64| {
            let mut event = Event::new(now_ms - from * 60_000, "nvidia", "");
            event.last_ms = now_ms - to * 60_000;
            if kind == EventKind::Lockup {
                let trace = event.trace.get_or_insert_default();
                "nvidia".clone_into(&mut trace.module);
            }
            Logged {
                number: from,
                kind,
                event,
            }
        };
        let mut said = |events: Vec<Logged>| {
            stage.events = Arc::new(EventsView::new(events, None, true));
            let told = told(&stage);
            let is_short = |text: &str| text.chars().count() <= BESIDE_THE_KEYS;
            assert!(told.iter().all(|(_, text)| is_short(text)), "{told:?}");
            told.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(
            said(vec![logged(EventKind::Lockup, 12, 1)]),
            ["NVIDIA's driver hangs since 15:01 · restart the machine · see System"]
        );
        assert_eq!(
            said(vec![logged(EventKind::Lockup, 22, 9)]),
            ["NVIDIA's driver hung from 14:51 to 15:04 · see System"]
        );
        let ended = vec![
            logged(EventKind::SuddenStop, 8, 7),
            logged(EventKind::Lockup, 22, 9),
        ];
        assert_eq!(
            said(ended),
            ["NVIDIA's driver hung at 14:51, back since 15:06 · see System"]
        );
    }

    /// Whatever waits behind the first is the less serious.
    #[test]
    fn the_most_serious_comes_first() {
        let mut stage = stage();
        stage.watched.rests = vec![Rest {
            process: test_process_key(7),
            name: "train".to_owned(),
            since_ns: MINUTE_NS,
            memory_bytes: 0,
        }];
        stage.watched.brakes = vec![Brake {
            gpu: GPU.into(),
            cause: BrakeCause::Protection,
            clock_mhz: None,
            temperature_c: None,
        }];
        let severities: Vec<Severity> = told(&stage).into_iter().map(|(one, _)| one).collect();
        assert_eq!(severities, [Severity::Error, Severity::Warning]);
    }
}
