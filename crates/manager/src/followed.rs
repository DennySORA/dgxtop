//! The processes the procfs `process` group is asked about: the ones a GPU
//! lists and the runs the process history still follows, also after they
//! left their GPU. Nothing shows or keeps any other process, so none is
//! read.

use std::collections::BTreeSet;
use std::sync::Arc;

use dgxtop_core::naming::entity;
use dgxtop_core::observation::{BatchStatus, MAX_NAMED_PROCESSES};
use dgxtop_core::ports::IngressBatch;
use dgxtop_core::process_model::ProcessHistoryModel;

#[derive(Debug, Default)]
pub(crate) struct FollowedProcesses {
    on_gpus: BTreeSet<i32>,
    live_runs: BTreeSet<i32>,
}

impl FollowedProcesses {
    /// Takes the GPUs' process lists of one complete read; whether they
    /// name a process nobody followed yet. A list that could not be read
    /// takes no process away.
    pub(crate) fn take_gpu_lists(&mut self, batches: &[Arc<IngressBatch>]) -> bool {
        let listed: BTreeSet<i32> = batches
            .iter()
            .flat_map(|batch| &batch.batch().records)
            .filter_map(|record| entity::parse_gpu_pid(record.key.entity_id.as_str()))
            .map(|(_, pid)| pid)
            .filter(|pid| *pid > 0)
            .collect();
        let news = listed
            .iter()
            .any(|pid| !self.on_gpus.contains(pid) && !self.live_runs.contains(pid));
        let complete = batches
            .iter()
            .all(|batch| batch.batch().status != BatchStatus::Failed);
        if complete {
            self.on_gpus = listed;
        } else {
            self.on_gpus.extend(listed);
        }
        news
    }

    /// Takes the runs `model` still follows.
    pub(crate) fn take_live_runs(&mut self, model: &ProcessHistoryModel) {
        self.live_runs = model
            .runs
            .iter()
            .take_while(|run| run.live)
            .map(|run| run.key.pid.get())
            .collect();
    }

    /// The PIDs one read names: the GPUs' first, as many as it may.
    pub(crate) fn pids(&self) -> Vec<i32> {
        self.on_gpus
            .iter()
            .chain(self.live_runs.difference(&self.on_gpus))
            .copied()
            .take(MAX_NAMED_PROCESSES)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::observation::ObservationBatch;
    use dgxtop_core::testing::{ObservationBuilder, batch_of, metric_key};

    fn lists(pids: &[i32]) -> ObservationBatch {
        let records = pids
            .iter()
            .map(|pid| {
                let key = metric_key(
                    &format!("gpupid:GPU-a:{pid}"),
                    "process.gpu.memory_allocated",
                    "gpu:GPU-a",
                );
                ObservationBuilder::new(key, "nvml", "nvml:GPU-a:process.memory_allocated")
                    .u64(1)
                    .build()
            })
            .collect();
        batch_of("nvml", "process", 1, records)
    }

    fn take(followed: &mut FollowedProcesses, batch: ObservationBatch) -> bool {
        followed.take_gpu_lists(&[Arc::new(IngressBatch::new(batch, None))])
    }

    #[test]
    fn a_process_new_on_a_gpu_is_news_once() {
        let mut followed = FollowedProcesses::default();
        assert!(take(&mut followed, lists(&[7, 5])));
        assert!(!take(&mut followed, lists(&[5, 7])));
        assert_eq!(followed.pids(), [5, 7]);
        assert!(
            !take(&mut followed, lists(&[5])),
            "one that left is no news"
        );
        assert_eq!(followed.pids(), [5]);
    }

    #[test]
    fn an_unread_list_takes_no_process_away() {
        let mut followed = FollowedProcesses::default();
        take(&mut followed, lists(&[5, 7]));
        let mut failed = lists(&[]);
        failed.status = BatchStatus::Failed;
        take(&mut followed, failed);
        assert_eq!(followed.pids(), [5, 7]);
    }

    #[test]
    fn a_read_names_as_many_as_it_may_the_gpus_first() {
        let mut followed = FollowedProcesses {
            live_runs: BTreeSet::from([1]),
            ..FollowedProcesses::default()
        };
        take(&mut followed, lists(&[9]));
        assert_eq!(followed.pids(), [9, 1]);
        take(&mut followed, lists(&(2..=300).collect::<Vec<i32>>()));
        assert_eq!(followed.pids().len(), MAX_NAMED_PROCESSES);
        assert!(!followed.pids().contains(&1));
    }
}
