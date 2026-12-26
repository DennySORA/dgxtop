//! What the history keeps of the GPU processes, as the Manager reads it
//! (D-79).
//!
//! The runs with their whole-life figures and the processes holding a color
//! come in one model that is shared and never changes, the bars only of the
//! run the screen shows.

use std::sync::Arc;

use crate::bars::{Bar, BarSize, Stretch, Window};
use crate::identity::{EntityId, ProcessKey};
use crate::process_history::{RunFigures, RunInfo, RunMetric};

/// The run the screen shows, and over which bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    pub key: ProcessKey,
    pub stretch: Stretch,
    /// The bars that show.
    pub count: usize,
    /// The last second everything is known of, UTC: where a run that goes on
    /// ends.
    pub latest_s: i64,
}

/// One listed run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub info: RunInfo,
    /// Everything it used over its life.
    pub whole: RunFigures,
}

/// What the page of one run shows.
#[derive(Debug, Clone, PartialEq)]
pub struct RunDetail {
    pub run: Arc<RunRow>,
    /// The size asked for, or the one `Auto` chose.
    pub bar: BarSize,
    pub window: Window,
    /// The first and the last second it was seen, UTC.
    pub lived: (i64, i64),
    /// What it used in each bar of the window; a metric that it never told
    /// is left out.
    pub charts: Vec<(RunMetric, Vec<Bar>)>,
}

/// A GPU process that holds a color (D-64, D-65).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedProcess {
    /// Its color (`0..PROCESS_COLOR_SLOTS`); an exited process's may be a
    /// listed one's too.
    pub slot: u8,
    pub key: ProcessKey,
    pub pid: i32,
    pub name: String,
    /// Bytes on each GPU in the newest table; empty when it is not listed.
    pub current: Vec<(EntityId, u64)>,
}

impl TrackedProcess {
    /// Bytes it holds now on the GPUs `include` accepts.
    pub fn bytes_on(&self, include: impl Fn(&EntityId) -> bool) -> u64 {
        self.current
            .iter()
            .filter(|(gpu, _)| include(gpu))
            .fold(0, |sum, (_, bytes)| sum.saturating_add(*bytes))
    }

    #[must_use]
    pub const fn is_listed(&self) -> bool {
        !self.current.is_empty()
    }
}

/// The runs and the processes holding a color (module docs).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcessHistoryModel {
    /// Every run listed (at most `process_history::MAX_LISTED_RUNS`), the
    /// running ones first, each part the latest start first (D-115); the
    /// projection takes the ones its filter keeps, at most
    /// `view::MAX_RUN_ROWS` (D-113).
    pub runs: Vec<Arc<RunRow>>,
    /// Runs outlive dgxtop.
    pub kept_on_disk: bool,
    /// The long runs among them that ended since dgxtop started, the one
    /// that ended last at the end.
    pub finished: Vec<Arc<RunRow>>,
    /// The processes holding a color, in color order.
    pub tracked: Vec<TrackedProcess>,
    /// What the GPU processes without a color hold on each GPU, in GPU
    /// order: what the GPU's process list holds in all less what the
    /// processes holding a color hold of it, both of the table
    /// [`TrackedProcess::current`] is of, so the difference is never the
    /// time between two reads. A GPU whose list that table does not carry
    /// has no entry.
    pub other_gpu_bytes: Vec<(EntityId, u64)>,
}

impl ProcessHistoryModel {
    /// What the GPU processes without a color hold on the GPUs `include`
    /// accepts; `None` while the newest table carries the process list of
    /// none of them.
    pub fn other_bytes_on(&self, include: impl Fn(&EntityId) -> bool) -> Option<u64> {
        self.other_gpu_bytes
            .iter()
            .filter(|(gpu, _)| include(gpu))
            .map(|(_, bytes)| *bytes)
            .reduce(u64::saturating_add)
    }

    /// The color of `key` while it holds one.
    #[must_use]
    pub fn slot_of(&self, key: &ProcessKey) -> Option<u8> {
        self.tracked
            .iter()
            .find(|process| process.key == *key)
            .map(|process| process.slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::test_process_key as key;

    #[test]
    fn colors_and_held_bytes_come_from_the_tracked_processes() {
        let gpu = EntityId::from("gpu:GPU-aaaa");
        let other = EntityId::from("gpu:GPU-bbbb");
        let tracked = TrackedProcess {
            slot: 2,
            key: key(9),
            pid: 9,
            name: "train".to_owned(),
            current: vec![(gpu.clone(), 3), (other.clone(), 4)],
        };
        assert_eq!(tracked.bytes_on(|id| *id == gpu), 3);
        assert_eq!(tracked.bytes_on(|_| true), 7);
        assert!(tracked.is_listed());
        let model = ProcessHistoryModel {
            tracked: vec![tracked],
            other_gpu_bytes: vec![(gpu, 5), (other.clone(), 6)],
            ..ProcessHistoryModel::default()
        };
        assert_eq!(model.slot_of(&key(9)), Some(2));
        assert_eq!(model.slot_of(&key(1)), None);
        assert_eq!(model.other_bytes_on(|id| *id == other), Some(6));
        assert_eq!(model.other_bytes_on(|_| true), Some(11));
        assert_eq!(model.other_bytes_on(|_| false), None, "no list of these");
    }
}
