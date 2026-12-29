//! The bars the history is drawn in: their sizes, the stretch of time a
//! chart covers with them, and what a series was in each.

use serde::{Deserialize, Serialize};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;

/// Bars before the first one that shows: a chart that moves on uncovers
/// them.
pub const SPARE_BARS: usize = 2;

/// How much time one bar of a chart covers (D-77, D-78, D-171).
///
/// Serialized as its token (`1m`, `24h`, `auto`), as the session's bar
/// sizes travel (D-80).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum BarSize {
    /// Of a run alone: the finest that shows all of it.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "1s")]
    OneSecond,
    #[serde(rename = "5s")]
    FiveSeconds,
    #[serde(rename = "15s")]
    FifteenSeconds,
    #[serde(rename = "1m")]
    OneMinute,
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "10m")]
    TenMinutes,
    #[serde(rename = "30m")]
    ThirtyMinutes,
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "2h")]
    TwoHours,
    #[serde(rename = "4h")]
    FourHours,
    #[serde(rename = "6h")]
    SixHours,
    #[serde(rename = "8h")]
    EightHours,
    #[serde(rename = "12h")]
    TwelveHours,
    #[serde(rename = "18h")]
    EighteenHours,
    #[serde(rename = "24h")]
    OneDay,
}

impl BarSize {
    /// In the order `w` steps through, finest first.
    pub const ALL: [Self; 16] = [
        Self::Auto,
        Self::OneSecond,
        Self::FiveSeconds,
        Self::FifteenSeconds,
        Self::OneMinute,
        Self::FiveMinutes,
        Self::TenMinutes,
        Self::ThirtyMinutes,
        Self::OneHour,
        Self::TwoHours,
        Self::FourHours,
        Self::SixHours,
        Self::EightHours,
        Self::TwelveHours,
        Self::EighteenHours,
        Self::OneDay,
    ];
    /// What the charts of the machine begin with; they have no `Auto`.
    pub const OF_THE_MACHINE: Self = Self::OneMinute;

    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::OneSecond => "1s",
            Self::FiveSeconds => "5s",
            Self::FifteenSeconds => "15s",
            Self::OneMinute => "1m",
            Self::FiveMinutes => "5m",
            Self::TenMinutes => "10m",
            Self::ThirtyMinutes => "30m",
            Self::OneHour => "1h",
            Self::TwoHours => "2h",
            Self::FourHours => "4h",
            Self::SixHours => "6h",
            Self::EightHours => "8h",
            Self::TwelveHours => "12h",
            Self::EighteenHours => "18h",
            Self::OneDay => "24h",
        }
    }

    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|bar| bar.token() == token)
    }

    /// The seconds a bar covers; `None` for `Auto`.
    #[must_use]
    pub const fn step_s(self) -> Option<i64> {
        Some(match self {
            Self::Auto => return None,
            Self::OneSecond => 1,
            Self::FiveSeconds => 5,
            Self::FifteenSeconds => 15,
            Self::OneMinute => MINUTE,
            Self::FiveMinutes => 5 * MINUTE,
            Self::TenMinutes => 10 * MINUTE,
            Self::ThirtyMinutes => 30 * MINUTE,
            Self::OneHour => HOUR,
            Self::TwoHours => 2 * HOUR,
            Self::FourHours => 4 * HOUR,
            Self::SixHours => 6 * HOUR,
            Self::EightHours => 8 * HOUR,
            Self::TwelveHours => 12 * HOUR,
            Self::EighteenHours => 18 * HOUR,
            Self::OneDay => 24 * HOUR,
        })
    }

    /// As the charts of the machine take it: `Auto` is their default.
    #[must_use]
    pub const fn of_the_machine(self) -> Self {
        match self {
            Self::Auto => Self::OF_THE_MACHINE,
            fixed => fixed,
        }
    }

    /// The next (or with `forward` false the previous) size, wrapping.
    #[must_use]
    pub fn step(self, forward: bool) -> Self {
        Self::ALL[self.place(forward)]
    }

    /// The same among the sizes of the machine's charts.
    #[must_use]
    pub fn step_of_the_machine(self, forward: bool) -> Self {
        match self.of_the_machine().step(forward) {
            Self::Auto => Self::Auto.step(forward),
            next => next,
        }
    }

    /// The next finer size; the finest stays.
    #[must_use]
    pub fn finer(self) -> Self {
        if self == Self::OneSecond {
            self
        } else {
            self.step_of_the_machine(false)
        }
    }

    fn place(self, forward: bool) -> usize {
        let count = Self::ALL.len();
        let here = Self::ALL.iter().position(|bar| *bar == self).unwrap_or(0);
        (here + if forward { 1 } else { count - 1 }) % count
    }

    /// The finest size of which `count` bars cover `span_s` seconds.
    #[must_use]
    pub fn covering(span_s: i64, count: usize) -> Self {
        let count = i64::try_from(count).unwrap_or(i64::MAX);
        Self::ALL
            .into_iter()
            .find(|bar| {
                bar.step_s()
                    .is_some_and(|step| step.saturating_mul(count) >= span_s)
            })
            .unwrap_or(Self::OneDay)
    }
}

/// The recorded time that charts look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stretch {
    pub bar: BarSize,
    /// The second their last bar holds, UTC; `None`: the present, or the end
    /// of a run.
    pub until_s: Option<i64>,
}

/// `count` bars of `step_s` seconds each from `start_s` on, UTC. Their
/// bounds are those of the local clock, so a day is a local day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start_s: i64,
    pub step_s: i64,
    pub count: usize,
}

impl Window {
    /// The window whose last bar holds `utc_s`; `shift_s` is the local
    /// clock's offset from UTC.
    #[must_use]
    pub fn ending_at(utc_s: i64, step_s: i64, count: usize, shift_s: i64) -> Self {
        let step_s = step_s.max(1);
        let local = utc_s.saturating_add(shift_s);
        let last = local.saturating_sub(local.rem_euclid(step_s));
        let before = i64::try_from(count).unwrap_or(i64::MAX).saturating_sub(1);
        Self {
            start_s: last
                .saturating_sub(before.saturating_mul(step_s))
                .saturating_sub(shift_s),
            step_s,
            count,
        }
    }

    /// The same with so many `more` bars at each end.
    #[must_use]
    pub fn wider_by(&self, more: usize) -> Self {
        let before = i64::try_from(more).unwrap_or(0);
        Self {
            start_s: self.start_s - before * self.step_s,
            count: self.count + 2 * more,
            ..*self
        }
    }

    #[must_use]
    pub fn end_s(&self) -> i64 {
        self.bar_start_s(self.count)
    }

    /// When its bar number `place` begins.
    #[must_use]
    pub fn bar_start_s(&self, place: usize) -> i64 {
        let place = i64::try_from(place).unwrap_or(i64::MAX);
        self.start_s
            .saturating_add(place.saturating_mul(self.step_s))
    }

    /// The bar that holds `utc_s`.
    #[must_use]
    pub fn place_of(&self, utc_s: i64) -> Option<usize> {
        let since = utc_s.checked_sub(self.start_s)?;
        let place = usize::try_from(since.div_euclid(self.step_s)).ok()?;
        (place < self.count).then_some(place)
    }
}

/// What a series was over some time. Merging is exact: it knows for how
/// long it held a value, so its mean is that of the time it holds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bar {
    pub held_s: f64,
    /// Σ value × seconds.
    pub sum: f64,
    peak: f64,
}

impl Bar {
    /// Takes in a time it was `mean` in, and `peak` at most.
    pub const fn hold(&mut self, held_s: f64, mean: f64, peak: f64) {
        if held_s <= 0.0 {
            return;
        }
        self.peak = if self.is_empty() {
            peak
        } else {
            self.peak.max(peak)
        };
        self.held_s += held_s;
        self.sum += held_s * mean;
    }

    pub fn merge(&mut self, other: &Self) {
        if let (Some(mean), Some(peak)) = (other.mean(), other.peak()) {
            self.hold(other.held_s, mean, peak);
        }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.held_s <= 0.0
    }

    #[must_use]
    pub fn mean(&self) -> Option<f64> {
        (!self.is_empty()).then(|| self.sum / self.held_s)
    }

    #[must_use]
    pub fn peak(&self) -> Option<f64> {
        (!self.is_empty()).then_some(self.peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_travel_as_their_tokens_and_step_in_a_circle() {
        for bar in BarSize::ALL {
            assert_eq!(BarSize::parse(bar.token()), Some(bar));
            assert_eq!(serde_json::to_value(bar).unwrap(), bar.token());
            assert_eq!(bar.step(true).step(false), bar);
        }
        assert_eq!(BarSize::parse("3h"), None);
        let steps: Vec<i64> = BarSize::ALL.iter().filter_map(|bar| bar.step_s()).collect();
        assert!(steps.is_sorted(), "finest first");
        assert_eq!(BarSize::OneDay.step(true), BarSize::Auto);
        // The machine's charts have no `auto` (D-78).
        assert_eq!(
            BarSize::OneDay.step_of_the_machine(true),
            BarSize::OneSecond
        );
        assert_eq!(
            BarSize::OneSecond.step_of_the_machine(false),
            BarSize::OneDay
        );
        assert_eq!(
            BarSize::Auto.step_of_the_machine(true),
            BarSize::FiveMinutes
        );
        let finer = [BarSize::OneMinute, BarSize::OneSecond].map(BarSize::finer);
        assert_eq!(finer, [BarSize::FifteenSeconds, BarSize::OneSecond]);
    }

    #[test]
    fn a_wider_window_has_its_bars_at_the_same_times() {
        let window = Window::ending_at(1_000, 15, 10, 0);
        let wider = window.wider_by(3);
        assert_eq!(wider.count, 16);
        assert_eq!(wider.bar_start_s(3), window.start_s);
        assert_eq!(wider.end_s(), window.end_s() + 45);
        assert_eq!(window.wider_by(0), window);
    }

    #[test]
    fn a_run_takes_the_finest_size_that_shows_all_of_it() {
        for (span_s, bar) in [
            (0, BarSize::OneSecond),
            (100, BarSize::OneSecond),
            (101, BarSize::FiveSeconds),
            (6_001, BarSize::FiveMinutes),
            (i64::MAX, BarSize::OneDay),
        ] {
            assert_eq!(BarSize::covering(span_s, 100), bar, "{span_s} s");
        }
    }

    /// A window ends with the bar that holds its time, on the local clock.
    #[test]
    fn windows_end_with_the_bar_that_holds_their_time() {
        let hours = Window::ending_at(2 * HOUR + 5, HOUR, 2, 0);
        assert_eq!((hours.start_s, hours.end_s()), (HOUR, 3 * HOUR));
        let places = [HOUR - 1, HOUR, 3 * HOUR - 1, 3 * HOUR].map(|at| hours.place_of(at));
        assert_eq!(places, [None, Some(0), Some(1), None]);
        // UTC+8: the day that holds 01:00 UTC began at 16:00 UTC.
        let day = Window::ending_at(HOUR, 24 * HOUR, 1, 8 * HOUR);
        assert_eq!((day.start_s, day.end_s()), (-8 * HOUR, 16 * HOUR));
        let endless = Window::ending_at(0, 24 * HOUR, usize::MAX, 0);
        assert!(endless.start_s < 0, "saturates instead of overflowing");
    }

    /// Means and peaks merge without loss: a bar that holds 45 minutes is
    /// the mean of those 45 minutes, whatever it is made of.
    #[test]
    fn merging_is_exact_over_the_time_held() {
        let mut hour = Bar::default();
        assert_eq!((hour.mean(), hour.peak()), (None, None));
        hour.hold(900.0, -10.0, -5.0);
        assert_eq!(hour.peak(), Some(-5.0), "no zero comes in");
        let mut later = Bar::default();
        later.hold(1_800.0, 30.0, 70.0);
        later.hold(0.0, 1_000.0, 1_000.0);
        hour.merge(&later);
        hour.merge(&Bar::default());
        assert_eq!(hour.held_s, 2_700.0);
        assert_eq!(
            hour.mean(),
            Some((900.0 * -10.0 + 1_800.0 * 30.0) / 2_700.0)
        );
        assert_eq!(hour.peak(), Some(70.0));
    }
}
