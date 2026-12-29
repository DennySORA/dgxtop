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

    /// What the individual parts saw. Do not sum independent peaks.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let Some(first) = self.frames.first() else {
            return vec!["No fast readings".to_owned()];
        };
        let end = self.frames.last().map_or(first.at_ms, |f| f.at_ms);
        let watts = self.watts_since(i64::MIN);
        let mut instant = BTreeSet::new();
        let mut rails = BTreeMap::<&str, Vec<&Rail>>::new();
        let mut limits = BTreeMap::new();
        let mut issues = BTreeSet::new();
        for frame in &self.frames {
            for gpu in &frame.gpu {
                if gpu.instant && !gpu.samples.is_empty() {
                    instant.insert(&gpu.name);
                }
            }
            for rail in &frame.rails {
                rails.entry(&rail.name).or_default().push(rail);
            }
            for limit in &frame.limits {
                limits.insert(&limit.id, limit);
            }
            issues.extend(&frame.issues);
        }
        let span = end.saturating_sub(first.at_ms).to_f64_lossy() / 1_000.0;
        let mut lines = vec![format!(
            "{span:.2} s · {} polls · individual device peaks",
            self.frames.len()
        )];
        lines.extend(watts.iter().map(|((name, _), stats)| stats.line(name, end)));
        lines.extend(
            rails
                .into_iter()
                .filter_map(|(name, values)| voltage_line(name, &values)),
        );
        if !limits.is_empty() {
            let limits: Vec<_> = limits
                .values()
                .map(|l| format!("{} {:.1} W", l.name, l.watts))
                .collect();
            lines.push(format!("Last limits · {}", limits.join(" · ")));
        }
        for name in instant {
            lines.push(format!(
                "{name} · sampled the instant power field while the driver stream was empty"
            ));
        }
        lines.extend(issues.into_iter().cloned());
        lines
    }
}

fn voltage_line(name: &str, values: &[&Rail]) -> Option<String> {
    let volts = values.iter().map(|v| v.volts);
    let low = volts.clone().reduce(f64::min)?;
    let high = volts.reduce(f64::max)?;
    let warnings = values.iter().filter(|v| v.warning()).count();
    let warning = if warnings == 0 {
        String::new()
    } else {
        format!(" · {warnings} flagged")
    };
    if high - low < 0.0005 {
        return Some(format!(
            "{name}  {low:.3} V · {} polls{warning}",
            values.len()
        ));
    }
    Some(format!(
        "{name}  {low:.3}–{high:.3} V · swing {:.3} V · {} polls{warning}",
        high - low,
        values.len()
    ))
}
