//! The thermal zones of `/sys/class/thermal`.
//!
//! A zone's type names the driver that made it, not the chip it sits on. A
//! CPU's zone counts as the package's only where the machine has one package
//! and one such zone. A GB10 calls every zone `acpitz`; which is which only
//! their names in the firmware's tables say.

use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{self, Entity, EntityKind, SCOPE_DEVICE, SCOPE_SOC, SOC, attributes};
use dgxtop_core::identity::{EntityId, Pid, Series, SourceId};
use dgxtop_core::metric::Metric;
use dgxtop_core::reading::{Adapter, Catalog, Missing, ReadGroup, Readings, Source};

use crate::files::{KeptFile, Root};

const CLASS: &str = "/sys/class/thermal";
const CPUS: &str = "/sys/devices/system/cpu";
/// The type of every zone the firmware's tables describe.
const ACPI_ZONE: &str = "acpitz";
/// The zones of a GB10's cores: the efficient and the fast ones of its first
/// ten CPUs, then of the other ten.
const GB10_CLUSTERS: [(&str, &str); 4] = [
    (r"\_TZ_.TS0E", "cluster:0e"),
    (r"\_TZ_.TS0P", "cluster:0p"),
    (r"\_TZ_.TS1E", "cluster:1e"),
    (r"\_TZ_.TS1P", "cluster:1p"),
];
const GB10_SOC: &str = r"\_TZ_.TSOC";
/// The part of its chip that is neither a core nor the GPU.
const GB10_UNCORE: &str = r"\_TZ_.TUNC";

/// Reads the zones that are known to measure the CPU, the `SoC` or a part of
/// it.
pub struct Thermal {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    /// The zones at the last look.
    seen: Vec<Zone>,
    told: Option<Catalog>,
    /// By the places of their sources; none of a zone that is switched off.
    temperatures: Vec<Option<KeptFile>>,
    buffer: Vec<u8>,
}

impl fmt::Debug for Thermal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Thermal");
        debug.field("zones", &self.seen).finish_non_exhaustive()
    }
}

/// What a zone says of itself. It is looked at anew each time: its number is
/// given to the next one when it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Zone {
    /// `thermal_zone0`.
    name: String,
    kind: String,
    /// Its name in the firmware's tables.
    acpi_path: Option<String>,
    is_disabled: bool,
}

impl Zone {
    fn of(root: &Root, name: String) -> Option<Self> {
        let folder = format!("{CLASS}/{name}");
        let kind = root.label(&format!("{folder}/type"))?;
        let mode = root.word(&format!("{folder}/mode"));
        Some(Self {
            acpi_path: (kind == ACPI_ZONE)
                .then(|| root.label(&format!("{folder}/device/path")))
                .flatten(),
            name,
            kind,
            is_disabled: mode.as_deref() == Some("disabled"),
        })
    }

    fn gb10_cluster(&self) -> Option<&'static str> {
        let path = self.acpi_path.as_deref()?;
        let mut clusters = GB10_CLUSTERS.iter();
        clusters.find(|(zone, _)| *zone == path).map(|(_, it)| *it)
    }

    /// What a screen calls its sensor.
    fn label(&self) -> &str {
        match self.acpi_path.as_deref() {
            Some(GB10_UNCORE) => "uncore",
            _ => &self.kind,
        }
    }

    fn is_intel_package(&self) -> bool {
        self.kind == "x86_pkg_temp"
    }

    fn is_arm_cpu(&self) -> bool {
        matches!(self.kind.as_str(), "cpu-thermal" | "cpu_thermal")
    }
}

/// What the zones of a machine mean, together.
#[derive(Debug, Clone, Copy)]
struct Machine {
    has_one_package: bool,
    intel_packages: usize,
    arm_cpus: usize,
    gb10_clusters: usize,
}

impl Machine {
    fn of(root: &Root, zones: &[Zone]) -> Self {
        let count = |is_one: fn(&Zone) -> bool| zones.iter().filter(|zone| is_one(zone)).count();
        Self {
            has_one_package: has_one_package(root).unwrap_or(false),
            intel_packages: count(Zone::is_intel_package),
            arm_cpus: count(Zone::is_arm_cpu),
            gb10_clusters: count(|zone| zone.gb10_cluster().is_some()),
        }
    }

    /// What `zone`, by its `key`, is the source of; `None` where nobody says
    /// what it measures.
    fn source(self, zone: &Zone, key: &str) -> Option<Source> {
        let source = |series| Source::new(source_id(key), series, ReadGroup::Zones);
        let package = || {
            let (package, scope) = (entity::cpu_package(0), entity::scope_package(0));
            Series::new(Metric::CpuTemperaturePackage, package, scope)
        };
        let soc = || Series::new(Metric::SocTemperature, SOC, SCOPE_SOC);
        // `coretemp` reads the same sensor and names the package it is of.
        if zone.is_intel_package() {
            let is_known = self.has_one_package && self.intel_packages == 1;
            return is_known.then(|| source(package()).ranked(1));
        }
        if zone.is_arm_cpu() {
            let is_known = self.has_one_package && self.arm_cpus == 1;
            return is_known.then(|| source(package()).usable().ranked(2));
        }
        if self.has_one_package && self.gb10_clusters == GB10_CLUSTERS.len() {
            if let Some(cluster) = zone.gb10_cluster() {
                let package = entity::cpu_package(0);
                let series = Series::new(Metric::CpuTemperatureCluster, package, cluster);
                return Some(source(series).usable());
            }
            if zone.acpi_path.as_deref() == Some(GB10_SOC) {
                return Some(source(soc()).usable());
            }
            if zone.acpi_path.as_deref() == Some(GB10_UNCORE) {
                let part = Series::new(Metric::BoardTemperature, sensor_id(key), SCOPE_DEVICE);
                return Some(source(part).usable());
            }
        }
        let rank = match zone.kind.to_ascii_lowercase().as_str() {
            "soc_thermal" | "soc-thermal" | "soc" => 0,
            "soc_max" => 1,
            _ => return None,
        };
        Some(source(soc()).usable().ranked(rank))
    }
}

fn source_id(key: &str) -> SourceId {
    format!("thermal:{key}:temp").into()
}

fn sensor_id(key: &str) -> EntityId {
    entity::sensor("thermal", key, "temp")
}

/// Whether the first CPU shares its package with all the others.
fn has_one_package(root: &Root) -> Option<bool> {
    let online = root.word(&format!("{CPUS}/online"))?;
    let first = online.split([',', '-']).next()?;
    let siblings = root.word(&format!("{CPUS}/cpu{first}/topology/package_cpus_list"))?;
    Some(siblings == online)
}

impl Thermal {
    #[must_use]
    pub const fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        Self {
            root,
            clock,
            seen: Vec::new(),
            told: None,
            temperatures: Vec::new(),
            buffer: Vec::new(),
        }
    }

    /// The zone as an entity of its own below what it measures, with its
    /// trip points.
    fn sensor(&self, zone: &Zone, key: &str) -> Entity {
        let folder = format!("{CLASS}/{}", zone.name);
        let mut sensor = Entity::new(sensor_id(key), EntityKind::Sensor, zone.label())
            .with("type", zone.kind.as_str())
            .with("zone", zone.name.as_str());
        if let Ok(place) = self.root.real_path(&folder) {
            sensor = sensor.with(attributes::DEVICE, place.display().to_string());
        }
        if let Some(policy) = self.root.label(&format!("{folder}/policy")) {
            sensor = sensor.with("policy", policy);
        }
        if let Some(path) = &zone.acpi_path {
            sensor = sensor.with("acpi_path", path.as_str());
        }
        for trip in 0_u32.. {
            let point = format!("{folder}/trip_point_{trip}");
            let Some(at) = self.root.word(&format!("{point}_temp")) else {
                break;
            };
            let kind = self.root.label(&format!("{point}_type"));
            let kind = kind.as_deref().unwrap_or("unknown");
            sensor = sensor.with(&format!("trip_{trip}"), format!("{kind} {at} mdegC"));
        }
        sensor
    }
}

impl Adapter for Thermal {
    fn discover(&mut self) -> Option<Catalog> {
        let names = self.root.names(CLASS).unwrap_or_default();
        let zones: Vec<Zone> = names
            .into_iter()
            .filter(|name| name.starts_with("thermal_zone"))
            .filter_map(|name| Zone::of(&self.root, name))
            .collect();
        if self.told.is_some() && zones == self.seen {
            return None;
        }
        let machine = Machine::of(&self.root, &zones);
        let mut found = Catalog::default();
        self.temperatures.clear();
        for zone in &zones {
            let folder = format!("{CLASS}/{}", zone.name);
            let device = format!("{folder}/device");
            let mut key = self.root.device_key(&zone.kind, &device);
            // Nothing but the number tells two of one type apart then.
            if found.sources.iter().any(|told| told.id == source_id(&key)) {
                key = format!("{key}#{}", zone.name);
            }
            let Some(source) = machine.source(zone, &key) else {
                continue;
            };
            let mut sensor = self.sensor(zone, &key);
            if source.series.entity != sensor.id {
                let measured = if source.series.entity.as_str() == SOC {
                    Entity::new(SOC, EntityKind::Soc, "SoC")
                } else {
                    Entity::cpu_package(0)
                };
                sensor = sensor.within(measured.id.clone());
                if !found.entities.contains(&measured) {
                    found.entities.push(measured);
                }
            }
            found.entities.push(sensor);
            found.add(source);
            let temperature = self.root.keep(&format!("{folder}/temp"));
            self.temperatures
                .push((!zone.is_disabled).then_some(temperature));
        }
        self.seen = zones;
        if found.sources.is_empty() {
            found = Catalog::nothing("thermal", "no zone says that it measures the CPU");
        }
        if self.told.as_ref() == Some(&found) {
            return None;
        }
        self.told = Some(found.clone());
        Some(found)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        for (place, temperature) in (0..).zip(&mut self.temperatures) {
            let answer = temperature
                .as_mut()
                .ok_or(Missing::Unsupported)
                .and_then(|file| file.level(&mut self.buffer, 1e3));
            readings.level(place, answer);
        }
        readings
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::metric::Scalar;
    use dgxtop_core::reading::{Answer, Quality, Sample};
    use dgxtop_core::testing::FakeClock;

    use super::*;
    use crate::files::tests::Tree;

    fn cpus(tree: &Tree, online: &str, siblings: &str) {
        tree.write(&format!("{CPUS}/online"), &format!("{online}\n"));
        let list = format!("{CPUS}/cpu0/topology/package_cpus_list");
        tree.write(&list, &format!("{siblings}\n"));
    }

    fn zone(tree: &Tree, number: u32, kind: &str, temperature: &str) -> String {
        let folder = format!("/sys/devices/virtual/thermal/thermal_zone{number}");
        tree.write(&format!("{folder}/type"), &format!("{kind}\n"));
        tree.write(&format!("{folder}/temp"), &format!("{temperature}\n"));
        tree.write(&format!("{folder}/mode"), "enabled\n");
        tree.link(&format!("{CLASS}/thermal_zone{number}"), &folder);
        folder
    }

    /// Zones called `acpitz`, by their names in the firmware's tables.
    fn acpi_zones(tree: &Tree, names: &[&str]) {
        for (number, name) in (0..).zip(names) {
            let folder = zone(tree, number, ACPI_ZONE, &format!("{}", 40_000 + number));
            let device = format!("/sys/devices/ACPI/LNXTHERM:{number:02}");
            tree.write(&format!("{device}/path"), &format!("\\_TZ_.{name}\n"));
            tree.link(&format!("{folder}/device"), &device);
        }
    }

    fn thermal(tree: &Tree) -> Thermal {
        Thermal::new(tree.root(), FakeClock::new(1))
    }

    /// The sources with what they tell, as `metric scope rank`.
    fn told(thermal: &mut Thermal) -> Vec<(String, String, Answer)> {
        let catalog = thermal.discover().unwrap();
        let readings = thermal.read(ReadGroup::Zones, &[]);
        assert_eq!(readings.values.len(), catalog.sources.len());
        let answers = readings.values.iter().map(|value| match value.sample {
            Ok(Sample::Level(level)) => Ok(level),
            Ok(other) => panic!("a temperature is a level, not {other:?}"),
            Err(why) => Err(why),
        });
        let sources = catalog.sources.iter().map(|source| {
            let series = &source.series;
            let what = format!("{} {} {}", series.metric, series.scope, source.rank);
            (source.id.to_string(), what)
        });
        let told = sources.zip(answers);
        told.map(|((id, what), answer)| (id, what, answer))
            .collect()
    }

    #[test]
    fn the_package_zone_counts_only_where_there_is_one_package() {
        let tree = Tree::new("thermal-intel");
        zone(&tree, 0, "acpitz", "27800");
        zone(&tree, 1, "iwlwifi_1", "35000");
        let folder = zone(&tree, 2, "x86_pkg_temp", "68000");
        tree.write(&format!("{folder}/policy"), "step_wise\n");
        tree.write(&format!("{folder}/trip_point_0_type"), "passive\n");
        tree.write(&format!("{folder}/trip_point_0_temp"), "-274000\n");
        cpus(&tree, "0-31", "0-31");
        let mut intel = thermal(&tree);
        assert_eq!(
            told(&mut intel),
            [(
                "thermal:x86_pkg_temp:temp".to_owned(),
                "cpu.temperature.package package:0 1".to_owned(),
                Ok(Scalar::Real(68.0))
            )]
        );
        let catalog = intel.told.clone().unwrap();
        assert_eq!(catalog.sources[0].quality, Quality::Verified);
        let sensor = &catalog.entities[1];
        assert_eq!(sensor.id.as_str(), "sensor:thermal:x86_pkg_temp:temp");
        assert_eq!(sensor.parent, Some("cpu.package.0".into()));
        assert_eq!(sensor.attribute("trip_0"), Some("passive -274000 mdegC"));
        assert_eq!(sensor.attribute("policy"), Some("step_wise"));
        assert_eq!(sensor.attribute("zone"), Some("thermal_zone2"));
        assert_eq!(intel.discover(), None);

        cpus(&tree, "0-31", "0-15");
        assert_eq!(told(&mut thermal(&tree)), [], "two packages");
        tree.remove(CPUS);
        assert_eq!(told(&mut thermal(&tree)), [], "nobody knows how many");
    }

    /// Its zones are all `acpitz`. That of its GPU is left out: the driver
    /// tells the same.
    #[test]
    fn the_zones_of_a_gb10_are_known_by_their_names_in_the_firmware() {
        let names = ["TSOC", "TS0E", "TS0P", "TS1E", "TS1P", "TGPU", "TUNC"];
        let tree = Tree::new("thermal-gb10");
        acpi_zones(&tree, &names);
        cpus(&tree, "0-19", "0-19");
        let mut gb10 = thermal(&tree);
        let whats: Vec<String> = told(&mut gb10).into_iter().map(|told| told.1).collect();
        assert_eq!(
            whats,
            [
                "soc.temperature soc 0",
                "cpu.temperature.cluster cluster:0e 0",
                "cpu.temperature.cluster cluster:0p 0",
                "cpu.temperature.cluster cluster:1e 0",
                "cpu.temperature.cluster cluster:1p 0",
                "board.temperature device 0",
            ]
        );
        let catalog = gb10.told.unwrap();
        let sources = &catalog.sources;
        assert!(sources.iter().all(|it| it.quality == Quality::Usable));
        assert_eq!(
            sources[1].id.as_str(),
            "thermal:acpitz@ACPI/LNXTHERM:01:temp"
        );
        assert_eq!(catalog.entities.len(), 8, "the two they measure, once each");
        // Of the last nothing is known but its zone.
        let uncore = catalog.entities.last().unwrap();
        assert_eq!(uncore.id, sources[5].series.entity);
        assert_eq!(
            (uncore.name.as_str(), uncore.kind),
            ("uncore", EntityKind::Sensor)
        );
        assert_eq!(uncore.parent, Some(entity::HOST.into()));

        let partial = Tree::new("thermal-gb10-partial");
        acpi_zones(&partial, &names[..3]);
        cpus(&partial, "0-19", "0-19");
        assert_eq!(told(&mut thermal(&partial)), [], "some other machine");
    }

    #[test]
    fn a_zone_of_the_soc_is_not_the_cpu_and_may_be_cold() {
        let tree = Tree::new("thermal-soc");
        zone(&tree, 0, "soc_thermal", "0");
        zone(&tree, 1, "SOC_MAX", "-5000");
        zone(&tree, 2, "cpu-thermal", "51000");
        zone(&tree, 3, "soc_thermal", "1000");
        cpus(&tree, "0-3", "0-3");
        let row =
            |id: &str, what: &str, level| (id.to_owned(), what.to_owned(), Ok(Scalar::Real(level)));
        assert_eq!(
            told(&mut thermal(&tree)),
            [
                row("thermal:soc_thermal:temp", "soc.temperature soc 0", 0.0),
                row("thermal:SOC_MAX:temp", "soc.temperature soc 1", -5.0),
                row(
                    "thermal:cpu-thermal:temp",
                    "cpu.temperature.package package:0 2",
                    51.0
                ),
                row(
                    "thermal:soc_thermal#thermal_zone3:temp",
                    "soc.temperature soc 0",
                    1.0
                ),
            ]
        );
    }

    #[test]
    fn a_zone_that_is_switched_off_has_no_temperature() {
        let tree = Tree::new("thermal-off");
        let folder = zone(&tree, 0, "soc", "30000");
        tree.write(&format!("{folder}/mode"), "disabled\n");
        let mut thermal = thermal(&tree);
        assert_eq!(told(&mut thermal)[0].2, Err(Missing::Unsupported));
        tree.write(&format!("{folder}/mode"), "enabled\n");
        assert_eq!(thermal.discover(), None, "the source is the same");
        let readings = thermal.read(ReadGroup::Zones, &[]);
        let level = Sample::Level(Scalar::Real(30.0));
        assert_eq!(readings.values[0].sample, Ok(level));
    }

    /// The number of a zone goes to the next one when it goes.
    #[test]
    fn a_zone_is_followed_to_its_new_number() {
        let tree = Tree::new("thermal-numbers");
        acpi_zones(&tree, &["TSOC", "TS0E", "TS0P", "TS1E", "TS1P"]);
        cpus(&tree, "0-19", "0-19");
        let mut thermal = thermal(&tree);
        let mut before = told(&mut thermal);
        tree.remove(&format!("{CLASS}/thermal_zone0"));
        let folder = zone(&tree, 7, ACPI_ZONE, "99000");
        tree.link(&format!("{folder}/device"), "/sys/devices/ACPI/LNXTHERM:00");
        let mut after = told(&mut thermal);
        before[0].2 = Ok(Scalar::Real(99.0));
        after.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(after, before);
    }
}
