//! The Overview History's bars (D-82).
//!
//! The history keeps each Overview series in every bar size (1 minute to
//! 24 hours, [`Tier`]), aligned to the local clock, each size with its
//! latest [`crate::tiers::TIER_BUCKETS`]. A bucket carries what makes
//! merging exact: the time it holds a value, the time-weighted sum, the
//! lowest and the highest value. Its mean is the sum over the time held,
//! so a bar is the mean of the time it actually holds, whatever it was
//! merged from.

use crate::entity;
use crate::identity::Series;
use crate::metric::Metric;
use crate::num::ToF64Lossy;
use crate::tiers::Tier;

/// The metrics the Overview History and the GPU History chart or summarize
/// (D-46, D-48, D-50, D-106, D-135, D-137, D-148): the only series the
/// history keeps.
pub const OVERVIEW_METRICS: [Metric; 20] = [
    Metric::CpuUtilizationTotal,
    Metric::MemoryUsed,
    Metric::MemoryPressureSomeAvg10,
    Metric::MemoryPressureFullAvg10,
    Metric::CpuTemperaturePackage,
    Metric::SocTemperature,
    Metric::HostPowerTotal,
    Metric::CpuPowerPackage,
    Metric::GpuUtilizationCompute,
    Metric::GpuUtilizationMemoryBusy,
    Metric::GpuMemoryFbUsed,
    Metric::GpuMemoryProcessAllocated,
    Metric::GpuTemperature,
    Metric::GpuFanSpeed,
    Metric::GpuPowerDraw,
    Metric::DiskTemperature,
    Metric::DiskReadBps,
    Metric::DiskWriteBps,
    Metric::NetRxBps,
    Metric::NetTxBps,
];

/// Most series the history keeps. The hosts have about sixty; every new
/// container brings an interface of its own, so the ones whose data ended
/// first give way.
pub const MAX_OVERVIEW_SERIES: usize = 256;

/// Whether the history keeps `series`: one of [`OVERVIEW_METRICS`], and of
/// the CPU only the whole (the history view charts the total, never each
/// core).
#[must_use]
pub fn is_overview_series(series: &Series) -> bool {
    OVERVIEW_METRICS.contains(&series.metric)
        && (series.metric != Metric::CpuUtilizationTotal || series.entity.as_str() == entity::CPU)
}

/// A span of one series' time, merged exactly from what it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverviewBucket {
    /// UTC start, aligned to its size's step on the local clock.
    pub start_utc_ns: i64,
    /// Time the series held a value in it.
    pub covered_ns: u64,
    /// Σ value × time held, in value-nanoseconds.
    pub weighted_sum: f64,
    /// Lowest and highest value held; `±∞` while it holds none.
    pub minimum: f64,
    pub maximum: f64,
}

impl OverviewBucket {
    /// An empty bucket starting at `start_utc_ns`.
    #[must_use]
    pub const fn new(start_utc_ns: i64) -> Self {
        Self {
            start_utc_ns,
            covered_ns: 0,
            weighted_sum: 0.0,
            minimum: f64::INFINITY,
            maximum: f64::NEG_INFINITY,
        }
    }

    /// Takes in `value` held for `held_ns`.
    pub fn hold(&mut self, value: f64, held_ns: u64) {
        if held_ns == 0 {
            return;
        }
        self.covered_ns = self.covered_ns.saturating_add(held_ns);
        self.weighted_sum += value * held_ns.to_f64_lossy();
        self.minimum = self.minimum.min(value);
        self.maximum = self.maximum.max(value);
    }

    /// Takes in everything `other` holds; its start stays.
    pub const fn merge(&mut self, other: &Self) {
        self.covered_ns = self.covered_ns.saturating_add(other.covered_ns);
        self.weighted_sum += other.weighted_sum;
        self.minimum = self.minimum.min(other.minimum);
        self.maximum = self.maximum.max(other.maximum);
    }

    /// Whether it holds no time of the series.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.covered_ns == 0
    }

    /// The mean over the time it holds; `None` when empty.
    #[must_use]
    pub fn mean(&self) -> Option<f64> {
        (!self.is_empty()).then(|| self.weighted_sum / self.covered_ns.to_f64_lossy())
    }

    /// The highest value held.
    #[must_use]
    pub fn peak(&self) -> Option<f64> {
        (!self.is_empty()).then_some(self.maximum)
    }

    /// The lowest value held.
    #[must_use]
    pub fn low(&self) -> Option<f64> {
        (!self.is_empty()).then_some(self.minimum)
    }
}

/// Buckets of one series on their way to or from the history's file.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredSeries {
    pub series: Series,
    pub buckets: Vec<(Tier, OverviewBucket)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60_000_000_000;

    fn held(start: i64, value: f64, held_ns: u64) -> OverviewBucket {
        let mut bucket = OverviewBucket::new(start);
        bucket.hold(value, held_ns);
        bucket
    }

    /// Means and peaks merge without loss: a bucket that holds 45 minutes
    /// is the mean of those 45 minutes, whatever it is merged from.
    #[test]
    fn merging_is_exact_over_the_time_held() {
        let mut hour = OverviewBucket::new(0);
        assert!(hour.is_empty());
        assert_eq!((hour.mean(), hour.peak(), hour.low()), (None, None, None));
        hour.merge(&held(0, 10.0, 15 * MINUTE));
        hour.merge(&held(15, 30.0, 30 * MINUTE));
        hour.merge(&OverviewBucket::new(99));
        hour.hold(1_000.0, 0);
        assert_eq!(hour.start_utc_ns, 0, "the start stays");
        assert_eq!(hour.covered_ns, 45 * MINUTE);
        let expected = (10.0 * 15.0 + 30.0 * 30.0) / 45.0;
        assert!((hour.mean().unwrap() - expected).abs() < 1e-9);
        assert_eq!(hour.peak(), Some(30.0));
        assert_eq!(hour.low(), Some(10.0));
    }

    #[test]
    fn the_history_keeps_the_whole_cpu_and_no_core() {
        let kept = |metric, entity: &str| is_overview_series(&Series::new(metric, entity, "any"));
        assert!(kept(Metric::CpuUtilizationTotal, entity::CPU));
        assert!(!kept(Metric::CpuUtilizationTotal, "cpu.core.3"));
        assert!(kept(Metric::GpuPowerDraw, "gpu:GPU-1"));
        assert!(kept(Metric::MemoryPressureSomeAvg10, entity::MEMORY));
        assert!(!kept(Metric::MemoryPressureSomeAvg60, entity::MEMORY));
        assert!(!kept(Metric::CpuTemperatureCluster, "cpu.package.0"));
    }
}
