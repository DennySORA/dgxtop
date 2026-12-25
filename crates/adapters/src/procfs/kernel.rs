//! What the kernel tells of its own work. Only the System view shows it
//! (D-167).

use dgxtop_core::entity::{CPU, HOST, SCOPE_HOST};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use crate::files::{KeptFile, Root, missing};
use crate::rows::{Rows, numbers};
use crate::told::next_place;

/// What the CPUs and the host did since the boot, and what waits now, by the
/// rows of `/proc/stat`.
const WORK: [(&str, Metric, &str); 4] = [
    ("intr ", Metric::CpuInterrupts, CPU),
    ("ctxt ", Metric::CpuContextSwitches, CPU),
    ("processes ", Metric::CpuTasksStarted, HOST),
    ("procs_blocked ", Metric::CpuTasksBlocked, HOST),
];
#[derive(Debug)]
pub(super) struct Kernel {
    work: KeptFile,
    /// The place of the first of [`WORK`].
    first: u32,
}

impl Kernel {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            work: root.keep("/proc/stat"),
            first: 0,
        }
    }

    pub(super) fn discover(&mut self, found: &mut Catalog) {
        self.first = next_place(found);
        for (row, metric, entity) in WORK {
            let id = format!("procfs:stat:{}", row.trim_end());
            let series = Series::new(metric, entity, SCOPE_HOST);
            let source = Source::new(id, series, ReadGroup::Kernel);
            let is_level = metric.unit() == Unit::Count;
            found.add(if is_level { source } else { source.derived() });
        }
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let text = self.work.text(buffer);
        let mut rows = text.map(Rows::new).map_err(|error| missing(&error));
        for (place, (head, metric, _)) in (self.first..).zip(WORK) {
            readings.tell(place, work(&mut rows, head, metric));
        }
    }
}

/// The number on the row that begins with `head`: what `metric` is a rate
/// of, or how many there are now.
fn work(
    rows: &mut Result<Rows<'_>, Missing>,
    head: &str,
    metric: Metric,
) -> Result<Sample, Missing> {
    let rows = rows.as_mut().map_err(|why| *why)?;
    let [number] = numbers(rows.after(head).ok_or(Missing::Unsupported)?)?;
    Ok(match metric.unit() {
        Unit::Count => Sample::Level(Scalar::Whole(number)),
        _ => Sample::Count(number),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    /// What is told of each of [`WORK`].
    fn told(tree: &Tree) -> Vec<Result<Sample, Missing>> {
        let mut kernel = Kernel::new(&tree.root());
        let mut found = Catalog::default();
        kernel.discover(&mut found);
        let metrics = found.sources.iter().map(|source| source.series.metric);
        assert!(metrics.eq(WORK.iter().map(|(_, metric, _)| *metric)));
        let mut readings = Readings::new(ReadGroup::Kernel, 0);
        kernel.read(&mut Vec::new(), &mut readings);
        readings
            .values
            .iter()
            .map(|reading| reading.sample)
            .collect()
    }

    #[test]
    fn what_grows_is_a_counter_and_what_waits_is_a_level() {
        let tree = Tree::new("kernel-work");
        assert_eq!(told(&tree), [Err(Missing::Removed); WORK.len()]);
        let stat = "cpu  1 1 1 1 1 1 1 1\nintr 900 5 0 7\nctxt 8000\nbtime 1\n\
            processes 70\nprocs_running 2\nprocs_blocked 3\n";
        tree.write("/proc/stat", stat);
        let counted = [900, 8_000, 70].map(|count| Ok(Sample::Count(count)));
        let told = told(&tree);
        assert_eq!(told[..3], counted);
        assert_eq!(told[3], Ok(Sample::Level(Scalar::Whole(3))));
    }
}
