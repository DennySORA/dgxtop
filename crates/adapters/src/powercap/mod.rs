//! The energy counters of `/sys/class/powercap` and what the packages may
//! draw: Intel's RAPL, which AMD's Zen has under the same name.
//!
//! A counter holds microjoules since some moment and starts again past the
//! range it declares. Only root may read it: anyone else is refused, which
//! is no zero.

pub(crate) mod quick;

use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{self, Entity, EntityKind, HOST, SCOPE_PLATFORM, attributes};
use dgxtop_core::identity::{Pid, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::reading::{Adapter, Catalog, ReadGroup, Readings, Remark, Sample, Source};

use crate::files::{KeptFile, Root};

const CLASS: &str = "/sys/class/powercap";
const CONTROL_TYPE: &str = "intel-rapl";
/// The first constraint of a package is the one that holds for long.
const LIMIT: &str = "constraint_0_power_limit_uw";

/// Reads what the CPU packages and the whole platform took.
pub struct Powercap {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    told: Option<Catalog>,
    /// By the places of their sources.
    files: Vec<Kept>,
    buffer: Vec<u8>,
}

#[derive(Debug)]
struct Kept {
    file: KeptFile,
    holds: Holds,
}

/// What a file of a domain holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// The energy taken. It counts from zero again past `modulus`, which is
    /// zero where the driver does not say: nothing follows then from a count
    /// that went back.
    Energy { modulus: u64 },
    /// The microwatts it may draw.
    Limit,
}

impl fmt::Debug for Powercap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Powercap");
        debug.field("files", &self.files).finish_non_exhaustive()
    }
}

impl Powercap {
    #[must_use]
    pub const fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        Self {
            root,
            clock,
            told: None,
            files: Vec::new(),
            buffer: Vec::new(),
        }
    }
}

/// The CPU package a domain's name means; not `package-0-die-1`, a part of
/// one.
fn package(name: &str) -> Option<u32> {
    name.strip_prefix("package-")?.parse().ok()
}

/// Whether it is a whole domain. Those below it are parts of it, and those
/// of another control type count the same again.
fn is_whole(zone: &str) -> bool {
    let number = zone
        .strip_prefix(CONTROL_TYPE)
        .and_then(|it| it.strip_prefix(':'));
    number.is_some_and(|number| number.parse::<u32>().is_ok())
}

/// What the domain `zone` measures if it is called `name`.
fn source(zone: &str, name: &str) -> Option<Source> {
    let source = |series| {
        Source::new(
            format!("powercap:{zone}:energy_uj"),
            series,
            ReadGroup::Energy,
        )
        .derived()
        .remarked(Remark::PowerFromEnergy)
    };
    if let Some(package) = package(name) {
        let entity = entity::cpu_package(package);
        let scope = entity::scope_package(package);
        return Some(source(Series::new(Metric::CpuPowerPackage, entity, scope)));
    }
    // What the platform covers differs from one machine to the next.
    let platform = || Series::new(Metric::CpuPowerPlatform, HOST, SCOPE_PLATFORM);
    (name == "psys").then(|| source(platform()).usable())
}

/// What the package that the domain `zone` is may draw. It is read with the
/// energy: the group of the mainboard is `hwmon`'s, and no reader is asked
/// for one that is not its own.
fn limit_source(zone: &str, name: &str) -> Option<Source> {
    let package = package(name)?;
    let (entity, scope) = (entity::cpu_package(package), entity::scope_package(package));
    let series = Series::new(Metric::CpuPowerLimit, entity, scope);
    let id = format!("powercap:{zone}:{LIMIT}");
    Some(Source::new(id, series, ReadGroup::Energy))
}

impl Adapter for Powercap {
    fn discover(&mut self) -> Option<Catalog> {
        let mut found = Catalog::default();
        let mut files = Vec::new();
        let mut zones = self.root.names(CLASS).unwrap_or_default();
        zones.retain(|zone| is_whole(zone));
        for zone in zones {
            let folder = format!("{CLASS}/{zone}");
            let counter = format!("{folder}/energy_uj");
            let Some(name) = self.root.label(&format!("{folder}/name")) else {
                continue;
            };
            let Some(source) = source(&zone, &name).filter(|_| self.root.exists(&counter)) else {
                continue;
            };
            let range = self.root.word(&format!("{folder}/max_energy_range_uj"));
            let modulus = range.and_then(|range| range.parse().ok()).unwrap_or(0);
            let mut domain = Entity::new(
                entity::power_domain(&zone),
                EntityKind::PowerDomain,
                name.as_str(),
            )
            .with("control_type", CONTROL_TYPE);
            if let Ok(device) = self.root.real_path(&folder) {
                domain = domain.with(attributes::DEVICE, device.display().to_string());
            }
            if modulus > 0 {
                domain = domain.with("max_energy_range_uj", modulus.to_string());
            }
            found
                .entities
                .extend(package(&name).map(Entity::cpu_package));
            found.entities.push(domain.clone().with("name", name));
            found.add(source);
            files.push(Kept {
                file: self.root.keep(&counter),
                holds: Holds::Energy { modulus },
            });
            let limit = format!("{folder}/{LIMIT}");
            if let Some(source) =
                limit_source(&zone, &domain.name).filter(|_| self.root.exists(&limit))
            {
                found.add(source);
                files.push(Kept {
                    file: self.root.keep(&limit),
                    holds: Holds::Limit,
                });
            }
        }
        if files.is_empty() {
            found = Catalog::nothing("powercap", "this machine has no energy counter");
        }
        if self.told.as_ref() == Some(&found) {
            return None;
        }
        self.files = files;
        self.told = Some(found.clone());
        Some(found)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        if group != ReadGroup::Energy {
            return readings;
        }
        for (place, Kept { file, holds }) in (0..).zip(&mut self.files) {
            match *holds {
                Holds::Energy { modulus } => {
                    let counted = file.number(&mut self.buffer);
                    let counted = counted.map(|counted| Sample::Energy { counted, modulus });
                    readings.tell(place, counted);
                }
                Holds::Limit => readings.level(place, file.level(&mut self.buffer, 1e6)),
            }
        }
        readings
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::metric::Scalar;
    use dgxtop_core::reading::{AdapterId, Missing, Quality, SampleKind};
    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::files::tests::Tree;

    const RANGE: u64 = 262_143_328_850;

    fn domain(tree: &Tree, zone: &str, name: &str, counted: &str) {
        let folder = format!("/sys/devices/virtual/powercap/{zone}");
        tree.write(&format!("{folder}/name"), &format!("{name}\n"));
        tree.write(&format!("{folder}/energy_uj"), &format!("{counted}\n"));
        let range = format!("{RANGE}\n");
        tree.write(&format!("{folder}/max_energy_range_uj"), &range);
        tree.link(&format!("{CLASS}/{zone}"), &folder);
    }

    fn powercap(tree: &Tree) -> Powercap {
        Powercap::new(tree.root(), FakeClock::new(5))
    }

    fn samples(powercap: &mut Powercap) -> Vec<Result<Sample, Missing>> {
        let readings = powercap.read(ReadGroup::Energy, &[]);
        assert_eq!(readings.at_ns, 5);
        readings.values.iter().map(|value| value.sample).collect()
    }

    #[test]
    fn the_packages_and_the_platform_are_told_and_nothing_twice() {
        let tree = Tree::new("powercap-domains");
        domain(&tree, "intel-rapl:0", "package-0", "18446744073709551615");
        domain(&tree, "intel-rapl:0:0", "core", "1");
        domain(&tree, "intel-rapl:1", "psys", "7");
        domain(&tree, "intel-rapl:2", "package-0-die-1", "2");
        domain(&tree, "intel-rapl-mmio:0", "package-0", "3");
        tree.write("/sys/class/powercap/intel-rapl/enabled", "1\n");
        let mut powercap = powercap(&tree);
        let catalog = powercap.discover().unwrap();
        let told: Vec<_> = catalog
            .sources
            .iter()
            .map(|source| (source.id.as_str(), &source.series, source.quality))
            .collect();
        let package = Series::new(Metric::CpuPowerPackage, "cpu.package.0", "package:0");
        let platform = Series::new(Metric::CpuPowerPlatform, "host", "platform");
        assert_eq!(
            told,
            [
                (
                    "powercap:intel-rapl:0:energy_uj",
                    &package,
                    Quality::Verified
                ),
                (
                    "powercap:intel-rapl:1:energy_uj",
                    &platform,
                    Quality::Usable
                ),
            ]
        );
        assert!(catalog.sources.iter().all(|source| {
            source.kind == SampleKind::Derived && source.remark == Some(Remark::PowerFromEnergy)
        }));
        let domain = &catalog.entities[1];
        assert_eq!(domain.id.as_str(), "power:intel-rapl:0");
        assert_eq!(domain.attribute("name"), Some("package-0"));
        assert_eq!(
            domain.number("max_energy_range_uj"),
            Some(RANGE),
            "{domain:?}"
        );
        let energy = |counted| {
            Ok(Sample::Energy {
                counted,
                modulus: RANGE,
            })
        };
        assert_eq!(samples(&mut powercap), [energy(u64::MAX), energy(7)]);
        assert_eq!(powercap.discover(), None, "nothing new is not told again");
    }

    #[test]
    fn a_count_it_cannot_have_is_no_zero_and_no_range_is_no_guess() {
        let tree = Tree::new("powercap-refused");
        domain(&tree, "intel-rapl:0", "package-0", "refused");
        tree.remove("/sys/devices/virtual/powercap/intel-rapl:0/max_energy_range_uj");
        let mut powercap = powercap(&tree);
        assert_eq!(powercap.discover().unwrap().sources.len(), 1);
        assert_eq!(powercap.files[0].holds, Holds::Energy { modulus: 0 });
        assert_eq!(samples(&mut powercap), [Err(Missing::Invalid)]);
    }

    #[test]
    fn a_package_tells_what_it_may_draw() {
        let tree = Tree::new("powercap-limit");
        domain(&tree, "intel-rapl:0", "package-0", "5");
        let limit = format!("{CLASS}/intel-rapl:0/{LIMIT}");
        tree.write(&limit, "125000000\n");
        let mut powercap = powercap(&tree);
        let catalog = powercap.discover().unwrap();
        let source = &catalog.sources[1];
        assert_eq!(source.series.metric, Metric::CpuPowerLimit);
        // Nobody asks an adapter for a group that is not its own.
        let groups = AdapterId::Powercap.groups();
        for source in &catalog.sources {
            assert!(groups.contains(&source.group), "{source:?}");
        }
        let modulus = RANGE;
        let counted = Sample::Energy {
            counted: 5,
            modulus,
        };
        let watts = Sample::Level(Scalar::Real(125.0));
        assert_eq!(samples(&mut powercap), [Ok(counted), Ok(watts)]);
    }

    #[test]
    fn a_machine_without_a_counter_says_so() {
        let tree = Tree::new("powercap-none");
        let mut powercap = powercap(&tree);
        let catalog = powercap.discover().unwrap();
        assert_eq!(catalog.sources, []);
        assert_eq!(catalog.absent[0].what, "powercap");
        assert_eq!(powercap.discover(), None);
        assert_eq!(samples(&mut powercap), []);
    }
}
