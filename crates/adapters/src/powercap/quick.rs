//! Package watts over the time between consecutive energy readings, and
//! power limits by the kernel's constraint names, independent of zone order.

use dgxtop_core::clock::{NANOS_PER_MILLI, NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::event::power::{Cpu, Frame, Limit};
use dgxtop_core::num::ToF64Lossy;

use super::{CLASS, is_whole, package};
use crate::files::{KeptFile, Root};
use crate::power::why;

#[derive(Debug)]
pub(crate) struct Package {
    index: u32,
    energy: KeptFile,
    modulus: Option<u64>,
    previous: Option<(u64, u64)>,
    constraints: Vec<Constraint>,
}

#[derive(Debug)]
struct Constraint {
    id: String,
    name: String,
    file: KeptFile,
}

impl Constraint {
    fn find(root: &Root, folder: &str, index: u32, file: &str) -> Option<Self> {
        let prefix = file.strip_suffix("_power_limit_uw")?;
        let key = prefix.strip_prefix("constraint_")?;
        let kind = root.word(&format!("{folder}/{prefix}_name"));
        let (id, label) = match (kind.as_deref(), key) {
            (Some("long_term"), _) | (None, "0") => ("long", "PL1"),
            (Some("short_term"), _) | (None, "1") => ("short", "PL2"),
            (Some("peak_power"), _) => ("peak", "PL4"),
            _ => return None,
        };
        Some(Self {
            id: format!("package-{index}/{id}"),
            name: format!("CPU {index} {label}"),
            file: root.keep(&format!("{folder}/{file}")),
        })
    }

    fn read(&mut self, frame: &mut Frame, buffer: &mut Vec<u8>) {
        match self.file.number::<u64>(buffer) {
            // Some machines expose a peak constraint with no limit set.
            Ok(0) => {}
            Ok(microwatts) => frame.limits.push(Limit {
                id: self.id.clone(),
                name: self.name.clone(),
                watts: microwatts.to_f64_lossy() / 1e6,
            }),
            Err(reason) => frame.issues.push(format!("{}: {}", self.name, why(reason))),
        }
    }
}

impl Package {
    pub(crate) fn all(root: &Root) -> Vec<Self> {
        root.names(CLASS)
            .unwrap_or_default()
            .iter()
            .filter(|zone| is_whole(zone))
            .filter_map(|zone| {
                let folder = format!("{CLASS}/{zone}");
                let index = package(&root.word(&format!("{folder}/name"))?)?;
                let modulus = root
                    .word(&format!("{folder}/max_energy_range_uj"))
                    .and_then(|text| text.parse().ok());
                let constraints = root
                    .names(&folder)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|file| Constraint::find(root, &folder, index, file))
                    .collect();
                Some(Self {
                    index,
                    energy: root.keep(&format!("{folder}/energy_uj")),
                    modulus,
                    previous: None,
                    constraints,
                })
            })
            .collect()
    }

    pub(crate) fn read(
        &mut self,
        frame: &mut Frame,
        buffer: &mut Vec<u8>,
        clock: &dyn TimeProvider,
        limits_due: bool,
    ) {
        let name = format!("CPU package {}", self.index);
        match self.energy.number::<u64>(buffer) {
            Ok(energy) => {
                let now = clock.now_boot_ns();
                if let Some((then, previous)) = self.previous.replace((now, energy)) {
                    let elapsed = now.saturating_sub(then);
                    if let Some(watts) = watts(previous, energy, self.modulus, elapsed) {
                        frame.cpu.push(Cpu {
                            name,
                            watts,
                            interval_ms: elapsed.to_f64_lossy() / NANOS_PER_MILLI.to_f64_lossy(),
                        });
                    } else {
                        frame.issues.push(format!("{name}: energy counter gap"));
                    }
                }
            }
            Err(reason) => {
                self.previous = None;
                frame.issues.push(format!("{name}: {}", why(reason)));
            }
        }
        if limits_due {
            for limit in &mut self.constraints {
                limit.read(frame, buffer);
            }
        }
    }
}

fn watts(before: u64, now: u64, modulus: Option<u64>, elapsed_ns: u64) -> Option<f64> {
    // A long pause (including suspend) is not an instantaneous sample.
    if !(1..=NANOS_PER_SECOND).contains(&elapsed_ns) {
        return None;
    }
    let microjoules = now.checked_sub(before).or_else(|| {
        let range = modulus?;
        // Accept one wrap only if the shorter way is across the boundary.
        // A reset in the middle of a counter would invent an enormous spike.
        let wrapped = range.checked_sub(before)?.checked_add(now)?;
        (wrapped < range / 2).then_some(wrapped)
    })?;
    Some(microjoules.to_f64_lossy() * 1e3 / elapsed_ns.to_f64_lossy())
}
