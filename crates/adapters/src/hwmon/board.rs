//! What is on the board beside the CPU and the drives: its fans, and the
//! parts whose chips say which part they are.

use dgxtop_core::entity::{self, Entity, EntityKind, SCOPE_DEVICE};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::Metric;
use dgxtop_core::reading::{ReadGroup, Source};

use super::{Channel, Chip, Kind};

/// The parts that have a temperature: how the name of the chip begins, the
/// label of the channel where the chip has several, and what the part is
/// called.
///
/// The chip of a mainboard has a dozen more. Those are pins nobody connected
/// and copies of what others measure.
const PARTS: [(&str, Option<&str>, &str); 9] = [
    ("spd5118", None, "RAM module"),
    ("jc42", None, "RAM module"),
    ("iwlwifi", None, "Wi-Fi"),
    ("mt79", None, "Wi-Fi"),
    ("ath", None, "Wi-Fi"),
    ("mlx5", Some("asic"), "network card"),
    ("nct6", Some("PCH_CHIP_TEMP"), "chipset"),
    ("nct6", Some("SYSTIN"), "mainboard"),
    ("w836", Some("SYSTIN"), "mainboard"),
];
/// The fans ACPI turns. The firmware knows their speed at once; a
/// mainboard's chip works 50 ms for one of its values.
const QUICK: &str = "acpi_fan";

/// A fan, or a part with a temperature.
pub(super) struct Part<'chips> {
    pub(super) chip: &'chips Chip,
    pub(super) channel: &'chips Channel,
    pub(super) entity: Entity,
    pub(super) source: Source,
}

/// Whether some part has a chip called `name`.
pub(super) fn knows(name: &str) -> bool {
    PARTS.iter().any(|(chip, _, _)| name.starts_with(chip))
}

/// A channel with what it is of.
type Named<'chips> = (&'chips str, &'chips Chip, &'chips Channel);

/// The parts `chips` tell of, in the same order after each boot.
pub(super) fn parts(chips: &[Chip]) -> Vec<Part<'_>> {
    let mut chips: Vec<&Chip> = chips.iter().collect();
    chips.sort_by(|left, right| left.key.cmp(&right.key));
    let mut named: Vec<Named<'_>> = Vec::new();
    for chip in chips {
        let channels = chip.channels.iter();
        named.extend(channels.filter_map(|channel| Some((name(chip, channel)?, chip, channel))));
    }
    let parts = named
        .iter()
        .enumerate()
        .map(|(nth, &(name, chip, channel))| {
            let count = |of: &[Named<'_>]| of.iter().filter(|(other, ..)| *other == name).count();
            // Several of one name have numbers.
            let name = match count(&named) {
                1 => name.to_owned(),
                _ => format!("{name} {}", count(&named[..=nth])),
            };
            Part::new(name, chip, channel)
        });
    parts.collect()
}

/// What a channel is of; `None` where nobody says.
fn name<'chip>(chip: &'chip Chip, channel: &'chip Channel) -> Option<&'chip str> {
    let label = channel.label.as_str();
    match channel.kind {
        Kind::Fan if label.is_empty() => Some("fan"),
        Kind::Fan => Some(label),
        Kind::Temperature => PARTS.iter().find_map(|(driver, wanted, part)| {
            let is_it = wanted.map_or(channel.number == 1, |wanted| wanted == label);
            (is_it && chip.key.starts_with(driver)).then_some(*part)
        }),
        Kind::Power => None,
    }
}

impl<'chips> Part<'chips> {
    fn new(name: String, chip: &'chips Chip, channel: &'chips Channel) -> Self {
        let (kind, id, metric) = if channel.kind == Kind::Fan {
            let id = entity::fan("hwmon", &chip.key, channel.name());
            (EntityKind::Fan, id, Metric::FanSpeed)
        } else {
            let id = entity::sensor("hwmon", &chip.key, channel.name());
            (EntityKind::Sensor, id, Metric::BoardTemperature)
        };
        let group = if chip.key.starts_with(QUICK) {
            ReadGroup::Sensors
        } else {
            ReadGroup::Board
        };
        let series = Series::new(metric, id.clone(), SCOPE_DEVICE);
        Self {
            chip,
            channel,
            entity: Entity::new(id, kind, name),
            source: chip.source(channel, series, group),
        }
    }
}
