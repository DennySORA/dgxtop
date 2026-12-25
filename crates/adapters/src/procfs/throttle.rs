//! What slowed the CPUs down since the boot: heat, as an x86 kernel counts
//! it, or the firmware, as an arm64 CPU says of itself. Only the System view
//! shows it (D-167).

use dgxtop_core::entity::{CPU, Entity, SCOPE_HOST, scope_package};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Answer, Catalog, Missing, ReadGroup, Readings, Source};

use super::cpu::{CPUS, Cpus};
use crate::files::{KeptFile, Root};

#[derive(Debug, Default)]
pub(super) struct Throttle {
    /// The place of how long heat slowed a package down, and a file that
    /// tells it.
    packages: Vec<(u32, KeptFile)>,
    /// A file of each CPU, not 0 once it got less than was asked for.
    limits: Vec<KeptFile>,
    /// The place of how many of them are not.
    held_back: u32,
}

impl Throttle {
    pub(super) fn discover(&mut self, root: &Root, cpus: &Cpus, found: &mut Catalog) {
        self.packages.clear();
        for (package, cpu) in cpus.one_of_each_package() {
            // Every CPU of a package tells the same.
            let file = "package_throttle_total_time_ms";
            let path = format!("{CPUS}/cpu{cpu}/thermal_throttle/{file}");
            if root.exists(&path) {
                let entity = Entity::cpu_package(package);
                let scope = scope_package(package);
                let series = Series::new(Metric::CpuThrottleTime, entity.id.clone(), scope);
                found.entities.push(entity);
                let id = format!("procfs:cpu{cpu}:{file}");
                let place = found.add(Source::new(id, series, ReadGroup::Kernel));
                self.packages.push((place, root.keep(&path)));
            }
        }
        self.limits.clear();
        let limit = |cpu: u32| format!("{CPUS}/cpu{cpu}/cpufreq/perf_limited");
        // Without that register a CPU says so in words.
        let is_told = |cpu| {
            root.word(&limit(cpu))
                .is_some_and(|it| it.parse::<u64>().is_ok())
        };
        if cpus.numbers().next().is_some_and(is_told) {
            self.limits = cpus.numbers().map(|cpu| root.keep(&limit(cpu))).collect();
            let series = Series::new(Metric::CpuHeldBack, CPU, SCOPE_HOST);
            let source = Source::new("procfs:cpufreq:perf_limited", series, ReadGroup::Kernel);
            self.held_back = found.add(source.derived());
        }
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        for (place, time) in &mut self.packages {
            readings.level(*place, time.number(buffer).map(Scalar::Whole));
        }
        if !self.limits.is_empty() {
            readings.level(self.held_back, held_back(&mut self.limits, buffer));
        }
    }
}

/// How many of the CPUs were. One that was switched off since the last look
/// is none of them.
fn held_back(limits: &mut [KeptFile], buffer: &mut Vec<u8>) -> Answer {
    let mut count = Err(Missing::Removed);
    for limit in limits {
        match limit.number::<u64>(buffer) {
            Ok(limited) => count = Ok(count.unwrap_or(0) + u64::from(limited != 0)),
            Err(why) if count.is_err() => count = Err(why),
            Err(_) => {}
        }
    }
    count.map(Scalar::Whole)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::cpu_package;
    use dgxtop_core::reading::Sample;

    use super::*;
    use crate::files::tests::Tree;

    struct Rig {
        tree: Tree,
        cpus: Cpus,
        throttle: Throttle,
    }

    impl Rig {
        /// CPUs by the packages they are on.
        fn new(name: &str, packages: &[u32]) -> Self {
            let tree = Tree::new(&format!("throttle-{name}"));
            let rows = (0..packages.len()).map(|cpu| format!("cpu{cpu} 1 1 1 1 1 1 1 1\n"));
            tree.write("/proc/stat", &rows.collect::<String>());
            for (cpu, package) in packages.iter().enumerate() {
                let topology = format!("{CPUS}/cpu{cpu}/topology/physical_package_id");
                tree.write(&topology, &format!("{package}\n"));
            }
            Self {
                cpus: Cpus::new(&tree.root()),
                throttle: Throttle::default(),
                tree,
            }
        }

        fn say(&self, cpu: usize, file: &str, text: &str) {
            self.tree.write(&format!("{CPUS}/cpu{cpu}/{file}"), text);
        }

        fn discover(&mut self) -> Catalog {
            let root = self.tree.root();
            self.cpus
                .discover(&root, &mut Vec::new(), &mut Catalog::default());
            let mut found = Catalog::default();
            self.throttle.discover(&root, &self.cpus, &mut found);
            found
        }

        fn samples(&mut self) -> Vec<Result<Sample, Missing>> {
            let mut readings = Readings::new(ReadGroup::Kernel, 0);
            self.throttle.read(&mut Vec::new(), &mut readings);
            readings.values.iter().map(|it| it.sample).collect()
        }
    }

    const fn level(number: u64) -> Sample {
        Sample::Level(Scalar::Whole(number))
    }

    const HEAT: &str = "thermal_throttle/package_throttle_total_time_ms";
    const LIMITED: &str = "cpufreq/perf_limited";

    #[test]
    fn heat_is_told_once_for_each_package() {
        let mut rig = Rig::new("heat", &[0, 0, 1, 1]);
        assert_eq!(rig.discover(), Catalog::default(), "nobody counts it");
        for (cpu, time) in ["12\n", "12\n", "0\n", "0\n"].into_iter().enumerate() {
            rig.say(cpu, HEAT, time);
        }
        let found = rig.discover();
        let told = found.sources.iter().map(|it| {
            let series = &it.series;
            (series.entity.as_str(), series.scope.as_str())
        });
        let expected = [
            ("cpu.package.0", "package:0"),
            ("cpu.package.1", "package:1"),
        ];
        assert_eq!(told.collect::<Vec<_>>(), expected);
        assert_eq!(found.entities[1].id, cpu_package(1));
        assert_eq!(rig.samples(), [Ok(level(12)), Ok(level(0))]);
    }

    #[test]
    fn the_cpus_the_firmware_held_back_are_counted() {
        let mut rig = Rig::new("limited", &[0; 4]);
        for (cpu, limited) in ["0\n", "3\n", "1\n", "0\n"].into_iter().enumerate() {
            rig.say(cpu, LIMITED, limited);
        }
        let found = rig.discover();
        assert_eq!(found.sources[0].series.entity.as_str(), CPU);
        assert_eq!(rig.samples(), [Ok(level(2))]);
        // One of them is switched off.
        rig.tree.remove(&format!("{CPUS}/cpu2"));
        rig.discover();
        assert_eq!(rig.samples(), [Ok(level(1))]);
        // Nobody can be asked any more.
        rig.discover();
        for cpu in [0, 1, 3] {
            rig.tree.spoil(&format!("{CPUS}/cpu{cpu}/{LIMITED}"));
        }
        assert_eq!(rig.samples(), [Err(Missing::Invalid)]);
    }

    #[test]
    fn firmware_that_cannot_tell_is_not_asked() {
        let mut rig = Rig::new("unsupported", &[0; 2]);
        rig.say(0, LIMITED, "<unsupported>\n");
        rig.say(1, LIMITED, "<unsupported>\n");
        assert_eq!(rig.discover(), Catalog::default());
        assert_eq!(rig.samples(), []);
    }
}
