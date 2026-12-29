//! Fine-grained power measurements. Keep the devices' native time bases:
//! a RAPL interval, NVML samples and a board poll are not simultaneous.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use super::clues::is_off;
use crate::num::ToF64Lossy;

/// Match the interval used to judge a sudden stop in the flight recorder.
pub const WINDOW_MS: i64 = super::clues::END_MS;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Cpu {
    pub name: String,
    pub watts: f64,
    /// Zero for a direct power sensor with an unknown averaging interval.
    pub interval_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Gpu {
    pub name: String,
    pub id: String,
    /// True for a direct NVML instant field when the sample stream is missing.
    #[serde(default)]
    pub instant: bool,
    /// Driver timestamps (Unix microseconds), watts. Never repeat a stale
    /// reading to fill in the space between two real samples.
    pub samples: Vec<(i64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Rail {
    pub name: String,
    pub volts: f64,
    pub alarm: Option<bool>,
    /// Alarm thresholds reported by the chip, not measured extrema.
    pub low: Option<f64>,
    pub high: Option<f64>,
}

impl Rail {
    #[must_use]
    pub fn warning(&self) -> bool {
        self.alarm == Some(true) || is_off(&self.name, self.volts)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Limit {
    pub id: String,
    pub name: String,
    pub watts: f64,
}

/// One independent poll, with no inferred values for absent sensors.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    pub at_ms: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cpu: Vec<Cpu>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gpu: Vec<Gpu>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rails: Vec<Rail>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<Limit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Trace {
    pub boot: String,
    pub frames: Vec<Frame>,
}

/// A jump is between actual measurements within 100 ms, even across polls.
#[derive(Debug, Default)]
pub(super) struct Watts {
    lows: VecDeque<(i64, f64)>,
    pub(super) peak: f64,
    peak_us: i64,
    pub(super) rise: f64,
    pub(super) has_pair: bool,
    rise_us: i64,
    pub(super) count: usize,
    interval_ms: f64,
    last_us: Option<i64>,
    gap_us: i64,
}

impl Watts {
    fn take(&mut self, us: i64, watts: f64, interval_ms: f64) {
        if !watts.is_finite() || self.last_us.is_some_and(|prev| us <= prev) {
            return;
        }
        if let Some(prev) = self.last_us.replace(us) {
            self.gap_us = self.gap_us.max(us.saturating_sub(prev));
        }
        if self.count == 0 || self.peak < watts {
            self.peak = watts;
            self.peak_us = us;
            self.interval_ms = interval_ms;
        }
        self.count += 1;
        while self
            .lows
            .front()
            .is_some_and(|(t, _)| us.saturating_sub(*t) > 100_000)
        {
            self.lows.pop_front();
        }
        self.has_pair |= !self.lows.is_empty();
        if let Some(&(t, low)) = self.lows.front()
            && watts - low > self.rise
        {
            self.rise = watts - low;
            self.rise_us = us - t;
        }
        while self.lows.back().is_some_and(|&(_, w)| w >= watts) {
            self.lows.pop_back();
        }
        self.lows.push_back((us, watts));
    }

    fn line(&self, name: &str, end_ms: i64) -> String {
        if self.count == 0 {
            return format!("{name}  no new power samples");
        }
        let ms = |us: i64| us.to_f64_lossy() / 1_000.0;
        let mut parts = vec![format!("{name}  {:.1} W peak", self.peak)];
        if self.interval_ms > 0.0 {
            parts.push(format!("{:.1} ms mean", self.interval_ms));
        }
        parts.push(format!(
            "{} ms before end",
            end_ms.saturating_sub(self.peak_us / 1_000).max(0)
        ));
        if self.rise > 0.0 {
            parts.push(format!("+{:.1} W in {:.1} ms", self.rise, ms(self.rise_us)));
        }
        parts.push(format!("{} readings", self.count));
        if self.gap_us > 150_000 {
            parts.push(format!("longest gap {:.0} ms", ms(self.gap_us)));
        }
        if let Some(last) = self.last_us
            && end_ms.saturating_sub(last / 1_000) > 500
        {
            parts.push(format!(
                "last {} ms before end",
                end_ms.saturating_sub(last / 1_000)
            ));
        }
        parts.join(" · ")
    }
}

impl Trace {
    /// The raw readings for a local copy, with the units of both clocks.
    #[must_use]
    pub fn text(&self) -> String {
        self.document().to_string()
    }

    pub(super) fn document(&self) -> serde_json::Value {
        serde_json::json!({
            "format": "dgxtop-power/1",
            "units": "at_ms: Unix ms; gpu.samples: [Unix us, W]; cpu: W over interval_ms; rails: V; limits: W",
            "summary": self.lines(),
            "boot": self.boot,
            "frames": self.frames,
        })
    }

    /// The same per-device peaks and rises drive both event details and
    /// comparisons. A missing pair of nearby readings is an unknown rise.
    pub(super) fn watts_since(&self, start_ms: i64) -> BTreeMap<(&str, Option<&str>), Watts> {
        let earliest_us = start_ms.saturating_mul(1_000);
        let mut watts = BTreeMap::<(&str, Option<&str>), Watts>::new();
        for frame in self.frames.iter().filter(|frame| frame.at_ms >= start_ms) {
            for cpu in &frame.cpu {
                watts.entry((&cpu.name, None)).or_default().take(
                    frame.at_ms.saturating_mul(1_000),
                    cpu.watts,
                    cpu.interval_ms,
                );
            }
            for gpu in &frame.gpu {
                let device = watts.entry((&gpu.name, Some(&gpu.id))).or_default();
                for &(us, w) in &gpu.samples {
                    if us >= earliest_us {
                        device.take(us, w, 0.0);
                    }
                }
            }
        }
        watts
    }

    /// The milliseconds from the first poll to the last one.
    #[must_use]
    pub fn span_ms(&self) -> i64 {
        let ends = self.frames.first().zip(self.frames.last());
        ends.map_or(0, |(first, last)| last.at_ms.saturating_sub(first.at_ms))
    }

    /// What each part drew, by its name. Do not sum independent peaks.
    #[must_use]
    pub fn drawn(&self) -> Vec<Drawn<'_>> {
        let end_ms = self.frames.last().map_or(0, |frame| frame.at_ms);
        let watts = self.watts_since(i64::MIN).into_iter();
        let drawn = watts.map(|((name, _), watts)| Drawn {
            name,
            peak: watts.peak,
            peak_before_ms: end_ms.saturating_sub(watts.peak_us / 1_000).max(0),
            rise: (watts.rise > 0.0).then(|| (watts.rise, watts.rise_us.to_f64_lossy() / 1_000.0)),
            readings: watts.count,
        });
        drawn.collect()
    }

    /// How each voltage stood, by its name.
    fn stood(&self) -> Vec<Stood<'_>> {
        let mut rails = BTreeMap::<&str, Stood<'_>>::new();
        for rail in self.frames.iter().flat_map(|frame| &frame.rails) {
            let stood = rails.entry(&rail.name).or_insert(Stood {
                name: &rail.name,
                low: rail.volts,
                high: rail.volts,
                polls: 0,
                flagged: 0,
            });
            stood.low = stood.low.min(rail.volts);
            stood.high = stood.high.max(rail.volts);
            stood.polls += 1;
            stood.flagged += usize::from(rail.warning());
        }
        rails.into_values().collect()
    }

    /// The last limit of each device, and what could not be read.
    #[must_use]
    pub fn limits(&self) -> Vec<&Limit> {
        let limits = self.frames.iter().flat_map(|frame| &frame.limits);
        let last: BTreeMap<&str, &Limit> = limits.map(|it| (it.id.as_str(), it)).collect();
        last.into_values().collect()
    }

    #[must_use]
    pub fn issues(&self) -> BTreeSet<&str> {
        let issues = self.frames.iter().flat_map(|frame| &frame.issues);
        issues.map(String::as_str).collect()
    }

    /// The same in words, for the export and for whoever compares stops.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let Some(last) = self.frames.last() else {
            return vec!["No fast readings".to_owned()];
        };
        let seconds = self.span_ms().to_f64_lossy() / 1_000.0;
        let mut lines = vec![format!(
            "{seconds:.2} s · {} polls · individual device peaks",
            self.frames.len()
        )];
        let watts = self.watts_since(i64::MIN);
        let watts = watts.iter();
        lines.extend(watts.map(|((name, _), watts)| watts.line(name, last.at_ms)));
        lines.extend(self.stood().iter().map(Stood::line));
        let limits = self.limits().into_iter();
        let limits: Vec<_> = limits
            .map(|limit| format!("{} {:.1} W", limit.name, limit.watts))
            .collect();
        if !limits.is_empty() {
            lines.push(format!("Last limits · {}", limits.join(" · ")));
        }
        let gpus = self.frames.iter().flat_map(|frame| &frame.gpu);
        let instant = gpus.filter(|gpu| gpu.instant && !gpu.samples.is_empty());
        let instant: BTreeSet<&str> = instant.map(|gpu| gpu.name.as_str()).collect();
        lines.extend(instant.into_iter().map(|name| {
            format!("{name} · sampled the instant power field while the driver stream was empty")
        }));
        lines.extend(self.issues().into_iter().map(str::to_owned));
        lines
    }
}

/// What one part drew over a trace.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn<'a> {
    pub name: &'a str,
    /// The most watts, and how long before the trace's end.
    pub peak: f64,
    pub peak_before_ms: i64,
    /// The largest rise between two readings within 100 ms, in watts, and
    /// the milliseconds that it took; `None` where none was that close.
    pub rise: Option<(f64, f64)>,
    pub readings: usize,
}

/// How one voltage stood over a trace.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stood<'a> {
    name: &'a str,
    low: f64,
    high: f64,
    polls: usize,
    /// The polls in which its chip gave alarm, or it left the ATX standard.
    flagged: usize,
}

impl Stood<'_> {
    fn line(&self) -> String {
        let Self {
            name,
            low,
            high,
            polls,
            flagged,
        } = *self;
        let warning = if flagged == 0 {
            String::new()
        } else {
            format!(" · {flagged} flagged")
        };
        if high - low < 0.0005 {
            return format!("{name}  {low:.3} V · {polls} polls{warning}");
        }
        format!(
            "{name}  {low:.3}–{high:.3} V · swing {:.3} V · {polls} polls{warning}",
            high - low
        )
    }
}
