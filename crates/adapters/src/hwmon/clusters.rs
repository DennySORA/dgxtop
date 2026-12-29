//! Where there is no RAPL, the GB10 exposes both CPU clusters directly.
//! Keep the pair together so one missing cluster never looks like half load.

use dgxtop_core::event::power::{Cpu, Frame};
use dgxtop_core::reading::ReadGroup;

use super::{CLASS, Chip, Kind, Sensor};
use crate::files::Root;
use crate::power::why;

#[derive(Debug)]
pub(crate) struct Clusters {
    rails: [Sensor; 2],
}

impl Clusters {
    pub(crate) fn find(root: &Root) -> Option<Self> {
        let names = root.names(CLASS).ok()?;
        let mut chips = names
            .iter()
            .filter_map(|name| Chip::at(root, &format!("{CLASS}/{name}"), &[]))
            .filter(Chip::has_gb10_rails);
        let chip = chips.next()?;
        if chips.next().is_some() {
            return None;
        }
        let sensor = |name: &str| {
            chip.channels
                .iter()
                .filter(|it| it.kind == Kind::Power && it.label.eq_ignore_ascii_case(name))
                .min_by_key(|it| it.file.ends_with("_average"))
                .map(|it| chip.sensor(root, it, ReadGroup::Sensors))
        };
        Some(Self {
            rails: [sensor("cpu_p")?, sensor("cpu_e")?],
        })
    }

    pub(crate) fn read(&mut self, frame: &mut Frame, buffer: &mut Vec<u8>) {
        let mut watts = 0.0;
        for rail in &mut self.rails {
            match rail.read(buffer) {
                Ok(level) => watts += level.to_f64_lossy(),
                Err(reason) => {
                    frame.issues.push(format!("CPU clusters: {}", why(reason)));
                    return;
                }
            }
        }
        frame.cpu.push(Cpu {
            name: "CPU P+E clusters".to_owned(),
            watts,
            interval_ms: 0.0,
        });
    }
}
