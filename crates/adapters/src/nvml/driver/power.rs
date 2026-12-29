//! Drain NVML's timestamped power samples on a cursor per UUID. The driver's
//! ring can contain many points between two polls, or none on a sleeping GPU.

use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::event::power::{Frame, Gpu, Limit};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::Missing;
use dgxtop_core::text::sanitize_display;

use super::{Device, Driver, Gpu as Card, Library, NO_GPU, POWER_LIMITS, open_library};
use crate::nvml::MAX_ATTRIBUTE_BYTES;
use crate::power::{frame, why};

/// Poll independently from the TUI and the CPU so a blocked driver cannot
/// interrupt the other readings.
pub struct GpuReader {
    clock: Arc<dyn TimeProvider>,
    driver: Option<Library>,
    cards: Vec<Tracked>,
    next_scan_ns: u64,
    issue: Option<String>,
}

#[derive(Debug)]
struct Tracked {
    card: Card,
    cursor_us: u64,
}

impl fmt::Debug for GpuReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuReader")
            .field("cards", &self.cards)
            .field("issue", &self.issue)
            .finish_non_exhaustive()
    }
}

impl GpuReader {
    #[must_use]
    pub const fn new(clock: Arc<dyn TimeProvider>) -> Self {
        Self {
            clock,
            driver: None,
            cards: Vec::new(),
            next_scan_ns: 0,
            issue: None,
        }
    }

    fn scan(&mut self, now_us: u64) -> Result<(), String> {
        if self.driver.as_ref().is_some_and(Driver::is_lost) {
            self.driver = None;
        }
        let driver = match &mut self.driver {
            Some(driver) => driver,
            empty => empty.insert(open_library(&self.clock)?),
        };
        let cards = driver
            .gpus()
            .map_err(|error| format!("GPU list: {}", why(error)))?;
        self.cards = cards
            .into_iter()
            .map(|card| {
                let previous = self.cards.iter().find(|seen| seen.card.uuid == card.uuid);
                let cursor_us = previous.map_or(now_us, |seen| seen.cursor_us);
                Tracked { card, cursor_us }
            })
            .collect();
        if self.cards.is_empty() {
            return Err(NO_GPU.to_owned());
        }
        Ok(())
    }

    /// Samples carry the driver's own Unix microseconds. Device discovery
    /// and limit reads run once a second, including after detach/reattach.
    pub fn read(&mut self) -> Frame {
        let mut reading = frame(&*self.clock);
        let now_us = u64::try_from(self.clock.now_utc_ns() / 1_000).unwrap_or_default();
        let elapsed_ns = self.clock.now_boot_ns();
        let scan = elapsed_ns >= self.next_scan_ns;
        if scan {
            self.next_scan_ns = elapsed_ns.saturating_add(NANOS_PER_SECOND);
            self.issue = self.scan(now_us).err();
        }
        reading.issues.extend(self.issue.iter().cloned());
        if let Some(driver) = &self.driver {
            for card in &mut self.cards {
                card.read(driver, &mut reading, now_us, scan);
            }
        }
        reading
    }
}

impl Tracked {
    fn read(&mut self, driver: &Library, reading: &mut Frame, now_us: u64, limits_due: bool) {
        let name = format!("GPU {}", self.card.index);
        let device = match driver.device(&self.card) {
            Ok(device) => device,
            Err(reason) => {
                reading.issues.push(format!("{name}: {}", why(reason)));
                return;
            }
        };
        if limits_due {
            match limit(driver, &device) {
                Ok(watts) => reading.limits.push(Limit {
                    id: self.card.uuid.clone(),
                    name: description(&name, &device),
                    watts,
                }),
                Err(reason) => reading
                    .issues
                    .push(format!("{name} limit: {}", why(reason))),
            }
        }
        // A wall clock correction must not strand the cursor in the future.
        self.cursor_us = self.cursor_us.min(now_us);
        let points = match driver.power_points(&device, Some(self.cursor_us)) {
            Ok(points) => points,
            Err(reason) => {
                reading
                    .issues
                    .push(format!("{name} power: {}", why(reason)));
                return;
            }
        };
        let mut samples = Vec::with_capacity(points.len());
        for (at_us, milliwatts) in points {
            if at_us > self.cursor_us
                && let Ok(at) = i64::try_from(at_us)
            {
                samples.push((at, milliwatts.to_f64_lossy() / 1e3));
            }
        }
        samples.sort_unstable_by_key(|point| point.0);
        samples.dedup_by_key(|point| point.0);
        if let Some((last, _)) = samples.last() {
            self.cursor_us = last.unsigned_abs();
        }
        reading.gpu.push(Gpu {
            id: self.card.uuid.clone(),
            name,
            samples,
        });
    }
}

fn limit(driver: &Library, device: &Device<'_>) -> Result<f64, Missing> {
    let current = driver.fields(device, [POWER_LIMITS[0]]);
    let milliwatts = match current.first().copied().ok_or(Missing::Failed)? {
        Err(Missing::Unsupported) => driver.one(device.power_management_limit())?,
        answer => answer?,
    };
    if milliwatts == 0 {
        return Err(Missing::Invalid);
    }
    Ok(milliwatts.to_f64_lossy() / 1e3)
}

fn description(name: &str, device: &Device<'_>) -> String {
    let model = device.name().unwrap_or_default();
    let short = model.strip_prefix("NVIDIA ").unwrap_or(&model);
    let short = short.strip_prefix("GeForce ").unwrap_or(short);
    let mut label = format!("{name} {short}");
    if let Ok(pci) = device.pci_info() {
        // The journal uses a four-digit domain. NVML often prints eight.
        let address = pci
            .bus_id
            .strip_prefix("0000")
            .filter(|rest| !rest.starts_with(':'));
        label.push_str(" · ");
        label.push_str(address.unwrap_or(&pci.bus_id));
    }
    sanitize_display(label.trim(), MAX_ATTRIBUTE_BYTES)
}
