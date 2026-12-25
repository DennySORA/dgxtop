//! How often the sources of a batch are read, which decides how long their
//! values stay current.

use std::collections::BTreeMap;
use std::sync::Arc;

use dgxtop_core::identity::SourceId;
use dgxtop_core::naming::{PeriodClass, READ_GROUPS, is_replay_adapter};
use dgxtop_core::observation::{ObservationBatch, split_page};
use dgxtop_core::sampling::SLOW_INTERVAL_MS;

/// Period of an adapter read group (replay groups mirror `<adapter>.<group>`;
/// the `:<page>` suffix of paged groups is ignored, see
/// `dgxtop_core::observation::split_page`). Unknown groups use the interval,
/// which can only shorten (never stretch) a stale deadline.
fn group_period_ms(interval_ms: u32, adapter: &str, read_group: &str) -> u32 {
    let (unpaged, _page) = split_page(read_group);
    let (adapter, base) = if is_replay_adapter(adapter) {
        unpaged.split_once('.').unwrap_or((adapter, unpaged))
    } else {
        (adapter, unpaged)
    };
    let class = READ_GROUPS
        .iter()
        .find(|spec| spec.adapter == adapter && spec.group == base)
        .map(|spec| spec.period);
    match class {
        Some(PeriodClass::Slow) => SLOW_INTERVAL_MS,
        Some(PeriodClass::Fast) | None => interval_ms,
    }
}

/// Known period in milliseconds of every source read by the batch's inputs:
/// `max(read group period, source update interval)`, as for freshness.
pub(crate) fn source_periods(
    inputs: &[Arc<ObservationBatch>],
    interval_ms: u32,
) -> BTreeMap<SourceId, u32> {
    let mut periods = BTreeMap::new();
    for batch in inputs {
        let group = group_period_ms(
            interval_ms,
            batch.adapter_id.as_str(),
            batch.read_group.as_str(),
        );
        for observation in &batch.records {
            let period = group.max(observation.source_update_interval_ms.unwrap_or(0));
            periods
                .entry(observation.provenance.source_id.clone())
                .and_modify(|known: &mut u32| *known = (*known).max(period))
                .or_insert(period);
        }
    }
    periods
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::testing::{ObservationBuilder, batch_of, metric_key, source_id};

    #[test]
    fn periods_follow_read_groups_and_update_intervals() {
        for (adapter, group, period_ms) in [
            ("nvml", "fast", 1000),
            ("nvml", "slow_health", 5000),
            ("filesystem", "capacity:2", 5000),
            ("replay-1", "filesystem.capacity:1", 5000),
            ("replay-1", "filesystem.capacity", 5000),
            ("unknown", "x", 1000),
        ] {
            assert_eq!(
                group_period_ms(1000, adapter, group),
                period_ms,
                "{adapter}/{group}"
            );
        }

        let key = metric_key("gpu:0", "gpu.temperature", "gpu");
        let mut slow = ObservationBuilder::new(key.clone(), "nvml", "nvml:0:temp")
            .f64(1.0)
            .build();
        slow.source_update_interval_ms = Some(10_000);
        let fast = ObservationBuilder::new(key, "nvml", "nvml:0:power")
            .f64(1.0)
            .build();
        let batch = Arc::new(batch_of("nvml", "fast", 1, vec![slow, fast]));
        let periods = source_periods(&[batch], 1000);
        assert_eq!(periods[&source_id("nvml:0:temp")], 10_000);
        assert_eq!(periods[&source_id("nvml:0:power")], 1000);
    }
}
