//! The jobs that stopped working on their GPU and still hold its memory: one
//! that hangs looks like this, and nobody else says so.
//!
//! Many a job rests now and then, while it saves or evaluates. So a rest
//! counts once it is much longer than any the same job had before. One that
//! came back from a long rest waits for its work, as a service does: it is
//! not told of again.

use std::collections::BTreeMap;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::process_table::{GpuUsageKind, ProcessRow, ProcessTable};

const MINUTE_NS: u64 = 60 * NANOS_PER_SECOND;
/// Shorter pauses belong to the work.
const PAUSE_NS: u64 = MINUTE_NS;
/// What worked for less was a try, or somebody at a prompt.
const LEAST_WORK_NS: u64 = 30 * MINUTE_NS;
const LEAST_REST_NS: u64 = 15 * MINUTE_NS;
/// So many times as long as the longest rest before.
const UNUSUAL: u64 = 3;

/// A job that rests for unusually long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rest {
    pub(crate) process: ProcessKey,
    pub(crate) name: String,
    /// Since when, on the boot clock.
    pub(crate) since_ns: u64,
    /// What it holds of the GPUs' memory.
    pub(crate) memory_bytes: u64,
}

/// The processes that only compute and have worked on a GPU.
#[derive(Debug, Default)]
pub(super) struct Jobs(BTreeMap<ProcessKey, Job>);

#[derive(Debug)]
struct Job {
    /// Its work and the pauses in it.
    worked_ns: u64,
    /// When it was last seen at work, on the boot clock.
    last_work_ns: u64,
    longest_rest_ns: u64,
    /// What it is told of with, while it rests for unusually long.
    rest: Option<Rest>,
}

impl Jobs {
    pub(super) fn observe(&mut self, table: &ProcessTable) {
        let mut listed = Vec::new();
        for row in &table.rows {
            listed.push(&row.key);
            if !is_a_job(row) {
                continue;
            }
            let at_ns = table.read_ns;
            if let Some(job) = self.0.get_mut(&row.key) {
                job.look(row, at_ns);
            } else if works(row) {
                self.0.insert(row.key.clone(), Job::began(at_ns));
            }
        }
        if !table.truncated {
            self.0.retain(|key, _| listed.contains(&key));
        }
    }

    pub(super) fn resting(&self) -> Vec<Rest> {
        self.0.values().filter_map(|job| job.rest.clone()).collect()
    }
}

/// Whether it computes and nothing else: what draws the desktop rests with
/// its user.
fn is_a_job(row: &ProcessRow) -> bool {
    let computes = |usage| usage == GpuUsageKind::Compute;
    !row.gpus.is_empty() && row.gpus.iter().all(|link| computes(link.usage))
}

/// Whether the driver saw it work since the look before.
fn works(row: &ProcessRow) -> bool {
    let mut shares = row.gpus.iter().filter_map(|link| link.utilization_percent);
    shares.any(|percent| percent > 0.0)
}

impl Job {
    const fn began(at_ns: u64) -> Self {
        Self {
            worked_ns: 0,
            last_work_ns: at_ns,
            longest_rest_ns: 0,
            rest: None,
        }
    }

    fn look(&mut self, row: &ProcessRow, at_ns: u64) {
        let rested_ns = at_ns.saturating_sub(self.last_work_ns);
        if works(row) {
            if rested_ns <= PAUSE_NS {
                self.worked_ns += rested_ns;
            } else {
                self.longest_rest_ns = self.longest_rest_ns.max(rested_ns);
            }
            self.last_work_ns = at_ns;
            self.rest = None;
            return;
        }
        let is_unusual = self.worked_ns >= LEAST_WORK_NS
            && self.longest_rest_ns < LEAST_REST_NS
            && rested_ns >= LEAST_REST_NS.max(UNUSUAL * self.longest_rest_ns);
        let held = row.gpus.iter().filter_map(|link| link.memory_bytes);
        self.rest = is_unusual.then(|| Rest {
            process: row.key.clone(),
            name: row.name.clone(),
            since_ns: self.last_work_ns,
            memory_bytes: held.sum(),
        });
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::{gpu_process, process_table};

    use super::*;

    const GPU: &str = "gpu:GPU-aaaa1111";

    /// One process on a GPU, looked at every ten seconds.
    #[derive(Default)]
    struct Watch {
        jobs: Jobs,
        now_s: u64,
        usage: Option<GpuUsageKind>,
    }

    impl Watch {
        /// For how many minutes it was told to rest at the end of `minutes`
        /// at `percent`.
        fn told(&mut self, minutes: u64, percent: Option<f64>) -> Option<u64> {
            for _ in 0..minutes * 6 {
                self.now_s += 10;
                let mut row = gpu_process(7, "train", &[(GPU, Some(1 << 30))]);
                row.gpus[0].utilization_percent = percent;
                row.gpus[0].usage = self.usage.unwrap_or(GpuUsageKind::Compute);
                let table = process_table(self.now_s * NANOS_PER_SECOND, vec![row]);
                self.jobs.observe(&table);
            }
            let resting = self.jobs.resting().pop()?;
            assert_eq!(resting.memory_bytes, 1 << 30);
            Some(self.now_s / 60 - resting.since_ns / MINUTE_NS)
        }
    }

    #[test]
    fn a_job_that_stopped_working_is_told_of_until_it_goes_on() {
        let mut watch = Watch::default();
        assert_eq!(watch.told(40, Some(97.0)), None);
        assert_eq!(watch.told(14, None), None, "it may be saving");
        assert_eq!(watch.told(1, Some(0.0)), Some(15));
        assert_eq!(watch.told(60, None), Some(75));
        assert_eq!(watch.told(1, Some(50.0)), None);
        watch
            .jobs
            .observe(&process_table(9_999 * NANOS_PER_SECOND, Vec::new()));
        assert!(watch.jobs.0.is_empty(), "it is over");
    }

    /// One that evaluates for eight minutes after each hour of work is told
    /// of when it rests for much longer.
    #[test]
    fn a_rest_like_the_ones_before_is_nothing_new() {
        let mut watch = Watch::default();
        watch.told(60, Some(97.0));
        assert_eq!(watch.told(8, None), None);
        watch.told(60, Some(97.0));
        assert_eq!(watch.told(23, None), None);
        assert_eq!(watch.told(3, None), Some(26));
    }

    #[test]
    fn one_that_came_back_from_a_long_rest_is_told_of_once() {
        let mut watch = Watch::default();
        watch.told(60, Some(97.0));
        assert_eq!(watch.told(20, None), Some(20));
        watch.told(60, Some(97.0));
        assert_eq!(watch.told(600, None), None, "a service waits for work");
    }

    #[test]
    fn what_hardly_worked_or_draws_is_no_job() {
        let mut watch = Watch::default();
        watch.told(25, Some(97.0));
        assert_eq!(watch.told(60, None), None, "a try");
        let mut desktop = Watch {
            usage: Some(GpuUsageKind::ComputeAndGraphics),
            ..Watch::default()
        };
        desktop.told(60, Some(12.0));
        assert_eq!(desktop.told(60, None), None);
    }
}
