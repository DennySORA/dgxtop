//! The sensors of `/sys/class/hwmon` that are known to measure the CPU, the
//! power of a GB10, a drive or another part of the board, and the fans.
//!
//! The chips have many more, and nobody says what those measure: the first
//! temperature of a board is not the CPU's. The kernel lists each thermal
//! zone here once again; `thermal` reads those of the CPU.

mod board;
pub(crate) mod clusters;
mod drives;
pub(crate) mod rails;

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::entity::{self, Entity, HOST, SCOPE_DEVICE, SCOPE_PLATFORM};
use dgxtop_core::identity::{Pid, Series, SourceId};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Adapter, Answer, Catalog, Missing, ReadGroup, Readings, Source};

use self::drives::Disk;
use crate::files::{KeptFile, Root};

const CLASS: &str = "/sys/class/hwmon";
const CPUS_ONLINE: &str = "/sys/devices/system/cpu/online";

/// Reads the sensors that are known, each from a file that stays open.
pub struct Hwmon {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    seen: Look,
    /// Whether the last look found something new.
    is_changing: bool,
    told: Option<Catalog>,
    /// As they were at the last look.
    chips: Vec<Chip>,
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
    /// Whether a fan ever turned. Where nobody connected one its speed is 0
    /// for ever.
    has_turned: Option<bool>,
    /// Whether a fan of ACPI stood still at the last reading. Its firmware
    /// says 0 as well while another program asks it (D-189), so the first 0
    /// is asked for again.
    stands: Option<bool>,
}

/// What a fan tells that stands still.
const STILL: Answer = Ok(Scalar::Real(0.0));
/// How long to wait before a 0 is asked for again, and how often. On a DGX
/// Spark beside a program that asks every millisecond, 221 of 3740 answers
/// were 0, and none of them 2 ms later.
const DOUBT: Duration = Duration::from_millis(2);
const DOUBTS: usize = 2;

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
        let level = self.level(buffer)?;
        if let Some(has_turned) = &mut self.has_turned {
            *has_turned |= level != Scalar::Real(0.0);
            if !*has_turned {
                return Err(Missing::Unsupported);
            }
        }
        Ok(level)
    }

    fn level(&mut self, buffer: &mut Vec<u8>) -> Answer {
        let Self { value, divisor, .. } = self;
        let mut ask = || value.level(buffer, *divisor);
        let Some(stands) = &mut self.stands else {
            return ask();
        };
        let doubts = if *stands { 0 } else { DOUBTS };
        let told = settled(ask, doubts, || thread::sleep(DOUBT));
        *stands = told == STILL;
        told
    }
}

/// What `ask` tells: a 0 only if it is still there after so many `doubts`,
/// before each of which it waits.
fn settled(mut ask: impl FnMut() -> Answer, doubts: usize, mut wait: impl FnMut()) -> Answer {
    let mut told = ask();
    for _ in 0..doubts {
        if told != STILL {
            break;
        }
        wait();
        told = ask();
    }
    told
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

/// What a channel measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Fan,
    Power,
    Temperature,
    Voltage,
}

impl Kind {
    /// How many of what the drivers count make one of the metric's unit.
    const fn divisor(self) -> f64 {
        match self {
            Self::Fan => 1.0,
            Self::Power => 1e6,
            Self::Temperature | Self::Voltage => 1e3,
        }
    }
}

/// One value of a chip.
#[derive(Debug)]
struct Channel {
    kind: Kind,
    number: u32,
    /// `temp1_input`, `power1_average`.
    file: String,
    label: String,
    fault: Option<String>,
}

/// What `file` is the value of; `None` for a limit, a label or an alarm.
fn channel_of(file: &str) -> Option<(Kind, u32)> {
    let (channel, what) = file.split_once('_')?;
    let (kind, number) = channel.split_at(channel.find(|it: char| it.is_ascii_digit())?);
    let kind = match (kind, what) {
        ("fan", "input") => Kind::Fan,
        ("power", "input" | "average") => Kind::Power,
        ("temp", "input") => Kind::Temperature,
        ("in", "input") => Kind::Voltage,
        _ => return None,
    };
    Some((kind, number.parse().ok()?))
}

impl Channel {
    /// `temp1`; an average is another value than what is there now.
    fn name(&self) -> &str {
        self.file.strip_suffix("_input").unwrap_or(&self.file)
    }
}

impl Chip {
    /// The chip `link` leads to. `known` are those of the last look: their
    /// labels stay, and the chip of a mainboard works 50 ms before it gives
    /// one.
    fn at(root: &Root, link: &str, known: &[Self]) -> Option<Self> {
        let folder = root.real_path(link).ok()?.to_str()?.to_owned();
        let name = root.label(&format!("{folder}/name"))?;
        let driver = Driver::called(&name);
        let files = root.names(&folder).ok()?;
        let is_wanted = |kind| match kind {
            Kind::Fan => true,
            Kind::Power => driver == Driver::Other,
            Kind::Voltage => board::is_monitor(&name),
            Kind::Temperature => driver != Driver::Other || board::knows(&name),
        };
        let same = known.iter().find(|chip| chip.folder == folder);
        let channels = files.iter().filter_map(|file| {
            let (kind, number) = channel_of(file).filter(|(kind, _)| is_wanted(*kind))?;
            let (channel, _) = file.split_once('_')?;
            let fault = format!("{channel}_fault");
            let label = same
                .and_then(|chip| chip.label_of(file))
                .or_else(|| root.label(&format!("{folder}/{channel}_label")));
            Some(Channel {
                kind,
                number,
                file: file.clone(),
                label: label.unwrap_or_default(),
                fault: files.contains(&fault).then_some(fault),
            })
        });
        let mut channels: Vec<Channel> = channels.collect();
        channels.sort_by_key(|channel| (channel.kind, channel.number));
        let device = format!("{folder}/device");
        Some(Self {
            channels,
            key: root.device_key(&name, &device),
            device: root.real_path(&device).ok(),
            folder,
            driver,
        })
    }

    fn label_of(&self, file: &str) -> Option<String> {
        let channel = self.channels.iter().find(|channel| channel.file == file)?;
        Some(channel.label.clone()).filter(|label| !label.is_empty())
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
        let is_fan = channel.kind == Kind::Fan;
        Sensor {
            group,
            value: keep(&channel.file),
            fault: channel.fault.as_ref().map(keep),
            divisor: channel.kind.divisor(),
            has_turned: is_fan.then_some(false),
            stands: (is_fan && board::is_of_acpi(self)).then_some(false),
        }
    }

    fn source(&self, channel: &Channel, series: Series, group: ReadGroup) -> Source {
        let id = format!("hwmon:{}:{}", self.key, channel.name());
        Source::new(id, series, group)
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
        Some(self.source(channel, series, ReadGroup::Sensors))
    }

    /// A channel of an AMD chip. `Tctl` steers the fans and is above the
    /// real temperature on some models, so `Tdie` goes first.
    fn amd_source(&self, channel: &Channel) -> Option<Source> {
        let (package, scope) = (entity::cpu_package(0), entity::scope_package(0));
        let series = Series::new(Metric::CpuTemperaturePackage, package, scope);
        let source = self.source(channel, series, ReadGroup::Sensors);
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
        let source = self.source(channel, series, ReadGroup::Sensors);
        Some(source.usable().ranked(rank))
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
            chips: Vec::new(),
            sensors: Vec::new(),
            buffer: Vec::new(),
        }
    }

    /// The fans that have turned.
    fn turned(&self) -> BTreeSet<SourceId> {
        let told = self.told.iter().flat_map(|told| &told.sources);
        let fans = told.zip(&self.sensors);
        let turned = fans.filter(|(_, sensor)| sensor.has_turned == Some(true));
        turned.map(|(source, _)| source.id.clone()).collect()
    }

    /// Finds the sensors among the chips that were seen.
    fn scan(&mut self) -> Catalog {
        let links = self.seen.chips.iter().map(|(name, _place)| name);
        let chips: Vec<Chip> = links
            .filter_map(|name| Chip::at(&self.root, &format!("{CLASS}/{name}"), &self.chips))
            .collect();
        let count = |is_one: fn(&Chip) -> bool| chips.iter().filter(|chip| is_one(chip)).count();
        // Of two, nobody says which is in which package.
        let has_one_amd = count(|chip| chip.driver == Driver::Amd) == 1;
        let has_one_gb10 = count(Chip::has_gb10_rails) == 1;
        let disks = Disk::all(&self.root);
        let turned = self.turned();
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
        for part in board::parts(&chips, self.root.label(board::MAKER).as_deref()) {
            let mut sensor = part
                .chip
                .sensor(&self.root, part.channel, part.source.group);
            sensor.divisor /= part.divided_by;
            if turned.contains(&part.source.id) {
                sensor.has_turned = Some(true);
            }
            self.sensors.push(sensor);
            found.entities.push(part.entity);
            found.add(part.source);
        }
        self.chips = chips;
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
