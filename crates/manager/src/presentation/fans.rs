//! The fans of the machine and those on a GPU's own card.

use std::cmp::Ordering;

use dgxtop_core::entity::{Entity, EntityKind};
use dgxtop_core::metric::{Metric, Unit};
use dgxtop_core::snapshot::Entry;
use dgxtop_core::view::FanView;

use super::cells::{Cells, nothing};
use super::gpus::has_unified_memory;

/// The machine's own: nobody tells what is asked of them, only how fast they
/// turn.
pub(super) fn machine_fans(cells: &Cells<'_>) -> Vec<FanView> {
    let fans = turning(cells).into_iter();
    let view = |(label, entry)| FanView {
        label,
        speed: nothing(Unit::Percent),
        rpm: cells.cell_of(entry),
    };
    fans.map(view).collect()
}

/// How fast each of the machine's own turns.
pub(super) fn turning<'a>(cells: &Cells<'a>) -> Vec<(String, &'a Entry)> {
    cells.each(EntityKind::Fan, Metric::FanSpeed)
}

/// Those on the card of `gpu`: 2 before 10.
pub(super) fn card_fans(cells: &Cells<'_>, gpu: &Entity) -> Vec<FanView> {
    let id = gpu.id.as_str();
    let told = cells.snapshot.values.of_entity(Metric::GpuFanSpeed, id);
    let mut fans: Vec<(u32, FanView)> = told
        .iter()
        .filter_map(|entry| {
            let scope = entry.series.scope.as_str();
            let (_, number) = scope.split_once(':')?;
            let fan = FanView {
                label: format!("fan {number}"),
                speed: cells.cell_of(entry),
                rpm: cells.cell_in(Metric::GpuFanRpm, id, scope),
            };
            Some((number.parse().ok()?, fan))
        })
        .collect();
    fans.sort_by_key(|(number, _)| *number);
    fans.into_iter().map(|(_, fan)| fan).collect()
}

/// Those that cool `gpu`: on its card, or the machine's where it is one chip
/// with the CPU.
pub(super) fn cooling_fans(cells: &Cells<'_>, gpu: &Entity) -> Vec<FanView> {
    if has_unified_memory(gpu) {
        machine_fans(cells)
    } else {
        card_fans(cells, gpu)
    }
}

pub(super) fn fastest(fans: Vec<FanView>) -> Option<FanView> {
    let turns = |fan: &FanView| fan.rpm.value_f64().or_else(|| fan.speed.value_f64());
    let by_turns = |left: &FanView, right: &FanView| {
        let order = turns(left).partial_cmp(&turns(right));
        order.unwrap_or(Ordering::Equal)
    };
    fans.into_iter().max_by(by_turns)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{SCOPE_DEVICE, attributes};
    use dgxtop_core::testing::{add, measured, put, snapshot};
    use dgxtop_state::Trends;

    use super::*;

    fn labels(fans: &[FanView]) -> Vec<&str> {
        fans.iter().map(|fan| fan.label.as_str()).collect()
    }

    /// The chip of a DGX Spark is one with its CPU: what cools the machine
    /// cools it.
    #[test]
    fn a_gpu_is_cooled_by_its_own_fans_or_by_the_machines() {
        const CARD: &str = "gpu:GPU-a";
        const CHIP: &str = "gpu:GPU-b";
        let mut snapshot = snapshot();
        for (number, turns) in [("10", 900.0), ("2", 2_192.0), ("1", 2_142.0)] {
            let id = format!("fan:{number}");
            let name = format!("fan {number}");
            add(&mut snapshot, Entity::new(&*id, EntityKind::Fan, name));
            let turns = measured(turns, 1);
            put(&mut snapshot, Metric::FanSpeed, &*id, SCOPE_DEVICE, turns);
        }
        for (scope, asked) in [("fan:0", 45.0), ("fan:1", 47.0)] {
            let asked = measured(asked, 1);
            put(&mut snapshot, Metric::GpuFanSpeed, CARD, scope, asked);
        }
        let turns = measured(1_480.0, 1);
        put(&mut snapshot, Metric::GpuFanRpm, CARD, "fan:0", turns);
        let trends = Trends::default();
        let cells = Cells {
            snapshot: &snapshot,
            trends: &trends,
            now_ns: 2,
        };
        let card = Entity::new(CARD, EntityKind::Gpu, "NVIDIA GeForce RTX 5080");
        let chip = Entity::new(CHIP, EntityKind::Gpu, "NVIDIA GB10");
        let chip = chip.with(attributes::MEMORY_MODEL, "unified");

        let own = cooling_fans(&cells, &card);
        assert_eq!(labels(&own), ["fan 0", "fan 1"]);
        assert_eq!(own[0].rpm.value_f64(), Some(1_480.0));
        let machines = cooling_fans(&cells, &chip);
        assert_eq!(labels(&machines), ["fan 1", "fan 2", "fan 10"]);
        let fastest = fastest(machines).unwrap();
        assert_eq!(fastest.label, "fan 2");
        assert_eq!(fastest.rpm.value_f64(), Some(2_192.0));
        assert!(!fastest.speed.is_reported());
    }
}
