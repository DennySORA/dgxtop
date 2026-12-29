//! Cross-check stops on this machine, including ones predating the fast recorder.
//!
//! A reset after a reported hang can itself increment a drive's unsafe shutdown
//! counter. Keep it apart from abrupt stops throughout the comparison.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::clues::{
    END_MS, HOT_CPU_C, HOT_GPU_C, LARGE_JUMP_W, is_off, nominal_volts, power_losses_of,
};
use super::figures::BUSY_PERCENT;
use super::{EventKind, Logged};
use crate::metric::Metric;

/// These prefixes also identify the type of stop in existing event files.
pub const AFTER_HANG: &str = "restarted after a standstill";
pub const AFTER_CRASH: &str = "restarted after a kernel crash";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Ending {
    Abrupt,
    AfterHang,
    AfterKernelCrash,
}

impl Ending {
    fn of(summary: &str) -> Self {
        if summary.starts_with(AFTER_HANG) {
            Self::AfterHang
        } else if summary.starts_with(AFTER_CRASH) {
            Self::AfterKernelCrash
        } else {
            Self::Abrupt
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Abrupt => "abrupt",
            Self::AfterHang => "after a hang",
            Self::AfterKernelCrash => "after a kernel crash",
        }
    }
}

/// One maximum per stop. CPU packages and GPUs are never summed across
/// asynchronous maxima. Only the recorder's total counts as a combined load.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Readings {
    peaks: BTreeMap<&'static str, f64>,
    signals: BTreeMap<String, bool>,
}

impl Readings {
    fn take(&mut self, name: &'static str, value: f64) {
        if value.is_finite() {
            let high = self.peaks.entry(name).or_insert(value);
            *high = high.max(value);
        }
    }

    fn signal(&mut self, name: String, found: bool) {
        *self.signals.entry(name).or_default() |= found;
    }

    fn reading(&mut self, part: &str, metric: Metric, value: f64) {
        if !value.is_finite() {
            return;
        }
        match metric {
            Metric::CpuUtilizationTotal => {
                self.signal(format!("CPU ≥{BUSY_PERCENT}%"), value >= BUSY_PERCENT);
            }
            Metric::GpuUtilizationCompute => {
                self.signal(format!("GPU ≥{BUSY_PERCENT}%"), value >= BUSY_PERCENT);
            }
            Metric::GpuPowerJump => {
                self.signal(format!("GPU rise ≥{LARGE_JUMP_W} W"), value >= LARGE_JUMP_W);
            }
            Metric::CpuTemperaturePackage => {
                self.signal(format!("CPU ≥{HOT_CPU_C} °C"), value >= HOT_CPU_C);
            }
            Metric::GpuTemperature => {
                self.signal(format!("GPU ≥{HOT_GPU_C} °C"), value >= HOT_GPU_C);
            }
            Metric::BoardVoltage if nominal_volts(part).is_some() => {
                self.signal("rail warning".to_owned(), is_off(part, value));
            }
            _ => {}
        }
        let name = match metric {
            Metric::HostPowerTotal => "CPU + GPUs (W)",
            Metric::CpuPowerPackage => "CPU package (W)",
            Metric::GpuPowerPeak => "GPU peak (W)",
            Metric::GpuPowerDraw => "GPU draw (W)",
            Metric::GpuPowerJump => "GPU rise in 100 ms (W)",
            Metric::CpuUtilizationTotal => "CPU load (%)",
            Metric::GpuUtilizationCompute => "GPU load (%)",
            Metric::CpuTemperaturePackage => "CPU (°C)",
            Metric::GpuTemperature => "GPU (°C)",
            Metric::SocTemperature => "SoC (°C)",
            _ => return,
        };
        self.take(name, value);
    }

    fn fast(&mut self, trace: &super::power::Trace, start_ms: i64) {
        for ((_, gpu), watts) in trace.watts_since(start_ms) {
            if watts.count == 0 {
                continue;
            }
            let (peak, rise) = if gpu.is_some() {
                ("Fast GPU peak (W)", "Fast GPU rise in 100 ms (W)")
            } else {
                ("Fast CPU peak (W)", "Fast CPU rise in 100 ms (W)")
            };
            self.take(peak, watts.peak);
            if watts.has_pair {
                self.take(rise, watts.rise);
                if gpu.is_some() {
                    self.signal(
                        format!("GPU rise ≥{LARGE_JUMP_W} W"),
                        watts.rise >= LARGE_JUMP_W,
                    );
                }
            }
        }
        let mut rails = trace
            .frames
            .iter()
            .filter(|frame| frame.at_ms >= start_ms)
            .flat_map(|frame| &frame.rails)
            .peekable();
        if rails.peek().is_some() {
            self.signal(
                "rail warning".to_owned(),
                rails.any(super::power::Rail::warning),
            );
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Stop {
    number: i64,
    at_ms: i64,
    ending: Ending,
    drive_power_loss: Option<bool>,
    readings: Readings,
    programs: BTreeSet<String>,
    last_limit_changes: Vec<String>,
}

impl Stop {
    fn of(logged: &Logged) -> Self {
        let event = &logged.event;
        // The last fast sample can be later than the final journal line.
        let last = event.power.as_ref().and_then(|trace| trace.frames.last());
        let end_ms = last.map_or(event.at_ms, |frame| frame.at_ms.max(event.at_ms));
        let from_ms = end_ms.saturating_sub(END_MS);
        let end = from_ms..=end_ms;
        let mut readings = Readings::default();
        let mut programs = BTreeSet::new();
        if let Some(record) = &event.record {
            for (_, row) in record.rows.iter().rev().filter(|(at, _)| end.contains(at)) {
                for (column, value) in record.columns.iter().zip(row) {
                    if let Some(value) = value {
                        readings.reading(&column.part, column.metric, f64::from(*value));
                    }
                }
            }
            // The program list comes from the last full snapshot. Multiple
            // PIDs of the same program in one snapshot count as one sighting.
            programs.extend(record.programs.iter().filter_map(|line| program(line)));
        }
        if let Some(trace) = &event.power {
            readings.fast(trace, from_ms);
        }
        Self {
            number: logged.number,
            at_ms: event.at_ms,
            ending: Ending::of(&event.summary),
            drive_power_loss: power_losses_of(&event.clues).map(|count| count > 0),
            readings,
            programs,
            last_limit_changes: Vec::new(),
        }
    }
}

/// "video worker 42 · CPU 120 % · GPU 0 45 %" becomes "video worker".
fn program(line: &str) -> Option<String> {
    let name = line.split(" · ").next()?.trim();
    let name = match name.rsplit_once(' ') {
        Some((prefix, pid)) if pid.parse::<u32>().is_ok() => prefix.trim_end(),
        _ => name,
    };
    (!name.is_empty()).then(|| name.to_owned())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Range {
    measured: usize,
    low: f64,
    high: f64,
    highest_event: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Occurrences {
    measured: usize,
    events: Vec<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Group {
    stops: usize,
    with_readings: usize,
    with_drive_counters: usize,
    with_power_loss: usize,
    with_program_list: usize,
    signals: BTreeMap<String, Occurrences>,
    program_events: BTreeMap<String, Vec<i64>>,
    peak_ranges: BTreeMap<&'static str, Range>,
}

impl Group {
    fn take(&mut self, stop: &Stop) {
        self.stops += 1;
        self.with_readings += usize::from(!stop.readings.peaks.is_empty());
        self.with_program_list += usize::from(!stop.programs.is_empty());
        if let Some(lost) = stop.drive_power_loss {
            self.with_drive_counters += 1;
            self.with_power_loss += usize::from(lost);
        }
        for program in &stop.programs {
            let seen = self.program_events.entry(program.clone()).or_default();
            seen.push(stop.number);
        }
        for (name, found) in &stop.readings.signals {
            let signal = self.signals.entry(name.clone()).or_default();
            signal.measured += 1;
            if *found {
                signal.events.push(stop.number);
            }
        }
        for (&name, &value) in &stop.readings.peaks {
            let range = self.peak_ranges.entry(name).or_insert(Range {
                measured: 0,
                low: value,
                high: value,
                highest_event: stop.number,
            });
            range.measured += 1;
            range.low = range.low.min(value);
            if value > range.high {
                range.high = value;
                range.highest_event = stop.number;
            }
        }
    }

    fn programs(&self) -> Compared {
        let known = self.with_program_list;
        if known < 2 {
            let told = format!("{known}/{} · need two to compare", self.stops);
            return Compared::missing("Program lists", told);
        }
        let mut repeated: Vec<_> = self
            .program_events
            .iter()
            .filter(|(_, ids)| ids.len() > 1)
            .collect();
        repeated.sort_by_key(|(_, ids)| Reverse(ids.len()));
        if repeated.is_empty() {
            let told = format!("none repeated across {known} recorded lists");
            return Compared::known("Programs", told);
        }
        let names = repeated
            .into_iter()
            .map(|(name, ids)| format!("{name} {}/{known}", ids.len()));
        Compared::known("Programs seen again", names.collect::<Vec<_>>().join(", "))
    }

    fn compared(&self, selected: &Stop) -> Vec<Compared> {
        let power = format!(
            "{} yes · {} no · {} unknown",
            self.with_power_loss,
            self.with_drive_counters - self.with_power_loss,
            self.stops - self.with_drive_counters
        );
        let mut lines = vec![Compared {
            is_known: self.with_drive_counters > 0,
            ..Compared::known("Drive power loss", power)
        }];
        if selected.ending != Ending::Abrupt && self.with_power_loss > 0 {
            let told = "a forced restart can raise it too";
            lines.push(Compared::known("Drive counter", told));
        }
        let limits = selected.last_limit_changes.iter();
        lines.extend(limits.map(|line| Compared::known("Limit change", line)));
        let has_pattern = self.with_readings > 1;
        let readings = format!(
            "{}/{} with readings · peaks across devices",
            self.with_readings, self.stops
        );
        lines.extend([
            self.programs(),
            Compared {
                is_known: has_pattern,
                ..Compared::known("Last 30 s", readings)
            },
        ]);
        if !has_pattern {
            let told = "too few recorded stops to tell";
            lines.push(Compared::missing("Load pattern", told));
            return lines;
        }
        let mut recurring = Vec::new();
        for (signal, seen) in &self.signals {
            if seen.events.len() > 1 {
                recurring.push(format!("{signal} {}/{}", seen.events.len(), seen.measured));
            }
        }
        if !recurring.is_empty() {
            lines.push(Compared::known(
                "Repeated where measured",
                recurring.join(" · "),
            ));
        }
        for (name, range) in &self.peak_ranges {
            let this = selected
                .readings
                .peaks
                .get(name)
                .map_or_else(|| "unknown".to_owned(), |v| format!("{v:.0}"));
            let Range {
                measured,
                low,
                high,
                highest_event,
            } = range;
            let span = if *measured == 1 {
                format!("only #{highest_event} recorded {high:.0}")
            } else {
                format!("{low:.0}–{high:.0} over {measured} stops · max #{highest_event}")
            };
            lines.push(Compared::known(*name, format!("{this} here · {span}")));
        }
        lines
    }
}

/// One line of a comparison: what was looked at, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compared {
    pub what: String,
    pub told: String,
    /// There was something to compare. A line without that says what is
    /// missing, which whoever reads an export has to know.
    pub is_known: bool,
}

impl Compared {
    fn known(what: impl Into<String>, told: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            told: told.into(),
            is_known: true,
        }
    }

    fn missing(what: impl Into<String>, told: impl Into<String>) -> Self {
        Self {
            is_known: false,
            ..Self::known(what, told)
        }
    }
}

/// Compute once per event view, never on each terminal frame. The individual
/// summaries let an exported comparison be checked against its source numbers.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct History {
    groups: BTreeMap<Ending, Group>,
    stops: Vec<Stop>,
}

impl History {
    #[must_use]
    pub fn of(events: &[Logged]) -> Self {
        let mut history = Self::default();
        for event in events {
            history.take(event);
        }
        history.with_limits(events)
    }

    /// Also used by the incident exporter, which reads one stop at a time.
    pub fn take(&mut self, logged: &Logged) {
        if logged.kind == EventKind::SuddenStop {
            let stop = Stop::of(logged);
            self.stops.push(stop);
        }
    }

    /// Attach changes between boot boundaries. A CLI read needs only the
    /// boundary times and the limit events once it has folded each trace.
    #[must_use]
    pub fn with_limits(mut self, events: &[Logged]) -> Self {
        if self.stops.is_empty() {
            return self;
        }
        self.groups.clear();
        let mut markers: Vec<_> = events
            .iter()
            .filter(|it| {
                matches!(
                    it.kind,
                    EventKind::Restart | EventKind::SuddenStop | EventKind::PowerLimit
                )
            })
            .collect();
        markers.sort_unstable_by_key(|it| (it.event.at_ms, it.number));
        self.stops.sort_unstable_by_key(|it| (it.at_ms, it.number));
        let mut stops = self.stops.iter_mut();
        let mut start = 0;
        for (index, marker) in markers.iter().enumerate() {
            if marker.kind == EventKind::PowerLimit {
                continue;
            }
            if marker.kind == EventKind::SuddenStop
                && let Some(stop) = stops.next()
            {
                stop.last_limit_changes =
                    super::limits_before::lines(&markers[start..index], marker);
                self.groups.entry(stop.ending).or_default().take(stop);
            }
            start = index;
        }
        self.stops.reverse();
        self
    }

    /// All of [`Self::compared`] in words: `Drive power loss: 1 yes · …`.
    #[must_use]
    pub fn lines(&self, selected: &Logged) -> Vec<String> {
        let compared = self.compared(selected).into_iter();
        compared
            .map(|Compared { what, told, .. }| format!("{what}: {told}"))
            .collect()
    }

    /// The group containing this stop. The group total includes this event.
    #[must_use]
    pub fn compared(&self, selected: &Logged) -> Vec<Compared> {
        if selected.kind != EventKind::SuddenStop {
            return Vec::new();
        }
        let Some(stop) = self.stops.iter().find(|it| it.number == selected.number) else {
            return Vec::new();
        };
        let Some(group) = self.groups.get(&stop.ending) else {
            return Vec::new();
        };
        let kinds = self
            .groups
            .iter()
            .map(|(kind, group)| format!("{} {}", group.stops, kind.label()));
        let total = self.stops.len();
        let kinds = kinds.collect::<Vec<_>>().join(" · ");
        let own = format!(
            "the {} {} ones, #{} among them",
            group.stops,
            stop.ending.label(),
            stop.number
        );
        let mut lines = vec![
            Compared {
                is_known: total > 1,
                ..Compared::known("Stops", format!("{total} on record · {kinds}"))
            },
            Compared {
                is_known: self.groups.len() > 1,
                ..Compared::known("Compared with", own)
            },
        ];
        lines.extend(group.compared(stop));
        lines
    }
}
