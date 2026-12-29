//! The last seconds of each sensor on its own clock: a strip of the peaks
//! for each part, a rail with its largest excursion. A driver that tells
//! something new once a second leaves its last reading standing until then,
//! in gray, so that what was measured stays apart from it. A click on a bar
//! leads to the poll that brought it, even if the driver returned many
//! samples at once. Watts stand against the limit of their part where that is
//! known: how near it comes to that is what tells.

use std::collections::BTreeMap;

use dgxtop_core::event::power::{Limit, Trace};
use dgxtop_core::event::timeline::Window;
use ratatui::text::Span;

use super::is_of;
use crate::color::Rgb;
use crate::format::clean;
use crate::modules::history::axis::{Tick, ticks_between};
use crate::modules::system::strips::{Group, Scale, Strip, part_name, rail_chart, up_to, volts};
use crate::modules::system::timeline::position;
use crate::num::saturate_u16;
use crate::scene::{Curve, Hit};
use crate::theme::{Subject, ThemePalette};
use crate::widgets::Chart;

/// Stands where a sensor told nothing.
const GAP: &str = "·";
/// A reading stands so long at most: GPUs at rest tell one a second.
const STANDS_MS: i64 = 2_000;
/// How much of the gray of notes the bars take whose reading only still
/// stands.
const STANDING: f32 = 0.5;
/// How tall the strips get: how much is drawn tells more than a voltage that
/// holds.
pub(super) const TALLEST_WATTS: u16 = 8;
pub(super) const TALLEST_VOLTS: u16 = 2;

/// The clock under the plots.
pub(super) fn ticks(trace: &Trace, columns: u16, offset_s: i32) -> Vec<Tick> {
    window(trace).map_or_default(|window| {
        let local = |at_ms: i64| at_ms.div_euclid(1_000) + i64::from(offset_s);
        ticks_between((local(window.from_ms), local(window.to_ms)), columns)
    })
}

/// The column of a plot that the poll at `index` stands in.
pub(super) fn column_of(trace: &Trace, index: usize, columns: u16) -> Option<u16> {
    let at_ms = trace.frames.get(index)?.at_ms;
    let column = position(window(trace)?, at_ms, usize::from(columns));
    Some(saturate_u16(column))
}

fn window(trace: &Trace) -> Option<Window> {
    let ends = trace.frames.first().zip(trace.frames.last());
    ends.map(|(first, last)| Window {
        from_ms: first.at_ms,
        to_ms: last.at_ms,
    })
}

/// What each part drew and how each rail stood over `columns`; the values at
/// the left of the `poll` looked into, or the last ones.
pub(super) fn groups(
    trace: &Trace,
    poll: Option<usize>,
    columns: u16,
    theme: &'static ThemePalette,
) -> Vec<Group> {
    let Some(window) = window(trace).filter(|_| columns > 0) else {
        return Vec::new();
    };
    let columns = usize::from(columns);
    let mut parts = BTreeMap::new();
    let mut rails = BTreeMap::new();
    for (index, frame) in trace.frames.iter().enumerate() {
        let here = position(window, frame.at_ms, columns);
        let is_told = poll.is_none_or(|poll| poll == index);
        for cpu in &frame.cpu {
            let peaks = parts.entry((cpu.name.as_str(), ""));
            let peaks = peaks.or_insert_with(|| Peaks::new(columns, None));
            peaks.take(here, cpu.watts, (index, is_told));
        }
        for gpu in &frame.gpu {
            let peaks = parts.entry((gpu.name.as_str(), gpu.id.as_str()));
            let peaks = peaks.or_insert_with(|| Peaks::new(columns, None));
            for &(us, watts) in &gpu.samples {
                let at = position(window, us.div_euclid(1_000), columns);
                peaks.take(at, watts, (index, is_told));
            }
        }
        for rail in &frame.rails {
            let peaks = rails.entry(rail.name.as_str());
            let peaks = peaks.or_insert_with(|| Peaks::new(columns, Some(rail.volts)));
            peaks.take(here, rail.volts, (index, is_told));
            peaks.is_flagged |= rail.warning();
        }
    }
    let column_ms = (window.to_ms - window.from_ms) / i64::try_from(columns).unwrap_or(1);
    let stands = usize::try_from(STANDS_MS / column_ms.max(1)).unwrap_or(0);
    let limits = trace.limits();
    let parts = parts.into_iter().filter_map(|((name, _), peaks)| {
        let strip = peaks.strip(name, stands, theme)?;
        let scale = scale_of(&limits, name, peaks.highest);
        Some(peaks.of_watts(strip, (stands, scale), theme))
    });
    let rails = rails.into_iter();
    let rails = rails.filter_map(|(name, peaks)| peaks.of_volts(name, theme));
    let groups = [
        Group::of(("Power", Subject::Power), parts.collect()).map(|group| Group {
            tallest: TALLEST_WATTS,
            ..group
        }),
        Group::of(("Voltage", Subject::Power), rails.collect()).map(|group| Group {
            tallest: TALLEST_VOLTS,
            most: Some("min"),
            ..group
        }),
    ];
    groups.into_iter().flatten().collect()
}

/// The watts of `name` against the most that it may draw; a CPU has several
/// limits, each for a time of its own.
pub(super) fn scale_of(limits: &[&Limit], name: &str, reached: f64) -> Scale {
    let limits = limits.iter().filter(|limit| is_of(limit, name));
    let highest = limits.map(|limit| limit.watts).reduce(f64::max);
    let highest = highest.filter(|limit| *limit > 0.0);
    highest.map_or_else(Scale::default, |limit| Scale::of_limit(limit, reached))
}

/// The values of one sensor, one for each column of its plot.
struct Peaks {
    columns: Vec<Option<f64>>,
    /// The poll that brought each of them.
    polls: Vec<usize>,
    /// A voltage can dip or spike: of it the largest excursion from the
    /// first reading is kept, in either direction.
    reference: Option<f64>,
    told: Option<f64>,
    lowest: f64,
    highest: f64,
    is_flagged: bool,
}

impl Peaks {
    fn new(columns: usize, reference: Option<f64>) -> Self {
        Self {
            columns: vec![None; columns],
            polls: vec![0; columns],
            reference,
            told: None,
            lowest: f64::INFINITY,
            highest: f64::NEG_INFINITY,
            is_flagged: false,
        }
    }

    fn take(&mut self, column: usize, value: f64, (poll, is_told): (usize, bool)) {
        if is_told {
            self.told = Some(value);
        }
        self.lowest = self.lowest.min(value);
        self.highest = self.highest.max(value);
        let score = |value: f64| {
            let start = self.reference;
            start.map_or(value, |start| (value - start).abs())
        };
        let is_more = |most: f64| score(value) > score(most);
        if self.columns[column].is_none_or(is_more) {
            self.columns[column] = Some(value);
            self.polls[column] = poll;
        }
    }

    /// What each column shows with the poll that brought it: its own, or for
    /// `stands` columns after that the one before it.
    fn shown(&self, stands: usize) -> Vec<Option<(f64, usize)>> {
        let mut last: Option<(usize, f64, usize)> = None;
        let columns = self.columns.iter().zip(&self.polls).enumerate();
        let shown = columns.map(|(at, (value, poll))| {
            if let Some(value) = value {
                last = Some((at, *value, *poll));
            }
            let (from, value, poll) = last?;
            (at - from <= stands).then_some((value, poll))
        });
        shown.collect()
    }

    fn strip(&self, name: &str, stands: usize, theme: &ThemePalette) -> Option<Strip> {
        let shown = self.shown(stands).into_iter().enumerate();
        let hits: Vec<(u16, Hit)> = shown
            .filter_map(|(at, shown)| Some((saturate_u16(at), Hit::Power(shown?.1))))
            .collect();
        (!hits.is_empty()).then(|| Strip {
            name: part_name(clean(name), theme),
            hits,
            ..Strip::default()
        })
    }

    /// `strip` with the watts on `scale`; what only stands is gray.
    fn of_watts(
        &self,
        strip: Strip,
        (stands, scale): (usize, Scale),
        theme: &ThemePalette,
    ) -> Strip {
        let watts = |value: f64| Span::styled(format!("{value:.0} W"), scale.style(value, theme));
        let color = strip.name.first().and_then(|name| name.style.fg);
        let ramp = scale.ramp(color.unwrap_or(theme.text), theme);
        let shown = self.shown(stands).into_iter();
        let shown: Vec<Option<f64>> = shown.map(|it| it.map(|(value, _)| value)).collect();
        let standing = shown.iter().zip(&self.columns);
        let standing = standing.map(|(shown, read)| shown.filter(|_| read.is_none()));
        let standing: Vec<Option<f64>> = standing.collect();
        let gray = theme.surface.mix(Rgb::from(theme.text_muted), STANDING);
        let chart = Chart::of_bars(&doubled(&shown), None, ramp)
            .parts(vec![(Curve::of(doubled(&standing)), gray)])
            .max(scale.top)
            .mark_gaps(GAP, theme.border);
        Strip {
            now: self.told.map_or_else(Span::default, watts),
            most: watts(self.highest),
            chart: Some(chart),
            ..strip
        }
    }

    fn of_volts(&self, name: &str, theme: &'static ThemePalette) -> Option<Strip> {
        let style = if self.is_flagged {
            theme.danger_style()
        } else {
            theme.text_style()
        };
        let strip = self.strip(name, 0, theme)?;
        Some(Strip {
            now: Span::styled(self.told.map_or_else(String::new, volts), style),
            most: Span::styled(volts(self.lowest), style),
            mean: Some(up_to(self.highest, theme)),
            chart: Some(rail_chart(name, &doubled(&self.columns).into(), theme)),
            ..strip
        })
    }
}

/// Two bars a column, both the same.
fn doubled(columns: &[Option<f64>]) -> Vec<Option<f64>> {
    columns.iter().flat_map(|value| [*value; 2]).collect()
}
