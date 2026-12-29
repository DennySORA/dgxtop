//! Read the board's named voltage channels without touching disks or fans.
//! A poll sees the latest value the chip has made available. Its own refresh
//! can be much slower than polling. The alarm bit can outlast a short dip.

use std::time::{Duration, Instant};

use dgxtop_core::event::power::Rail;
use dgxtop_core::reading::{Missing, ReadGroup};

use super::{CLASS, Chip, Kind, Sensor, board};
use crate::files::{KeptFile, Root};

const REDISCOVER: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(crate) struct Rails {
    root: Root,
    discovered: Instant,
    pins: Vec<Pin>,
    buffer: Vec<u8>,
}

#[derive(Debug)]
struct Pin {
    name: String,
    input: Sensor,
    alarms: Vec<KeptFile>,
    low: Option<KeptFile>,
    high: Option<KeptFile>,
}

impl Rails {
    pub(crate) fn new(root: &Root) -> Self {
        Self {
            root: root.clone(),
            pins: pins(root),
            discovered: Instant::now(),
            buffer: Vec::new(),
        }
    }

    pub(crate) fn poll(&mut self, issues: &mut Vec<String>) -> Vec<Rail> {
        if self.discovered.elapsed() >= REDISCOVER {
            self.pins = pins(&self.root);
            self.discovered = Instant::now();
        }
        if self.pins.is_empty() {
            issues.push("No named board voltage sensor".to_owned());
        }
        self.pins
            .iter_mut()
            .filter_map(|pin| pin.read(&mut self.buffer, issues))
            .collect()
    }
}

fn pins(root: &Root) -> Vec<Pin> {
    let chips: Vec<_> = root
        .names(CLASS)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| {
            let link = format!("{CLASS}/{name}");
            let driver = root.label(&format!("{link}/name"))?;
            board::is_monitor(&driver).then(|| Chip::at(root, &link, &[]))?
        })
        .collect();
    let parts = board::parts(&chips, root.label(board::MAKER).as_deref());
    // An unwired pin can report an alarm all the time. Keep the same
    // named rails, dividers and labels as the System page.
    let named: Vec<_> = parts
        .into_iter()
        .filter(|part| part.channel.kind == Kind::Voltage)
        .filter(|part| !part.entity.name.starts_with("voltage pin "))
        .collect();
    named
        .iter()
        .map(|part| {
            let mut name = part.entity.name.clone();
            let pin = part.channel.name();
            if named.iter().filter(|p| p.entity.name == name).count() > 1 {
                name = format!("{name} ({} {pin})", part.chip.key);
            }
            let mut input = part.chip.sensor(root, part.channel, ReadGroup::Board);
            input.divisor /= part.divided_by;
            let attr = |suffix: &str| {
                let path = format!("{}/{pin}_{suffix}", part.chip.folder);
                root.exists(&path).then(|| root.keep(&path))
            };
            let alarms = [
                "alarm",
                "min_alarm",
                "max_alarm",
                "lcrit_alarm",
                "crit_alarm",
            ];
            Pin {
                name,
                input,
                alarms: alarms.into_iter().filter_map(attr).collect(),
                low: attr("min"),
                high: attr("max"),
            }
        })
        .collect()
}

impl Pin {
    /// Drivers may expose separate bits for each threshold. A single
    /// positive is enough, but a clean reading needs all available bits.
    fn alarm(&mut self, buffer: &mut Vec<u8>) -> Option<bool> {
        let mut known = !self.alarms.is_empty();
        for file in &mut self.alarms {
            match file.number::<u8>(buffer) {
                Ok(1) => return Some(true),
                Ok(0) => {}
                _ => known = false,
            }
        }
        known.then_some(false)
    }

    fn read(&mut self, buffer: &mut Vec<u8>, issues: &mut Vec<String>) -> Option<Rail> {
        let volts = match self.input.read(buffer) {
            Ok(value) => value.to_f64_lossy(),
            Err(reason) => {
                let why = match reason {
                    Missing::PermissionDenied => "permission denied",
                    Missing::SensorFault => "sensor fault",
                    Missing::Removed => "sensor removed",
                    _ => "reading unavailable",
                };
                issues.push(format!("{} voltage: {why}", self.name));
                return None;
            }
        };
        let mut threshold = |file: &mut Option<KeptFile>| {
            let value = file.as_mut()?.level(buffer, self.input.divisor).ok()?;
            Some(value.to_f64_lossy())
        };
        // These are configured trip points, not measured extrema. Some
        // chips leave both at zero and assert the bit on every reading.
        let low = threshold(&mut self.low);
        let high = threshold(&mut self.high);
        let unconfigured = low.zip(high).is_some_and(|(lo, hi)| lo >= hi);
        Some(Rail {
            name: self.name.clone(),
            volts,
            alarm: if unconfigured {
                None
            } else {
                self.alarm(buffer)
            },
            low: if unconfigured { None } else { low },
            high: if unconfigured { None } else { high },
        })
    }
}
