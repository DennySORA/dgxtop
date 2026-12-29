//! What is on the board beside the CPU and the drives: its fans, the parts
//! whose chips say which part they are, and the voltages it runs on.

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
const OF_ACPI: &str = "acpi_fan";

/// Who made the board.
pub(super) const MAKER: &str = "/sys/class/dmi/id/board_vendor";
/// The chips that watch a mainboard.
const MONITORS: [&str; 6] = ["nct6", "it8", "w836", "f718", "asus_ec", "asusec"];

/// The voltages the Nuvoton chips have a pin of their own for, on every
/// board: they run on them.
const PINS: [(u32, &str); 5] = [
    (0, "CPU core"),
    (2, "+3.3 V analog"),
    (3, "+3.3 V"),
    (7, "+3.3 V standby"),
    (8, "clock battery"),
];
/// The rails of the power supply as ASUS wires them to such a chip, with
/// what its resistors divide them by. Other makers choose others, and
/// nothing on the board tells which.
const ASUS_RAILS: [(u32, &str, f64); 2] = [(1, "+5 V", 5.0), (4, "+12 V", 12.0)];

/// Whether the chip called `name` watches a mainboard and its voltages.
pub(super) fn is_monitor(name: &str) -> bool {
    MONITORS.iter().any(|chip| name.starts_with(chip))
}

/// Whether the firmware tells the speed of the chip's fans.
pub(super) fn is_of_acpi(chip: &Chip) -> bool {
    chip.key.starts_with(OF_ACPI)
}

/// What a voltage is called, and what it was divided by on the way to the
/// chip.
fn voltage(chip: &Chip, channel: &Channel, maker: Option<&str>) -> (String, f64) {
    if !channel.label.is_empty() {
        return (channel.label.clone(), 1.0);
    }
    if chip.key.starts_with("nct67") {
        let is_asus = maker.is_some_and(|maker| maker.starts_with("ASUS"));
        let mut rails = ASUS_RAILS.iter().filter(|_| is_asus);
        if let Some((_, name, by)) = rails.find(|(pin, ..)| *pin == channel.number) {
            return ((*name).to_owned(), *by);
        }
        if let Some((_, name)) = PINS.iter().find(|(pin, _)| *pin == channel.number) {
            return ((*name).to_owned(), 1.0);
        }
    }
    (format!("voltage pin {}", channel.number), 1.0)
}

/// A fan, a voltage, or a part with a temperature.
pub(super) struct Part<'chips> {
    pub(super) chip: &'chips Chip,
    pub(super) channel: &'chips Channel,
    pub(super) entity: Entity,
    pub(super) source: Source,
    /// What the board divided a voltage by before the chip measured it.
    pub(super) divided_by: f64,
}

/// Whether some part has a chip called `name`.
pub(super) fn knows(name: &str) -> bool {
    PARTS.iter().any(|(chip, _, _)| name.starts_with(chip))
}

/// A channel with what it is of.
type Named<'chips> = (&'chips str, &'chips Chip, &'chips Channel);

/// The parts `chips` tell of, in the same order after each boot.
pub(super) fn parts<'chips>(chips: &'chips [Chip], maker: Option<&str>) -> Vec<Part<'chips>> {
    let mut chips: Vec<&Chip> = chips.iter().collect();
    chips.sort_by(|left, right| left.key.cmp(&right.key));
    let mut named: Vec<Named<'_>> = Vec::new();
    for chip in &chips {
        let channels = chip.channels.iter();
        named.extend(channels.filter_map(|channel| Some((name(chip, channel)?, *chip, channel))));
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
    let voltages = chips.into_iter().flat_map(|chip| {
        let channels = chip.channels.iter();
        let of_kind = channels.filter(|channel| channel.kind == Kind::Voltage);
        of_kind.map(move |channel| {
            let (name, by) = voltage(chip, channel, maker);
            Part {
                divided_by: by,
                ..Part::new(name, chip, channel)
            }
        })
    });
    parts.chain(voltages).collect()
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
        Kind::Power | Kind::Voltage => None,
    }
}

impl<'chips> Part<'chips> {
    fn new(name: String, chip: &'chips Chip, channel: &'chips Channel) -> Self {
        let sensor = || entity::sensor("hwmon", &chip.key, channel.name());
        let (kind, id, metric) = match channel.kind {
            Kind::Fan => {
                let id = entity::fan("hwmon", &chip.key, channel.name());
                (EntityKind::Fan, id, Metric::FanSpeed)
            }
            Kind::Voltage => (EntityKind::Sensor, sensor(), Metric::BoardVoltage),
            _ => (EntityKind::Sensor, sensor(), Metric::BoardTemperature),
        };
        let group = if is_of_acpi(chip) {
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
            divided_by: 1.0,
        }
    }
}
