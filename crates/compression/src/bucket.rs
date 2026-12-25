//! What the tiered aggregation needs of a bucket (D-79): one algorithm
//! serves every series, so it knows a bucket only by its start and how two
//! merge. Each series brings its own bucket type; a process run's is
//! [`RunBucket`], an Overview series' [`OverviewBucket`] (D-82).

use dgxtop_core::overview_history::OverviewBucket;
use dgxtop_core::process_history::RunBucket;

/// A span of time's merged samples, of any size.
pub trait Bucket: Copy {
    /// An empty bucket starting at `start_utc_ns`.
    fn new(start_utc_ns: i64) -> Self;
    /// Its start, UTC, aligned to its size's step.
    fn start_utc_ns(&self) -> i64;
    /// Takes in every sample `other` holds.
    fn merge(&mut self, other: &Self);
}

impl Bucket for RunBucket {
    fn new(start_utc_ns: i64) -> Self {
        Self::new(start_utc_ns)
    }

    fn start_utc_ns(&self) -> i64 {
        self.start_utc_ns
    }

    fn merge(&mut self, other: &Self) {
        Self::merge(self, other);
    }
}

impl Bucket for OverviewBucket {
    fn new(start_utc_ns: i64) -> Self {
        Self::new(start_utc_ns)
    }

    fn start_utc_ns(&self) -> i64 {
        self.start_utc_ns
    }

    fn merge(&mut self, other: &Self) {
        Self::merge(self, other);
    }
}

/// `bucket` merged into a fresh bucket starting at `start_utc_ns`: the
/// first piece of a coarser bucket.
pub(crate) fn merged_at<B: Bucket>(start_utc_ns: i64, bucket: &B) -> B {
    let mut fresh = B::new(start_utc_ns);
    fresh.merge(bucket);
    fresh
}

/// A test bucket that only counts samples, to show the algorithm needs
/// nothing of a run's metrics.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) start_utc_ns: i64,
    pub(crate) samples: u32,
}

#[cfg(test)]
impl Bucket for Tally {
    fn new(start_utc_ns: i64) -> Self {
        Self {
            start_utc_ns,
            samples: 0,
        }
    }

    fn start_utc_ns(&self) -> i64 {
        self.start_utc_ns
    }

    fn merge(&mut self, other: &Self) {
        self.samples += other.samples;
    }
}

/// A test bucket that integrates a value over time.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Level {
    pub(crate) start_utc_ns: i64,
    /// Σ value × time.
    pub(crate) integral: f64,
    pub(crate) covered_ns: f64,
}

#[cfg(test)]
impl Level {
    pub(crate) fn mean(&self) -> Option<f64> {
        (self.covered_ns > 0.0).then(|| self.integral / self.covered_ns)
    }
}

#[cfg(test)]
impl Bucket for Level {
    fn new(start_utc_ns: i64) -> Self {
        Self {
            start_utc_ns,
            integral: 0.0,
            covered_ns: 0.0,
        }
    }

    fn start_utc_ns(&self) -> i64 {
        self.start_utc_ns
    }

    fn merge(&mut self, other: &Self) {
        self.integral += other.integral;
        self.covered_ns += other.covered_ns;
    }
}
