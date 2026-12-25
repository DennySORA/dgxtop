//! The host itself: what it is called, its CPU's name and how many tasks
//! want to run.

use dgxtop_core::entity::{Entity, EntityKind, HOST, SCOPE_HOST, attributes};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Catalog, Missing, ReadGroup, Readings, Sample, Source};

use super::arm_cores::arm_core_kinds;
use crate::files::{KeptFile, Root, missing};
use crate::told::tell_row;

const LOADS: [(&str, Metric); 5] = [
    ("1m", Metric::CpuLoad1m),
    ("5m", Metric::CpuLoad5m),
    ("15m", Metric::CpuLoad15m),
    ("running", Metric::CpuTasksRunning),
    ("total", Metric::CpuTasksTotal),
];

#[derive(Debug)]
pub(super) struct Host {
    /// Nothing of it changes before the next boot.
    entity: Entity,
    loads: KeptFile,
    /// The place of the first of [`LOADS`].
    first: u32,
}

impl Host {
    pub(super) fn new(root: &Root) -> Self {
        let name = root.word("/proc/sys/kernel/hostname");
        let ticks = rustix::param::clock_ticks_per_second();
        let mut entity = Entity::new(HOST, EntityKind::Host, name.unwrap_or_else(|| HOST.into()))
            .with(attributes::CLK_TCK, ticks.to_string());
        let cpuinfo = root.text("/proc/cpuinfo").unwrap_or_default();
        if let Some(model) = cpu_model(&cpuinfo) {
            entity = entity.with(attributes::CPU_MODEL, model);
        }
        Self {
            entity,
            loads: root.keep("/proc/loadavg"),
            first: 0,
        }
    }

    pub(super) fn discover(&mut self, found: &mut Catalog) {
        found.entities.push(self.entity.clone());
        let places = LOADS.map(|(channel, metric)| {
            let series = Series::new(metric, HOST, SCOPE_HOST);
            let id = format!("procfs:loadavg:{channel}");
            found.add(Source::new(id, series, ReadGroup::Cpu))
        });
        self.first = places[0];
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let text = self.loads.start(buffer).map_err(|error| missing(&error));
        let loads = text.and_then(|text| loads(text).ok_or(Missing::Invalid));
        tell_row(readings, self.first, loads);
    }
}

/// `1.81 4.08 3.96 11/1841 73921`: the tasks that wanted to run over one,
/// five and fifteen minutes, those that run now of all there are, and the
/// process that started last.
fn loads(text: &str) -> Option<[Sample; LOADS.len()]> {
    let mut words = text.split_ascii_whitespace();
    let mut mean = || Scalar::real(words.next()?.parse().ok()?);
    let means = [mean()?, mean()?, mean()?];
    let (running, total) = words.next()?.split_once('/')?;
    let [running, total] = [running.parse().ok()?, total.parse().ok()?].map(Scalar::Whole);
    let [one, five, fifteen] = means;
    Some([one, five, fifteen, running, total].map(Sample::Level))
}

/// What the kernel calls the CPU: its first `model name`. An arm64 kernel
/// writes none, only the kinds of its cores (D-132).
fn cpu_model(cpuinfo: &str) -> Option<String> {
    let mut facts = cpuinfo.lines().filter_map(|line| line.split_once(':'));
    let model = facts.find(|(key, model)| key.trim() == "model name" && !model.trim().is_empty());
    model
        .map(|(_, model)| model.trim().to_owned())
        .or_else(|| arm_core_kinds(cpuinfo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cpu_is_named_by_its_model_or_else_by_its_cores() {
        let desktop = "processor\t: 0\nmodel name\t: \nmodel name\t: Acme Core 9\n";
        assert_eq!(cpu_model(desktop).as_deref(), Some("Acme Core 9"));
        let arm = "processor\t: 0\nCPU implementer\t: 0x41\nCPU part\t: 0xd85\n";
        assert_eq!(cpu_model(arm).as_deref(), Some("1× Cortex-X925"));
        assert_eq!(cpu_model("flags\t: fpu\n"), None);
    }

    #[test]
    fn loads_are_real_and_tasks_are_whole() {
        let read = loads("1.81 4.08 3.96 11/1841 73921\n").unwrap();
        assert_eq!(read[0], Sample::Level(Scalar::Real(1.81)));
        assert_eq!(
            read[3..],
            [11, 1841].map(|it| Sample::Level(Scalar::Whole(it)))
        );
        for broken in ["", "1.81 4.08 nan 11/1841 1", "1 2 3 11 1", "1 2 3 x/9 1"] {
            assert_eq!(loads(broken), None, "{broken}");
        }
    }
}
