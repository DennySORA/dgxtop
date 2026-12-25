//! How the process table is looked at: which processes it lists, in which
//! order, and which one is selected.
//!
//! The readings hold every process on a GPU, so a key that sorts, filters
//! or selects shows with the next frame.

use std::cmp::Ordering;

use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::text::ProcessFilter;
use dgxtop_core::view::{ProcessGpuView, ProcessRowView, ProcessesView};

use super::FilterText;

/// What the processes are sorted by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Sort {
    #[default]
    GpuMemory,
    GpuUtilization,
    Cpu,
    Memory,
    Pid,
}

impl Sort {
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::GpuMemory => Self::GpuUtilization,
            Self::GpuUtilization => Self::Cpu,
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Pid,
            Self::Pid => Self::GpuMemory,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::GpuMemory => "GPU memory",
            Self::GpuUtilization => "GPU util",
            Self::Cpu => "CPU %",
            Self::Memory => "RSS",
            Self::Pid => "PID",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ProcessList {
    pub selected: Option<ProcessKey>,
    /// Keeps the processes whose name or PID hold it.
    pub filter: FilterText,
    /// The GPU whose processes show, by its label; every GPU's without one.
    pub gpu: Option<(EntityId, String)>,
    pub sort: Sort,
    pub ascending: bool,
}

impl ProcessList {
    /// The processes it lists, in its order.
    pub(crate) fn rows<'a>(&self, view: &'a ProcessesView) -> Vec<&'a ProcessRowView> {
        let filter = ProcessFilter::new(self.filter.text());
        let listed = |row: &&ProcessRowView| {
            self.gpus_of(row).next().is_some() && filter.keeps(&row.name, row.key.pid.get())
        };
        let mut rows: Vec<&ProcessRowView> = view.rows.iter().filter(listed).collect();
        rows.sort_by(|left, right| self.compare(left, right));
        rows
    }

    /// The GPUs `row` is listed for.
    pub(crate) fn gpus_of<'a>(
        &self,
        row: &'a ProcessRowView,
    ) -> impl Iterator<Item = &'a ProcessGpuView> {
        let only = self.gpu.as_ref().map(|(gpu, _)| gpu);
        row.gpus
            .iter()
            .filter(move |gpu| only.is_none_or(|only| *only == gpu.gpu_entity_id))
    }

    /// Lists the processes of the next GPU that has any, or of all after
    /// the last.
    pub(crate) fn next_gpu(&mut self, view: &ProcessesView) {
        let mut gpus: Vec<(EntityId, String)> = Vec::new();
        for gpu in view.rows.iter().flat_map(|row| &row.gpus) {
            if !gpus.iter().any(|(known, _)| *known == gpu.gpu_entity_id) {
                gpus.push((gpu.gpu_entity_id.clone(), gpu.gpu_label.clone()));
            }
        }
        // `GPU 2` before `GPU 10`.
        gpus.sort_by(|(_, left), (_, right)| (left.len(), left).cmp(&(right.len(), right)));
        let next = self.gpu.as_ref().map_or(0, |(shown, _)| {
            let found = gpus.iter().position(|(gpu, _)| gpu == shown);
            found.map_or(0, |index| index + 1)
        });
        self.gpu = gpus.into_iter().nth(next);
    }

    /// Whoever holds no such value comes last in either direction: an
    /// unread process is neither the heaviest nor the lightest.
    fn compare(&self, left: &ProcessRowView, right: &ProcessRowView) -> Ordering {
        let by = match self.sort {
            Sort::Pid => self.directed(left.key.pid.cmp(&right.key.pid)),
            Sort::GpuMemory => {
                self.known_first(left.gpu_memory_bytes(), right.gpu_memory_bytes(), u64::cmp)
            }
            Sort::GpuUtilization => {
                self.known_first(utilization(left), utilization(right), f64::total_cmp)
            }
            Sort::Cpu => self.known_first(left.cpu_percent, right.cpu_percent, f64::total_cmp),
            Sort::Memory => self.known_first(left.rss_bytes, right.rss_bytes, u64::cmp),
        };
        by.then_with(|| left.key.cmp(&right.key))
    }

    fn known_first<T>(
        &self,
        left: Option<T>,
        right: Option<T>,
        compare: impl Fn(&T, &T) -> Ordering,
    ) -> Ordering {
        match (left, right) {
            (Some(left), Some(right)) => self.directed(compare(&left, &right)),
            (left, right) => right.is_some().cmp(&left.is_some()),
        }
    }

    const fn directed(&self, ordering: Ordering) -> Ordering {
        if self.ascending {
            ordering
        } else {
            ordering.reverse()
        }
    }
}

/// Its use of the GPU it uses most.
fn utilization(row: &ProcessRowView) -> Option<f64> {
    let used = row.gpus.iter().filter_map(|gpu| gpu.utilization_percent);
    used.max_by(f64::total_cmp)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::canonical::GpuUsageKind;
    use dgxtop_core::testing::test_process_key;

    use super::*;

    fn gpu(index: usize, utilization: Option<f64>, memory: Option<u64>) -> ProcessGpuView {
        ProcessGpuView {
            gpu_entity_id: EntityId::new(format!("gpu:GPU-{index}")).unwrap(),
            gpu_label: format!("GPU {index}"),
            usage: GpuUsageKind::Compute,
            utilization_percent: utilization,
            encoder_percent: None,
            decoder_percent: None,
            memory_bytes: memory,
        }
    }

    fn row(pid: i64, name: &str, gpus: Vec<ProcessGpuView>) -> ProcessRowView {
        ProcessRowView {
            key: test_process_key(pid),
            name: name.to_owned(),
            user: "me".to_owned(),
            state: None,
            cpu_percent: None,
            rss_bytes: None,
            missing_reason: None,
            gpus,
            color_slot: None,
        }
    }

    fn view(rows: Vec<ProcessRowView>) -> ProcessesView {
        ProcessesView {
            rows,
            truncated: false,
        }
    }

    fn pids(list: &ProcessList, view: &ProcessesView) -> Vec<i32> {
        let rows = list.rows(view);
        rows.iter().map(|row| row.key.pid.get()).collect()
    }

    #[test]
    fn it_sorts_by_sums_and_maxima_with_the_unread_last() {
        let two = vec![gpu(0, Some(10.0), Some(4)), gpu(1, Some(90.0), Some(4))];
        let view = view(vec![
            row(3, "unread", vec![gpu(0, None, None)]),
            row(2, "one", vec![gpu(0, Some(50.0), Some(6))]),
            row(1, "two", two),
        ]);
        let mut list = ProcessList::default();
        assert_eq!(pids(&list, &view), [1, 2, 3], "GPU memory, the most first");
        list.ascending = true;
        assert_eq!(pids(&list, &view), [2, 1, 3]);
        list.sort = list.sort.next();
        assert_eq!(pids(&list, &view), [2, 1, 3], "GPU utilization");
        list.ascending = false;
        assert_eq!(pids(&list, &view), [1, 2, 3]);
        list.sort = Sort::Memory;
        assert_eq!(pids(&list, &view), [1, 2, 3], "none known: by identity");
        list.sort = Sort::Pid;
        assert_eq!(pids(&list, &view), [3, 2, 1]);
    }

    #[test]
    fn filters_compose_and_the_gpus_come_in_turn() {
        let view = view(vec![
            row(10, "python3", vec![gpu(0, None, Some(1))]),
            row(11, "Python-train", vec![gpu(10, None, Some(2))]),
            row(
                12,
                "torchrun",
                vec![gpu(0, None, Some(3)), gpu(2, None, None)],
            ),
        ]);
        let mut list = ProcessList::default();
        list.filter.paste(" PY ");
        assert_eq!(pids(&list, &view), [11, 10]);
        list.next_gpu(&view);
        assert_eq!(pids(&list, &view), [10]);
        let mut shown = Vec::new();
        for _ in 0..4 {
            shown.push(list.gpu.as_ref().map(|(_, label)| label.clone()));
            list.next_gpu(&view);
        }
        let labels: Vec<Option<&str>> = shown.iter().map(Option::as_deref).collect();
        assert_eq!(labels, [Some("GPU 0"), Some("GPU 2"), Some("GPU 10"), None]);
        list.filter = FilterText::default();
        assert_eq!(list.gpus_of(&view.rows[2]).count(), 1, "GPU 0 alone");
    }
}
