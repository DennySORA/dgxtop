//! The CPUs: what their time goes into (`/proc/stat`) and how fast they run
//! (cpufreq).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::num::ParseIntError;
use std::ops::Range;

use dgxtop_core::entity::{
    CPU, Entity, EntityKind, HOST, SCOPE_HOST, attributes, cpu_core, scope_core,
};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::{Answer, Catalog, Missing, ReadGroup, Readings, Remark, Sample, Source};

use crate::files::{KeptFile, Root, missing};
use crate::rows::{Rows, numbers};
use crate::told::{fail, lacks, next_place, tell_row, with_facts};

pub(super) const CPUS: &str = "/sys/devices/system/cpu";
/// How the row of all CPUs together begins.
const TOGETHER: &str = "cpu ";
const SHARES: [Metric; 5] = [
    Metric::CpuUtilizationTotal,
    Metric::CpuUtilizationUser,
    Metric::CpuUtilizationSystem,
    Metric::CpuUtilizationIowait,
    Metric::CpuUtilizationSteal,
];
const KHZ_IN_A_MHZ: f64 = 1_000.0;

#[derive(Debug)]
pub(super) struct Cpus {
    times: KeptFile,
    /// By their numbers; one that is switched off has no row.
    cores: BTreeMap<u32, Core>,
    places: Range<u32>,
}

/// A logical CPU.
#[derive(Debug)]
struct Core {
    /// How its row begins.
    head: String,
    /// What the sensors call its package and the physical core it is on.
    /// Both stay while it is switched on.
    package: Option<u32>,
    physical: Option<u32>,
    clock: Option<Clock>,
    /// The place of the first of its [`SHARES`].
    shares: u32,
}

/// How fast a logical CPU runs and may run, by its cpufreq driver.
#[derive(Debug)]
struct Clock {
    now: KeptFile,
    /// Whether `now` is the mean by the CPU's own counters (D-136).
    is_counted: bool,
    maximum: Scalar,
    limit: KeptFile,
    /// What `limit` said at the last look.
    allowed: Option<Scalar>,
    /// Its driver went, so there may be another.
    is_gone: bool,
    /// The place of what it runs at. The maximum is the next, the limit the
    /// one after that.
    first: u32,
}

impl Cpus {
    pub(super) fn new(root: &Root) -> Self {
        Self {
            times: root.keep("/proc/stat"),
            cores: BTreeMap::new(),
            places: 0..0,
        }
    }

    pub(super) fn discover(&mut self, root: &Root, buffer: &mut Vec<u8>, found: &mut Catalog) {
        match self.times.start(buffer).map(switched_on) {
            Ok(numbers) => {
                self.cores.retain(|number, _| numbers.contains(number));
                for number in numbers {
                    let new = || Core::new(root, number);
                    self.cores.entry(number).or_insert_with(new);
                }
            }
            Err(error) if self.cores.is_empty() => return lacks(found, "cpu", &error),
            // They are the ones of the last look.
            Err(_) => {}
        }
        let first = next_place(found);
        let entity = Entity::new(CPU, EntityKind::Host, "All CPUs").within(HOST);
        found.entities.push(entity);
        add_shares(found, "cpu", &Series::new(SHARES[0], CPU, SCOPE_HOST));
        for (number, core) in &mut self.cores {
            core.discover(root, *number, buffer, found);
        }
        self.places = first..next_place(found);
    }

    /// Those that are switched on.
    pub(super) fn numbers(&self) -> impl Iterator<Item = u32> {
        self.cores.keys().copied()
    }

    /// The packages, each with the first of its CPUs.
    pub(super) fn one_of_each_package(&self) -> BTreeMap<u32, u32> {
        let cores = self.cores.iter().rev();
        cores
            .filter_map(|(number, core)| Some((core.package?, *number)))
            .collect()
    }

    pub(super) fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        if self.places.is_empty() {
            return;
        }
        let text = match self.times.start(buffer) {
            Ok(text) => text,
            Err(error) => return fail(readings, &self.places, &error),
        };
        let mut rows = Rows::new(text);
        tell_row(readings, self.places.start, shares(rows.after(TOGETHER)));
        for core in self.cores.values() {
            tell_row(readings, core.shares, shares(rows.after(&core.head)));
        }
        let clocks = self
            .cores
            .values_mut()
            .filter_map(|core| core.clock.as_mut());
        for clock in clocks {
            clock.read(buffer, readings);
        }
    }
}

/// The logical CPUs that have a row of their own.
fn switched_on(text: &str) -> BTreeSet<u32> {
    let number = |row: &str| row.strip_prefix("cpu")?.split(' ').next()?.parse().ok();
    text.lines().filter_map(number).collect()
}

/// Adds the shares of the CPU `name` and returns the place of the first.
fn add_shares(found: &mut Catalog, name: &str, series: &Series) -> u32 {
    let places = SHARES.map(|metric| {
        let id = format!("procfs:{name}:user");
        found.add(Source::new(id, series.of(metric), ReadGroup::Cpu).derived())
    });
    places[0]
}

/// The [`SHARES`] of a CPU's time. A guest's time is in its host's `user`
/// already.
fn shares(row: Option<&str>) -> Result<[Sample; SHARES.len()], Missing> {
    let times = numbers::<8>(row.ok_or(Missing::Removed)?)?;
    let [
        user,
        nice,
        system,
        _idle,
        iowait,
        interrupts,
        softirqs,
        steal,
    ] = times;
    let sum = |parts: &[u64]| {
        let add = |sum: u64, part: &u64| sum.saturating_add(*part);
        parts.iter().fold(0, add)
    };
    let whole = sum(&times);
    let parts = [
        sum(&[user, nice, system, interrupts, softirqs, steal]),
        sum(&[user, nice]),
        sum(&[system, interrupts, softirqs]),
        iowait,
        steal,
    ];
    Ok(parts.map(|part| Sample::Share { part, whole }))
}

impl Core {
    fn new(root: &Root, number: u32) -> Self {
        let fact = |name: &str| {
            let fact = root.word(&format!("{CPUS}/cpu{number}/topology/{name}"))?;
            fact.parse().ok()
        };
        Self {
            head: format!("cpu{number} "),
            package: fact("physical_package_id"),
            physical: fact("core_id"),
            clock: None,
            shares: 0,
        }
    }

    fn discover(&mut self, root: &Root, number: u32, buffer: &mut Vec<u8>, found: &mut Catalog) {
        let name = format!("CPU {number}");
        let entity = Entity::new(cpu_core(number), EntityKind::CpuCore, name).within(CPU);
        let facts = [
            (attributes::PHYSICAL_PACKAGE, self.package),
            (attributes::CORE_ID, self.physical),
        ];
        let entity = with_facts(entity, facts);
        let series = Series::new(SHARES[0], entity.id.clone(), scope_core(number));
        found.entities.push(entity);
        self.shares = add_shares(found, &format!("cpu{number}"), &series);
        if self.clock.as_ref().is_none_or(|clock| clock.is_gone) {
            self.clock = Clock::of(root, number);
        }
        if let Some(clock) = &mut self.clock {
            clock.discover(number, &series, buffer, found);
        }
    }
}

impl Clock {
    fn of(root: &Root, number: u32) -> Option<Self> {
        let path = |name: &str| format!("{CPUS}/cpu{number}/cpufreq/{name}");
        let maximum = root.word(&path("cpuinfo_max_freq"))?.parse().ok()?;
        // Only an arm64 kernel has it, and there `scaling_cur_freq` is what
        // was asked for.
        let counted = path("cpuinfo_avg_freq");
        let is_counted = root.exists(&counted);
        let now = if is_counted {
            counted
        } else {
            path("scaling_cur_freq")
        };
        Some(Self {
            now: root.keep(&now),
            is_counted,
            maximum: megahertz(maximum),
            limit: root.keep(&path("scaling_max_freq")),
            allowed: None,
            is_gone: false,
            first: 0,
        })
    }

    fn discover(
        &mut self,
        number: u32,
        series: &Series,
        buffer: &mut Vec<u8>,
        found: &mut Catalog,
    ) {
        let source = |channel: &str, metric| {
            let id = format!("procfs:cpu{number}:{channel}");
            Source::new(id, series.of(metric), ReadGroup::Cpu)
        };
        let (channel, remark) = if self.is_counted {
            ("cpuinfo_avg_freq", Remark::CountedFrequency)
        } else {
            ("scaling_cur_freq", Remark::DriverDefinedFrequency)
        };
        let now = source(channel, Metric::CpuFrequencyCurrent);
        self.first = found.add(now.usable().remarked(remark));
        found.add(source("cpuinfo_max_freq", Metric::CpuFrequencyMaximum));
        // The owner or the firmware can change it while dgxtop runs.
        self.allowed = self.limit.number(buffer).ok().map(megahertz);
        if self.allowed.is_some() {
            found.add(source("scaling_max_freq", Metric::CpuFrequencyLimit));
        }
    }

    fn read(&mut self, buffer: &mut Vec<u8>, readings: &mut Readings) {
        let now = running_at(self.now.start(buffer));
        self.is_gone = now == Some(Err(Missing::Removed));
        if let Some(now) = now {
            readings.level(self.first, now);
        }
        readings.level(self.first + 1, Ok(self.maximum));
        if let Some(allowed) = self.allowed {
            readings.level(self.first + 2, Ok(allowed));
        }
    }
}

/// What a CPU runs at; `None` for an idle one, which counted nothing there is
/// a mean of.
fn running_at(read: io::Result<&str>) -> Option<Answer> {
    match read {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => None,
        Err(error) => Some(Err(missing(&error))),
        Ok(text) => {
            let kilohertz = text.trim().parse();
            let kilohertz = kilohertz.map_err(|_error: ParseIntError| Missing::Invalid);
            Some(kilohertz.map(megahertz))
        }
    }
}

fn megahertz(kilohertz: u64) -> Scalar {
    Scalar::Real(kilohertz.to_f64_lossy() / KHZ_IN_A_MHZ)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    #[test]
    fn a_row_tells_where_the_time_went() {
        let row = shares(Some(" 100 20 30 1000 50 6 7 8 90 10")).unwrap();
        let whole = 100 + 20 + 30 + 1_000 + 50 + 6 + 7 + 8;
        let parts = [100 + 20 + 30 + 6 + 7 + 8, 120, 30 + 6 + 7, 50, 8];
        assert_eq!(row, parts.map(|part| Sample::Share { part, whole }));
        assert_eq!(shares(None), Err(Missing::Removed));
        assert_eq!(shares(Some("1 2 3 4 5 6 7")), Err(Missing::Unsupported));
        assert_eq!(shares(Some("1 2 3 4 x 6 7 8")), Err(Missing::Invalid));
    }

    #[test]
    fn an_idle_cpu_has_no_mean_frequency() {
        let idle = io::Error::from(io::ErrorKind::WouldBlock);
        assert_eq!(running_at(Err(idle)), None);
        let gone = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(running_at(Err(gone)), Some(Err(Missing::Removed)));
        let running = running_at(Ok("3400000\n"));
        assert_eq!(running, Some(Ok(Scalar::Real(3_400.0))));
        assert_eq!(running_at(Ok("fast\n")), Some(Err(Missing::Invalid)));
    }

    struct Rig {
        tree: Tree,
        cpus: Cpus,
    }

    impl Rig {
        /// Three CPUs, of which the second is switched off.
        fn new(name: &str) -> Self {
            let tree = Tree::new(&format!("cpu-{name}"));
            let rig = Self {
                cpus: Cpus::new(&tree.root()),
                tree,
            };
            rig.times("cpu0 1 1 1 1 1 1 1 1\ncpu2 2 2 2 2 2 2 2 2\n");
            rig
        }

        fn times(&self, rows: &str) {
            let text = format!("cpu  3 3 3 3 3 3 3 3\n{rows}intr 5\n");
            self.tree.write("/proc/stat", &text);
        }

        fn tell(&self, file: &str, text: &str) {
            self.tree.write(&format!("{CPUS}/{file}"), text);
        }

        fn discover(&mut self) -> Catalog {
            let mut found = Catalog::default();
            let root = self.tree.root();
            self.cpus.discover(&root, &mut Vec::new(), &mut found);
            found
        }

        /// What the sources of `found` tell now, by their ids.
        fn told(&mut self, found: &Catalog, id: &str) -> Vec<Result<Sample, Missing>> {
            let mut readings = Readings::new(ReadGroup::Cpu, 0);
            self.cpus.read(&mut Vec::new(), &mut readings);
            let is_asked = |place: u32| found.sources[place as usize].id.as_str() == id;
            let asked = readings.values.iter().filter(|it| is_asked(it.source));
            asked.map(|reading| reading.sample).collect()
        }
    }

    #[test]
    fn a_cpu_knows_its_place() {
        let mut rig = Rig::new("place");
        rig.tell("cpu2/topology/physical_package_id", "1\n");
        rig.tell("cpu2/topology/core_id", "8\n");
        let found = rig.discover();
        let names: Vec<&str> = found.entities.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(names, ["cpu", "cpu.core.0", "cpu.core.2"]);
        let place = |entity: &Entity| {
            [attributes::PHYSICAL_PACKAGE, attributes::CORE_ID]
                .map(|key| entity.attribute(key).map(str::to_owned))
        };
        assert_eq!(place(&found.entities[1]), [None, None]);
        let told = ["1", "8"].map(|it| Some(it.to_owned()));
        assert_eq!(place(&found.entities[2]), told);
    }

    #[test]
    fn a_cpu_switched_off_takes_nothing_with_it() {
        let mut rig = Rig::new("off");
        let found = rig.discover();
        assert_eq!(found.sources.len(), 3 * SHARES.len());
        let share = |part, whole| Ok(Sample::Share { part, whole });
        assert_eq!(rig.told(&found, "procfs:cpu2:user")[1], share(4, 16));
        rig.times("cpu0 1 1 1 1 1 1 1 1\n");
        assert_eq!(rig.told(&found, "procfs:cpu0:user")[1], share(2, 8));
        let gone = rig.told(&found, "procfs:cpu2:user");
        assert_eq!(gone, [Err(Missing::Removed); SHARES.len()]);
        assert_eq!(rig.discover().sources.len(), 2 * SHARES.len());
        rig.tree.spoil("/proc/stat");
        assert_eq!(rig.discover().sources.len(), 2 * SHARES.len());
        let unread = rig.told(&found, "procfs:cpu:user");
        assert_eq!(unread, [Err(Missing::Invalid); SHARES.len()]);
    }

    #[test]
    fn a_frequency_is_the_counted_one_where_there_is_one() {
        let mut rig = Rig::new("clock");
        for (file, kilohertz) in [
            ("cpu0/cpufreq/cpuinfo_max_freq", "5000000\n"),
            ("cpu0/cpufreq/scaling_cur_freq", "3000000\n"),
            ("cpu0/cpufreq/scaling_max_freq", "4500000\n"),
            ("cpu2/cpufreq/cpuinfo_max_freq", "4000000\n"),
            ("cpu2/cpufreq/scaling_cur_freq", "4000000\n"),
            ("cpu2/cpufreq/cpuinfo_avg_freq", "1500000\n"),
        ] {
            rig.tell(file, kilohertz);
        }
        let found = rig.discover();
        let level = |megahertz| [Ok(Sample::Level(Scalar::Real(megahertz)))];
        for (id, megahertz) in [
            ("procfs:cpu0:scaling_cur_freq", 3_000.0),
            ("procfs:cpu0:cpuinfo_max_freq", 5_000.0),
            ("procfs:cpu0:scaling_max_freq", 4_500.0),
            ("procfs:cpu2:cpuinfo_avg_freq", 1_500.0),
            ("procfs:cpu2:cpuinfo_max_freq", 4_000.0),
        ] {
            assert_eq!(rig.told(&found, id), level(megahertz), "{id}");
        }
        let remark = |id: &str| {
            let source = found.sources.iter().find(|it| it.id.as_str() == id);
            source.unwrap().remark
        };
        let counted = remark("procfs:cpu2:cpuinfo_avg_freq");
        assert_eq!(counted, Some(Remark::CountedFrequency));
        let driver = remark("procfs:cpu0:scaling_cur_freq");
        assert_eq!(driver, Some(Remark::DriverDefinedFrequency));

        rig.tell("cpu0/cpufreq/scaling_max_freq", "2000000\n");
        assert_eq!(rig.discover(), found, "a limit is no news");
        let limit = rig.told(&found, "procfs:cpu0:scaling_max_freq");
        assert_eq!(limit, level(2_000.0));
    }

    #[test]
    fn a_new_driver_is_found_once_the_old_one_went() {
        let mut rig = Rig::new("driver");
        rig.tell("cpu0/cpufreq/cpuinfo_max_freq", "5000000\n");
        rig.tell("cpu0/cpufreq/scaling_cur_freq", "3000000\n");
        rig.tell("cpu0/cpufreq/cpuinfo_avg_freq", "1500000\n");
        let found = rig.discover();
        let counted = format!("{CPUS}/cpu0/cpufreq/cpuinfo_avg_freq");
        rig.tree.remove(&counted);
        let gone = rig.told(&found, "procfs:cpu0:cpuinfo_avg_freq");
        assert_eq!(gone, [Err(Missing::Removed)]);
        let found = rig.discover();
        let now = rig.told(&found, "procfs:cpu0:scaling_cur_freq");
        assert_eq!(now, [Ok(Sample::Level(Scalar::Real(3_000.0)))]);
    }
}
