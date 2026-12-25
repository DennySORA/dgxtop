//! Which GPUs there are, in which order and by which names. A GPU is told
//! by its UUID; the driver's index only orders and labels it.

use std::collections::BTreeSet;

use dgxtop_core::entity::{Entity, EntityKind, attributes, gpu_label};
use dgxtop_core::identity::EntityId;
use dgxtop_core::snapshot::Snapshot;

use super::labels::label_text;

/// [`attributes::MEMORY_MODEL`] of a GPU that allocates from system RAM.
const UNIFIED_MEMORY: &str = "unified";
const UNKNOWN_MODEL: &str = "unknown model";

/// Every GPU, by the driver's index; one without an index comes last.
pub(crate) fn gpus(snapshot: &Snapshot) -> Vec<&Entity> {
    let mut gpus: Vec<&Entity> = snapshot
        .entities
        .values()
        .filter(|entity| entity.kind == EntityKind::Gpu)
        .collect();
    gpus.sort_by_key(|gpu| gpu.number(attributes::NVML_INDEX).unwrap_or(u64::MAX));
    gpus
}

/// Its label, also of a GPU that is gone.
pub(crate) fn label_of(snapshot: &Snapshot, gpu: &EntityId) -> String {
    snapshot
        .entity(gpu)
        .map_or_else(|| gpu_label(gpu, None), Entity::gpu_label)
}

/// Its model: `NVIDIA GeForce RTX 5080`.
pub(crate) fn model_of(gpu: &Entity) -> String {
    let model = label_text(&gpu.name);
    if model.is_empty() {
        UNKNOWN_MODEL.to_owned()
    } else {
        model
    }
}

/// Whether it allocates from system RAM and has no memory of its own.
pub(crate) fn has_unified_memory(gpu: &Entity) -> bool {
    gpu.attribute(attributes::MEMORY_MODEL) == Some(UNIFIED_MEMORY)
}

/// The GPUs that allocate from system RAM (D-36).
pub(crate) fn unified_gpus(snapshot: &Snapshot) -> BTreeSet<EntityId> {
    gpus(snapshot)
        .into_iter()
        .filter(|gpu| has_unified_memory(gpu))
        .map(|gpu| gpu.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::snapshot;

    use super::*;

    fn gpu(uuid: &str, index: Option<&str>) -> Entity {
        let gpu = Entity::new(dgxtop_core::entity::gpu(uuid), EntityKind::Gpu, "");
        match index {
            Some(index) => gpu.with(attributes::NVML_INDEX, index),
            None => gpu,
        }
    }

    #[test]
    fn gpus_stand_and_are_named_by_the_drivers_index() {
        let mut snapshot = snapshot();
        for gpu in [
            gpu("GPU-aaaaaaaa-1", Some("10")),
            gpu("GPU-bbbbbbbb-2", None),
            gpu("GPU-cccccccc-3", Some("2")).with(attributes::MEMORY_MODEL, UNIFIED_MEMORY),
        ] {
            snapshot.entities.insert(gpu.id.clone(), gpu);
        }
        let labels: Vec<String> = gpus(&snapshot).iter().map(|gpu| gpu.gpu_label()).collect();
        assert_eq!(labels, ["GPU 2", "GPU 10", "GPU bbbbbbbb"]);
        assert_eq!(model_of(gpus(&snapshot)[0]), UNKNOWN_MODEL);

        let unified = dgxtop_core::entity::gpu("GPU-cccccccc-3");
        assert_eq!(unified_gpus(&snapshot), BTreeSet::from([unified.clone()]));
        assert_eq!(label_of(&snapshot, &unified), "GPU 2");
        let gone = dgxtop_core::entity::gpu("GPU-dddddddd-4");
        assert_eq!(label_of(&snapshot, &gone), "GPU dddddddd");
    }
}
