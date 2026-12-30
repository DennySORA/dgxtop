//! What the System page shows, invented: an hour of the inside of a machine,
//! the fast samples of its power, and what the recorder kept of it.

use std::sync::Arc;

use dgxtop_core::bars::SPARE_BARS;
use dgxtop_core::event::power::{Cpu, Frame, Gpu, Limit, Rail, Trace};
use dgxtop_core::event::timeline::{Playback, Timeline, Usage, Window};
use dgxtop_core::event::{Event, EventKind, LimitChange, Logged};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::Metric;
use dgxtop_core::view::{
    HistoryChartKind, HistoryChartView, HistoryView, MemoryHolder, SystemView, ViewModel,
};

use super::{EVENTS_MS, GIB, drawn, events, history_view, on};
use crate::stage::Screen;
use crate::state::{SystemPage, UiState};
use crate::views::Tab;

/// No page of the System view is as long as so many.
const MOST_PAGES: usize = 60;

/// The text of all pages of the System view as `ui` has it, from the first
/// one on.
pub(crate) fn every_page(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> String {
    let mut ui = ui.clone();
    let mut told = String::new();
    for page in 0..MOST_PAGES {
        ui.pages[Tab::System as usize] = page;
        let shown = drawn(model, &ui, size, crate::modules::system::draw);
        told.push_str(&shown.text());
        if shown.scene.pages.below == 0 {
            return told;
        }
    }
    panic!("more than {MOST_PAGES} pages at {size:?}:\n{told}");
}

/// The `page` of the System view with these readings, its first part.
pub(crate) fn system_page(
    page: SystemPage,
    (system, history): (SystemView, HistoryView),
    size: (u16, u16),
) -> Screen {
    let (mut model, mut ui) = on(Tab::System);
    ui.system.page = page;
    model.modules.system = Some(Arc::new(system));
    model.modules.history = Some(Arc::new(history));
    drawn(&model, &ui, size, crate::modules::system::draw)
}

pub(crate) const MIB: f64 = 1024.0 * 1024.0;

/// The bars at the beginning of [`system_history`] before anything was
/// recorded.
pub(crate) const NOTHING_YET: usize = 10;

/// An hour in bars of a minute of what the Load, the Machine and the Power
/// page draw, each part with one value all the time.
pub(crate) fn system_history() -> HistoryView {
    use HistoryChartKind as Kind;
    let history = history_view();
    let count = history.axis.window.count;
    let chart = |kind, subject: &str, (metric, scale_max), value: f64| HistoryChartView {
        kind,
        subject: subject.to_owned(),
        series: Series::new(metric, "part", "device"),
        unit: metric.unit(),
        scale_max,
        means: (0..count)
            .map(|bar| (bar >= SPARE_BARS + NOTHING_YET).then_some(value))
            .collect(),
        standing: Vec::new(),
        mean: Some(value),
        peak: Some(value * 1.25),
        held_s: 3_000.0,
        parts: Vec::new(),
    };
    let ram = (Metric::MemoryUsed, Some(128.0 * GIB));
    let pressure = (Metric::MemoryPressureSomeAvg10, None);
    let heat = (Metric::BoardTemperature, Some(100.0));
    let turns = (Metric::FanSpeed, None);
    let volts = (Metric::BoardVoltage, None);
    let watts = |limit| (Metric::GpuPowerDraw, limit);
    let share = (Metric::DiskBusy, Some(100.0));
    let rate = (Metric::DiskReadBps, None);
    let held = |holder, gib: f64| chart(Kind::MemoryHeld(holder), "", ram, gib * GIB);
    HistoryView {
        charts: vec![
            chart(Kind::CpuUtilization, "", share, 40.0),
            held(MemoryHolder::Kernel, 1.0),
            held(MemoryHolder::Devices, 90.0),
            held(MemoryHolder::Programs, 4.0),
            held(MemoryHolder::Shared, 1.0),
            held(MemoryHolder::Cache, 28.0),
            chart(Kind::MemoryUsed, "", ram, 80.0 * GIB),
            chart(Kind::MemoryPressureSome, "", pressure, 2.4),
            chart(Kind::MemoryPressureFull, "", pressure, 0.02),
            chart(Kind::PartTemperature, "CPU 0p", heat, 72.0),
            chart(Kind::PartTemperature, "SoC", heat, 44.0),
            chart(Kind::PartTemperature, "Wi-Fi", heat, 40.0),
            chart(Kind::PartTemperature, "nvme0n1", heat, 38.0),
            chart(Kind::FanSpeed, "fan 1", turns, 2_100.0),
            chart(Kind::DriveBusy, "nvme0n1", share, 3.0),
            chart(Kind::DiskRead, "nvme0n1", rate, 48.0 * MIB),
            chart(Kind::DiskWrite, "nvme0n1", rate, 12.0 * MIB),
            chart(Kind::NetworkReceive, "enp1s0", rate, 2.0 * MIB),
            chart(Kind::NetworkTransmit, "enp1s0", rate, 0.5 * MIB),
            chart(Kind::BoardVoltage, "+12 V", volts, 12.1),
            chart(Kind::TotalPower, "", watts(None), 180.0),
            chart(Kind::GpuPower, "GPU 0 · GB10", watts(Some(140.0)), 120.0),
        ],
        ..history
    }
}

/// [`system_history`] of a time that is over.
pub(crate) fn earlier_system_history() -> HistoryView {
    let mut history = system_history();
    history.axis.came_ns = None;
    history.axis.recorded.1 += 7_200;
    history
}

/// Thirty seconds of fast samples up to `end_ms`, a poll every 100 ms. GPU 0
/// tells something each time and rises in the middle; GPU 1 is at rest and
/// tells its watts three times only, a second apart.
pub(crate) fn samples(end_ms: i64) -> Trace {
    const POLLS: i64 = 300;
    let gpu = |name: &str, samples| Gpu {
        name: name.to_owned(),
        id: format!("0000:0{}:00.0", name.len()),
        instant: false,
        samples,
    };
    let frames = (0..POLLS).map(|poll| {
        let at_ms = end_ms - 100 * (POLLS - 1 - poll);
        let us = at_ms * 1_000;
        let is_told = [50, 60, 70].contains(&poll);
        Frame {
            at_ms,
            cpu: vec![Cpu {
                name: "CPU package 0".to_owned(),
                watts: 95.0,
                interval_ms: 100.0,
            }],
            gpu: vec![
                gpu("GPU 0", vec![(us, if poll < 150 { 60.0 } else { 240.0 })]),
                gpu(
                    "GPU 1",
                    if is_told {
                        vec![(us, 20.0)]
                    } else {
                        Vec::new()
                    },
                ),
            ],
            rails: vec![Rail {
                name: "+12 V".to_owned(),
                volts: if poll == 200 { 11.904 } else { 12.096 },
                alarm: None,
                low: Some(11.424),
                high: Some(12.576),
            }],
            limits: if poll == 0 { limits() } else { Vec::new() },
            issues: Vec::new(),
        }
    });
    Trace {
        boot: "boot".to_owned(),
        frames: frames.collect(),
    }
}

/// What a limit is called: the part, its model and its place.
pub(crate) const LIMITED: &str = "GPU 0 RTX 5080 · 0000:01:00.0";

fn limits() -> Vec<Limit> {
    let limit = |name: &str, watts| Limit {
        id: name.to_owned(),
        name: name.to_owned(),
        watts,
    };
    vec![limit(LIMITED, 300.0), limit("CPU 0 PL1", 125.0)]
}

/// Somebody lowered the limit of GPU 0 at `at_ms`, as the system's journal
/// tells of it: without the place of the GPU.
pub(crate) fn lowered_limit(number: i64, at_ms: i64) -> Logged {
    let summary = "360 W → 300 W (-60 W) · power-cap reported settings";
    let mut event = Event::new(at_ms, "GPU 0 RTX 5080", summary);
    event.limit_change = Some(LimitChange {
        boot: "boot".to_owned(),
        id: LIMITED.to_owned(),
        before_w: 360.0,
        after_w: 300.0,
        previous_ms: at_ms - 10_000,
        observed_ms: at_ms,
        source: "power-cap".to_owned(),
    });
    Logged {
        number,
        kind: EventKind::PowerLimit,
        event,
    }
}

/// `count` stops that say the same, a day apart, the latest first; their
/// numbers go down from 200.
pub(crate) fn equal_stops(count: i64) -> Vec<Logged> {
    let stops = (0..count).map(|ago| {
        let at_ms = EVENTS_MS - ago * 86_400_000;
        let seconds = 40 + ago;
        let summary = format!("no shutdown, back after {seconds} s");
        let mut event = Event::new(at_ms, "machine", summary);
        event.last_ms = at_ms + seconds * 1_000;
        Logged {
            number: 200 - ago,
            kind: EventKind::SuddenStop,
            event,
        }
    });
    stops.collect()
}

/// What the recorder kept of the five minutes before the stop of
/// [`events`], in a window that goes on for `after_ms` after it.
pub(crate) fn playback(after_ms: i64) -> Playback {
    let events = events();
    let stop = events
        .events
        .iter()
        .find(|it| it.kind == EventKind::SuddenStop);
    let record = stop.and_then(|stop| stop.event.record.clone());
    let ends = record.as_ref().and_then(|record| {
        let (first, last) = (record.rows.first()?, record.rows.last()?);
        Some((first.0, last.0))
    });
    Playback {
        window: Window {
            from_ms: EVENTS_MS - 300_000,
            to_ms: EVENTS_MS + after_ms,
        },
        count: record.as_ref().map_or(0, |record| record.rows.len()),
        record,
        gaps: 2,
        first_ms: ends.map(|(first, _)| first),
        last_ms: ends.map(|(_, last)| last),
        full_ms: ends.map(|(_, last)| last),
        trouble: None,
        usage: Some(Usage {
            file_bytes: 156 << 20,
            day_bytes: Some(2 << 20),
        }),
    }
}

/// A recorder that answers at once, whatever time it is asked for.
#[derive(Debug)]
pub(crate) struct Recorder;

impl Timeline for Recorder {
    fn now_ms(&self) -> i64 {
        EVENTS_MS + 3_600_000
    }

    fn read(&self, window: Window) -> Option<Arc<Playback>> {
        Some(Arc::new(Playback {
            window,
            ..playback(0)
        }))
    }
}
