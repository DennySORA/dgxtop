//! The share of time tasks stalled waiting for the CPU, for memory or for
//! I/O (`/proc/pressure`, D-135).

use dgxtop_core::entity::{HOST, MEMORY, SCOPE_HOST, SCOPE_SYSTEM};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::Scalar;
use dgxtop_core::pressure::{PRESSURE_WINDOWS, PressureKind, PressureResource};
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use crate::files::{KeptFile, Root, missing};
use crate::rows::Rows;
use crate::told::{lacks, tell_row};

#[derive(Debug)]
pub(super) struct Pressure {
    resource: PressureResource,
    file: KeptFile,
    /// The rows the kernel writes, each with the place of its first average.
    rows: Vec<(PressureKind, u32)>,
}

impl Pressure {
    pub(super) fn new(root: &Root, resource: PressureResource) -> Self {
        Self {
            resource,
            file: root.keep(&format!("/proc/pressure/{}", resource.kernel_name())),
            rows: Vec::new(),
        }
    }

    /// A kernel without it has no such file, or one that only says so.
    pub(super) fn discover(&mut self, buffer: &mut Vec<u8>, found: &mut Catalog) {
        self.rows.clear();
        let name = self.resource.kernel_name();
        let mut text = match self.file.start(buffer) {
            Ok(text) => Rows::new(text),
            Err(error) => return lacks(found, &format!("pressure.{name}"), &error),
        };
        let (entity, scope, group) = match self.resource {
            PressureResource::Cpu => (HOST, SCOPE_HOST, ReadGroup::Cpu),
            PressureResource::Memory => (MEMORY, SCOPE_SYSTEM, ReadGroup::Memory),
            PressureResource::Io => (HOST, SCOPE_HOST, ReadGroup::Disk),
        };
        for kind in self.resource.kinds() {
            if text.after(kind.kernel_name()).is_none() {
                continue;
            }
            let places = PRESSURE_WINDOWS.map(|window| {
                let metric = self.resource.metric(*kind, window)?;
                let (kind, window) = (kind.kernel_name(), window.kernel_name());
                let id = format!("procfs:pressure.{name}:{kind}.{window}");
                Some(found.add(Source::new(id, Series::new(metric, entity, scope), group)))
            });
            self.rows.extend(places[0].map(|first| (*kind, first)));
        }
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        if self.rows.is_empty() {
            return;
        }
        let mut text = self
            .file
            .start(buffer)
            .map(Rows::new)
            .map_err(|error| missing(&error));
        for (kind, first) in &self.rows {
            let row = match &mut text {
                Ok(rows) => rows.after(kind.kernel_name()).ok_or(Missing::Removed),
                Err(why) => Err(*why),
            };
            tell_row(readings, *first, row.and_then(averages));
        }
    }
}

/// `avg10=0.00 avg60=0.02 avg300=0.17 total=5213`, in percent.
fn averages(row: &str) -> Result<[Sample; PRESSURE_WINDOWS.len()], Missing> {
    let mut words = row.split_ascii_whitespace();
    let mut averages = [Sample::Count(0); PRESSURE_WINDOWS.len()];
    for (average, window) in averages.iter_mut().zip(PRESSURE_WINDOWS) {
        let word = words
            .next()
            .and_then(|word| word.strip_prefix(window.kernel_name()));
        let percent = word.and_then(|word| word.strip_prefix('=')?.parse().ok());
        let valid = percent.filter(|percent| (0.0..=100.0).contains(percent));
        *average = Sample::Level(Scalar::Real(valid.ok_or(Missing::Invalid)?));
    }
    Ok(averages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    const SOME: &str = "some avg10=1.50 avg60=0.02 avg300=100.00 total=5213\n";

    #[test]
    fn averages_are_percentages() {
        let level = |percent| Sample::Level(Scalar::Real(percent));
        let row = SOME.strip_prefix("some").unwrap();
        assert_eq!(averages(row), Ok([1.5, 0.02, 100.0].map(level)));
        for broken in ["", "avg10=1 avg60=2", "avg60=1 avg10=1 avg300=1"] {
            assert_eq!(averages(broken), Err(Missing::Invalid), "{broken}");
        }
        let too_much = row.replace("1.50", "100.01");
        assert_eq!(averages(&too_much), Err(Missing::Invalid));
    }

    /// An older kernel writes no `full` for the CPU, and one started without
    /// it has the file and an error in it.
    #[test]
    fn only_the_rows_there_are_have_sources() {
        let tree = Tree::new("pressure");
        let mut pressure = Pressure::new(&tree.root(), PressureResource::Cpu);
        let mut buffer = Vec::new();
        let mut look = |pressure: &mut Pressure| {
            let mut found = Catalog::default();
            pressure.discover(&mut buffer, &mut found);
            let mut readings = Readings::new(ReadGroup::Cpu, 0);
            pressure.read(&mut buffer, &mut readings);
            (found, readings.values)
        };
        let (found, values) = look(&mut pressure);
        assert_eq!((found.absent.len(), values.len()), (1, 0));
        tree.write("/proc/pressure/cpu", SOME);
        let (found, values) = look(&mut pressure);
        assert_eq!((found.sources.len(), values.len()), (3, 3));
        let id = found.sources[0].id.as_str();
        assert_eq!(id, "procfs:pressure.cpu:some.avg10");
        tree.write("/proc/pressure/cpu", "full avg10=0 avg60=0 avg300=0\n");
        let mut readings = Readings::new(ReadGroup::Cpu, 0);
        pressure.read(&mut Vec::new(), &mut readings);
        assert_eq!(readings.values[2].sample, Err(Missing::Removed));
    }
}
