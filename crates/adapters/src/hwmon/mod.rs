//! The sensors of `/sys/class/hwmon` that are known to measure the CPU, the
//! power of a GB10 or a drive.
//!
//! The chips have many more, and nobody says what those measure: the first
//! temperature of a board is not the CPU's. The kernel lists each thermal
//! zone here once again; `thermal` reads them.

mod drives;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{self, Entity, HOST, SCOPE_DEVICE, SCOPE_PLATFORM};
use dgxtop_core::identity::{Pid, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::reading::{Adapter, Answer, Catalog, Missing, ReadGroup, Readings, Source};

use self::drives::Disk;
use crate::files::{KeptFile, Root};

const CLASS: &str = "/sys/class/hwmon";
const CPUS_ONLINE: &str = "/sys/devices/system/cpu/online";
const TEMPERATURE_DIVISOR: f64 = 1e3;
const POWER_DIVISOR: f64 = 1e6;

/// Reads the sensors that are known, each from a file that stays open.
pub struct Hwmon {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    seen: Look,
    /// Whether the last look found something new.
    is_changing: bool,
    told: Option<Catalog>,
    /// By the places of their sources.
    sensors: Vec<Sensor>,
    buffer: Vec<u8>,
}

/// What decides which sensors there are and is quickly seen: the chips, the
/// disks, and the CPUs, whose sensors come and go with them.
#[derive(Debug, Default, PartialEq, Eq)]
struct Look {
    chips: Vec<(String, Option<PathBuf>)>,
    disks: Vec<(String, Option<PathBuf>)>,
    cpus: Option<String>,
}

#[derive(Debug)]
struct Sensor {
    group: ReadGroup,
    value: KeptFile,
    /// Where the driver says that the sensor is broken; it still gives a
    /// number then.
    fault: Option<KeptFile>,
    divisor: f64,
}

impl fmt::Debug for Hwmon {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Hwmon");
        debug
            .field("sensors", &self.sensors)
            .finish_non_exhaustive()
    }
}

impl Look {
    fn at(root: &Root) -> Self {
        let links = |class: &str| {
            let names = root.names(class).unwrap_or_default().into_iter();
            let with_place = names.map(|name| {
                let place = root.link(&format!("{class}/{name}")).ok();
                (name, place)
            });
            with_place.collect()
        };
        Self {
            chips: links(CLASS),
            disks: links(drives::CLASS),
            cpus: root.word(CPUS_ONLINE),
        }
    }
}

impl Sensor {
    fn read(&mut self, buffer: &mut Vec<u8>) -> Answer {
        let fault = self.fault.as_mut().map(|fault| fault.number::<u32>(buffer));
        if matches!(fault, Some(Ok(1..))) {
            return Err(Missing::SensorFault);
        }
        self.value.level(buffer, self.divisor)
    }
}

/// The drivers whose temperatures are known by their labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Driver {
    Intel,
    Amd,
    Nvme,
    Sata,
    /// Any other. A GB10 is known by the names of its power rails.
    Other,
}

impl Driver {
    fn called(name: &str) -> Self {
        match name {
            "coretemp" => Self::Intel,
            "k10temp" | "zenpower" => Self::Amd,
            "nvme" => Self::Nvme,
            "drivetemp" => Self::Sata,
            _ => Self::Other,
        }
    }
}

#[derive(Debug)]
struct Chip {
    /// Where it is, without links: its number can be another chip's by the
    /// time its files are read.
    folder: String,
    /// What it is a sensor of.
    device: Option<PathBuf>,
    key: String,
    driver: Driver,
    channels: Vec<Channel>,
}

/// One value of a chip.
#[derive(Debug)]
struct Channel {
    /// `temp1_input`, `power1_average`.
    file: String,
    label: String,
    fault: Option<String>,
}

impl Channel {
    /// `temp1`; an average is another value than what is there now.
    fn name(&self) -> &str {
        self.file.strip_suffix("_input").unwrap_or(&self.file)
    }
}

impl Chip {
    fn at(root: &Root, link: &str) -> Option<Self> {
        let folder = root.real_path(link).ok()?.to_str()?.to_owned();
        let name = root.label(&format!("{folder}/name"))?;
        let driver = Driver::called(&name);
        let files = root.names(&folder).ok()?;
        let is_wanted = |file: &str| match driver {
            Driver::Other => {
                file.starts_with("power")
                    && (file.ends_with("_input") || file.ends_with("_average"))
            }
            _ => file.starts_with("temp") && file.ends_with("_input"),
        };
        let channels = files.iter().filter(|file| is_wanted(file)).map(|file| {
            let number = file
                .split_once('_')
                .map_or(file.as_str(), |(number, _)| number);
            let fault = format!("{number}_fault");
            Channel {
                file: file.clone(),
                label: root
                    .label(&format!("{folder}/{number}_label"))
                    .unwrap_or_default(),
                fault: files.contains(&fault).then_some(fault),
            }
        });
        let device = format!("{folder}/device");
        Some(Self {
            channels: channels.collect(),
            key: root.device_key(&name, &device),
            device: root.real_path(&device).ok(),
            folder,
            driver,
        })
    }

    fn channel_called(&self, label: &str) -> Option<&Channel> {
        let mut channels = self.channels.iter();
        channels.find(|channel| channel.label.eq_ignore_ascii_case(label))
    }

    /// Only a GB10's chip has both.
    fn has_gb10_rails(&self) -> bool {
        self.driver == Driver::Other
            && ["cpu_p", "cpu_e"]
                .iter()
                .all(|rail| self.channel_called(rail).is_some())
    }

    /// The CPU package it is in. An Intel chip names it; the others are
    /// known only where the machine has one.
    fn package(&self) -> Option<u32> {
        match self.driver {
            Driver::Intel => {
                let labels = self.channels.iter().map(|channel| &channel.label);
                let mut packages = labels.filter_map(|label| package(label));
                packages.next().filter(|_one| packages.next().is_none())
            }
            Driver::Amd | Driver::Other => Some(0),
            Driver::Nvme | Driver::Sata => None,
        }
    }

    fn sensor(&self, root: &Root, channel: &Channel, group: ReadGroup) -> Sensor {
        let keep = |file: &String| root.keep(&format!("{}/{file}", self.folder));
        let is_power = channel.file.starts_with("power");
        Sensor {
            group,
            value: keep(&channel.file),
            fault: channel.fault.as_ref().map(keep),
            divisor: if is_power {
                POWER_DIVISOR
            } else {
                TEMPERATURE_DIVISOR
            },
        }
    }

    fn source(&self, channel: &Channel, series: Series) -> Source {
        let id = format!("hwmon:{}:{}", self.key, channel.name());
        Source::new(id, series, ReadGroup::Sensors)
    }

    /// A channel of an Intel chip: the package or one of its cores.
    fn intel_source(&self, channel: &Channel) -> Option<Source> {
        let package = self.package()?;
        let entity = entity::cpu_package(package);
        let series = if self::package(&channel.label).is_some() {
            let scope = entity::scope_package(package);
            Series::new(Metric::CpuTemperaturePackage, entity, scope)
        } else {
            let core = channel.label.strip_prefix("Core ")?.parse().ok()?;
            Series::new(Metric::CpuTemperatureCore, entity, entity::scope_core(core))
        };
        Some(self.source(channel, series))
    }

    /// A channel of an AMD chip. `Tctl` steers the fans and is above the
    /// real temperature on some models, so `Tdie` goes first.
    fn amd_source(&self, channel: &Channel) -> Option<Source> {
        let (package, scope) = (entity::cpu_package(0), entity::scope_package(0));
        let series = Series::new(Metric::CpuTemperaturePackage, package, scope);
        let source = self.source(channel, series);
        match channel.label.as_str() {
            "Tdie" => Some(source),
            "Tctl" if self.channel_called("Tdie").is_none() => Some(source.usable().ranked(1)),
            _ => None,
        }
    }

    /// A power rail of a GB10.
    fn gb10_source(&self, channel: &Channel) -> Option<Source> {
        let cluster =
            |scope: &str| Series::new(Metric::CpuPowerCluster, entity::cpu_package(0), scope);
        let series = match channel.label.to_ascii_lowercase().as_str() {
            "cpu_p" => cluster("cluster:p"),
            "cpu_e" => cluster("cluster:e"),
            "soc_pkg" => Series::new(Metric::CpuPowerPlatform, HOST, SCOPE_PLATFORM),
            _ => return None,
        };
        // The driver's average only stands in for what it is now.
        let rank = u8::from(channel.file.ends_with("_average"));
        Some(self.source(channel, series).usable().ranked(rank))
    }

    /// The temperature of a drive, once for each of its disks.
    fn drive_sources(&self, channel: &Channel, disks: &[Disk]) -> Vec<Source> {
        let is_the_drive = match self.driver {
            // The others are single places in it.
            Driver::Nvme => channel.label.eq_ignore_ascii_case("Composite"),
            _ => channel.name() == "temp1",
        };
        let Some(device) = self.device.as_deref().filter(|_| is_the_drive) else {
            return Vec::new();
        };
        let disks = disks.iter().filter(|disk| disk.is_on(device));
        let sources = disks.map(|disk| {
            let id = format!("hwmon:{}:{}@{}", self.key, channel.name(), disk.number);
            let series = Series::new(Metric::DiskTemperature, disk.entity.clone(), SCOPE_DEVICE);
            Source::new(id, series, ReadGroup::DriveTemperature)
        });
        sources.collect()
    }
}

/// The number of the CPU package a label names.
fn package(label: &str) -> Option<u32> {
    let number = label
        .strip_prefix("Package id ")
        .or_else(|| label.strip_prefix("Physical id "))?;
    number.trim().parse().ok()
}

impl Hwmon {
    #[must_use]
    pub fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        Self {
            root,
            clock,
            seen: Look::default(),
            is_changing: true,
            told: None,
            sensors: Vec::new(),
            buffer: Vec::new(),
        }
    }

    /// Finds the sensors among the chips that were seen.
    fn scan(&mut self) -> Catalog {
        let links = self.seen.chips.iter().map(|(name, _place)| name);
        let chips: Vec<Chip> = links
            .filter_map(|name| Chip::at(&self.root, &format!("{CLASS}/{name}")))
            .collect();
        let count = |is_one: fn(&Chip) -> bool| chips.iter().filter(|chip| is_one(chip)).count();
        // Of two, nobody says which is in which package.
        let has_one_amd = count(|chip| chip.driver == Driver::Amd) == 1;
        let has_one_gb10 = count(Chip::has_gb10_rails) == 1;
        let disks = Disk::all(&self.root);
        let mut found = Catalog::default();
        self.sensors.clear();
        for chip in &chips {
            let is_gb10 = has_one_gb10 && chip.has_gb10_rails();
            for channel in &chip.channels {
                let sources = match chip.driver {
                    Driver::Intel => Vec::from_iter(chip.intel_source(channel)),
                    Driver::Amd if has_one_amd => Vec::from_iter(chip.amd_source(channel)),
                    Driver::Other if is_gb10 => Vec::from_iter(chip.gb10_source(channel)),
                    Driver::Nvme | Driver::Sata => chip.drive_sources(channel, &disks),
                    Driver::Amd | Driver::Other => Vec::new(),
                };
                for source in sources {
                    self.sensors
                        .push(chip.sensor(&self.root, channel, source.group));
                    let package = chip.package().map(Entity::cpu_package);
                    if let Some(package) = package.filter(|it| !found.entities.contains(it)) {
                        found.entities.push(package);
                    }
                    found.add(source);
                }
            }
        }
        if self.sensors.is_empty() {
            return Catalog::nothing("hwmon", "no chip says that it measures the CPU or a drive");
        }
        found
    }
}

impl Adapter for Hwmon {
    fn discover(&mut self) -> Option<Catalog> {
        let look = Look::at(&self.root);
        let has_changed = look != self.seen;
        // A chip is listed a moment before all its files are there, so what
        // is new is looked at a second time.
        let was_changing = std::mem::replace(&mut self.is_changing, has_changed);
        if !has_changed && !was_changing {
            return None;
        }
        self.seen = look;
        let found = self.scan();
        if self.told.as_ref() == Some(&found) {
            return None;
        }
        self.told = Some(found.clone());
        Some(found)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        for (place, sensor) in (0..).zip(&mut self.sensors) {
            if sensor.group == group {
                readings.level(place, sensor.read(&mut self.buffer));
            }
        }
        readings
    }
}

#[cfg(test)]
mod tests;
