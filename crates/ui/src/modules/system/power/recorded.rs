//! The recorded time of the Power page (D-187): what each part drew against
//! the limit it had then, how the voltages stood, and at the right what of
//! the energy each part used in that time.

use dgxtop_core::event::power::Limit;
use dgxtop_core::view::{HistoryChartKind, HistoryChartView, HistoryView};
use ratatui::style::Style;
use ratatui::text::Span;

use super::limits::{self, Changes, Reached};
use super::{called, fast, is_of};
use crate::format::{clean, format_energy, format_value};
use crate::modules::Show;
use crate::modules::system::sections::Section;
use crate::modules::system::strips::{
    Group, Scale, Strip, chart_of, part_name, rail_chart, up_to, volts,
};
use crate::theme::{Subject, ThemePalette};

/// The parts of the machine whose power is recorded.
const PARTS: [HistoryChartKind; 2] = [HistoryChartKind::CpuPower, HistoryChartKind::GpuPower];
/// What the machine used beyond its parts is told from this share on: less
/// is the clocks of two sensors.
const LEAST_REST: f64 = 0.02;

/// What is recorded of the power over the time chosen.
pub(super) struct Recorded<'a> {
    pub history: &'a HistoryView,
    /// Those that hold now, where a recorder reads them.
    pub limits: Vec<&'a Limit>,
    pub changes: Changes<'a>,
    pub theme: &'static ThemePalette,
}

impl Recorded<'_> {
    /// The charts of this kind in which anything was recorded.
    fn known(&self, kind: HistoryChartKind) -> impl Iterator<Item = &HistoryChartView> {
        let charts = self.history.charts.iter();
        let charts = charts.filter(move |chart| chart.kind == kind);
        charts.filter(|chart| chart.means.iter().any(Option::is_some))
    }

    fn machine(&self) -> impl Iterator<Item = &HistoryChartView> {
        self.known(HistoryChartKind::TotalPower)
    }

    fn parts(&self) -> impl Iterator<Item = &HistoryChartView> {
        PARTS.into_iter().flat_map(|kind| self.known(kind))
    }

    /// The time shown, in milliseconds since 1970.
    fn time(&self) -> (i64, i64) {
        let axis = &self.history.axis;
        (
            axis.start_s().saturating_mul(1_000),
            axis.end_s().saturating_mul(1_000),
        )
    }

    pub(super) fn groups(&self) -> Vec<Group> {
        let watts = self.machine().chain(self.parts());
        let watts = watts.map(|chart| self.of_watts(chart)).collect();
        let volts = self.known(HistoryChartKind::BoardVoltage);
        let volts = volts.map(|chart| self.of_volts(chart));
        let groups = [
            Group::of(("Power", Subject::Power), watts).map(|group| Group {
                tallest: fast::TALLEST_WATTS,
                ..group
            }),
            Group::of(("Voltage", Subject::Power), volts.collect()).map(|group| Group {
                tallest: fast::TALLEST_VOLTS,
                most: Some("min"),
                ..group
            }),
        ];
        groups.into_iter().flatten().collect()
    }

    /// The most that the part of `chart` was allowed to draw in this time.
    fn limit_of(&self, chart: &HistoryChartView) -> Option<f64> {
        let highest = |name: &str, now_w| self.changes.highest(name, now_w, self.time());
        let limits = self.limits.iter().filter(|it| is_of(it, &chart.subject));
        let limits = limits.map(|limit| highest(&limit.name, limit.watts));
        let limit = limits.reduce(f64::max);
        let limit = limit.or_else(|| Some(highest(&chart.subject, chart.scale_max?)));
        limit.filter(|limit| *limit > 0.0)
    }

    /// The watts of one part, colored by how near they are to its limit
    /// where it has one.
    fn of_watts(&self, chart: &HistoryChartView) -> Strip {
        let theme = self.theme;
        let subject = called(&chart.subject);
        let name = if subject.is_empty() {
            "machine".to_owned()
        } else {
            subject
        };
        let peak = chart.peak.unwrap_or(0.0);
        let limit = self.limit_of(chart);
        let scale = limit.map_or_else(Scale::default, |limit| Scale::of_limit(limit, peak));
        let style =
            |value: Option<f64>| value.map_or_else(Style::new, |value| scale.style(value, theme));
        let ramp = scale.ramp(theme.part_color(&name), theme);
        let drawn = chart_of(chart, &self.history.axis, ramp, scale.top, theme);
        let written = |value: Option<f64>| {
            value.map_or_else(String::new, |value| format_value(value, chart.unit))
        };
        let last = chart.means.iter().rev().copied().flatten().next();
        let mean = chart
            .mean
            .map(|mean| format!("avg {}", written(Some(mean))));
        Strip {
            name: part_name(name, theme),
            now: Span::styled(written(last), style(last)),
            most: Span::styled(written(chart.peak), style(chart.peak)),
            mean: mean.map(|mean| Span::styled(mean, theme.muted_style())),
            chart: Some(drawn),
            ..Strip::default()
        }
    }

    /// A rail, its lowest at the end of the row, for a dip is what tells,
    /// and its highest under that.
    fn of_volts(&self, chart: &HistoryChartView) -> Strip {
        let theme = self.theme;
        let name = clean(&chart.subject);
        let known = || chart.means.iter().copied().flatten();
        let written = |value: Option<f64>| value.map_or_else(String::new, volts);
        Strip {
            now: Span::styled(written(known().last()), theme.text_style()),
            most: Span::styled(written(known().reduce(f64::min)), theme.text_style()),
            mean: known().reduce(f64::max).map(|high| up_to(high, theme)),
            chart: Some(rail_chart(&name, &chart.into(), theme)),
            name: part_name(name, theme),
            ..Strip::default()
        }
    }

    /// `GPU 0 · RTX 5080  ▆▆▆▆▆░░░  1.52 kWh`: what each part used of the
    /// energy in this time, and what none of them tells of.
    pub(super) fn energy(&self, columns: u16) -> Option<Section> {
        let theme = self.theme;
        let joules = |chart: &HistoryChartView| Some(chart.mean? * chart.held_s);
        let parts = self.parts();
        let parts = parts.filter_map(|chart| Some((called(&chart.subject), joules(chart)?)));
        let mut parts: Vec<(String, f64)> = parts.collect();
        let told: f64 = parts.iter().map(|(_, joules)| joules).sum();
        let machine = self.machine().find_map(joules);
        let whole = machine.unwrap_or(told).max(told);
        if whole <= 0.0 {
            return None;
        }
        let rest = whole - told;
        if rest > whole * LEAST_REST {
            parts.push(("other parts".to_owned(), rest));
        }
        let title = vec![
            Span::styled("Energy used", theme.subject_title(Subject::Power)),
            theme.aside(" · "),
            theme.value(format_energy(whole)),
        ];
        let mut section = Section::new(title, columns);
        for (name, joules) in parts {
            let color = theme.part_color(&name);
            let name = Span::styled(name, Style::new().fg(color));
            section.gauge(name, (joules / whole, color), format_energy(joules));
        }
        Some(section)
    }

    /// How near each part came to its limit in this time; what that is now
    /// stands under it where it is another one.
    pub(super) fn limits(&self, columns: u16, show: &Show<'_>) -> Option<Section> {
        let limits = self.limits.iter().map(|limit| {
            let mut parts = self.parts();
            let part = parts.find(|chart| is_of(limit, &chart.subject));
            let allowed_w = self.changes.highest(&limit.name, limit.watts, self.time());
            let is_another = (allowed_w - limit.watts).abs() >= 1.0;
            let since = limits::since(limit, self.changes).filter(|_| is_another);
            Reached {
                limit,
                allowed_w,
                peak_w: part.and_then(|chart| chart.peak),
                note: since.map(|at_ms| ("now", limit.watts, "since", at_ms)),
            }
        });
        limits::section(limits.collect(), columns, show)
    }
}
