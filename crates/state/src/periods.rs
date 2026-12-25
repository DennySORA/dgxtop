//! How often the sources of a batch are read, which decides how long their
//! values stay current.

use std::collections::BTreeMap;
use std::sync::Arc;

use dgxtop_core::clock::ms_to_ns;
use dgxtop_core::identity::SourceId;
use dgxtop_core::naming::{PeriodClass, READ_GROUPS, is_replay_adapter};
use dgxtop_core::ports::IngressBatch;
use dgxtop_core::sampling::SamplingTiming;

/// Period of an adapter read group (replay groups mirror `<adapter>.<group>`;
/// the `:<page>` suffix of paged groups is ignored, see
/// `dgxtop_core::observation::split_page`). Unknown groups use the fast
/// period, which can only shorten (never stretch) a stale deadline.
fn group_period_ns(timing: &SamplingTiming, adapter: &str, read_group: &str) -> u64 {
    let (unpaged, _page) = dgxtop_core::observation::split_page(read_group);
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
        Some(PeriodClass::Capacity) => timing.capacity_period_ns,
        Some(PeriodClass::SlowHealth) => timing.slow_period_ns,
        Some(PeriodClass::Fast) | None => timing.fast_period_ns,
    }
}

/// Known period of every source read by the batch's inputs:
/// `max(read group period, source update interval)`, as for freshness.
pub(crate) fn source_periods(
    inputs: &[Arc<IngressBatch>],
    timing: &SamplingTiming,
) -> BTreeMap<SourceId, u64> {
    let mut periods = BTreeMap::new();
    for input in inputs {
        let batch = input.batch();
        let group = group_period_ns(timing, batch.adapter_id.as_str(), batch.read_group.as_str());
        for observation in &batch.records {
            let update = observation
                .source_update_interval_ms
                .map_or(0, |interval| ms_to_ns(u64::from(interval)));
            let period = group.max(update);
            periods
                .entry(observation.provenance.source_id.clone())
                .and_modify(|known: &mut u64| *known = (*known).max(period))
                .or_insert(period);
        }
    }
    periods
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::config::Config;
    use dgxtop_core::testing::{ObservationBuilder, batch_of, metric_key, source_id};

    #[test]
    fn periods_follow_read_groups_and_update_intervals() {
        let timing = SamplingTiming::from_sampling(&Config::defaults().unwrap().sampling);
        assert_eq!(
            group_period_ns(&timing, "nvml", "fast"),
            timing.fast_period_ns
        );
        assert_eq!(
            group_period_ns(&timing, "nvml", "slow_health"),
            timing.slow_period_ns
        );
        assert_eq!(
            group_period_ns(&timing, "filesystem", "capacity:2"),
            timing.capacity_period_ns
        );
        assert_eq!(
            group_period_ns(&timing, "replay-1", "filesystem.capacity:1"),
            timing.capacity_period_ns
        );
        assert_eq!(
            group_period_ns(&timing, "replay-1", "filesystem.capacity"),
            timing.capacity_period_ns
        );
        assert_eq!(
            group_period_ns(&timing, "unknown", "x"),
            timing.fast_period_ns
        );

        let key = metric_key("gpu:0", "gpu.temperature", "gpu");
        let mut slow = ObservationBuilder::new(key.clone(), "nvml", "nvml:0:temp")
            .f64(1.0)
            .build();
        slow.source_update_interval_ms = Some(10_000);
        let fast = ObservationBuilder::new(key, "nvml", "nvml:0:power")
            .f64(1.0)
            .build();
        let input = Arc::new(IngressBatch::new(
            batch_of("nvml", "fast", 1, vec![slow, fast]),
            None,
        ));
        let periods = source_periods(&[input], &timing);
        assert_eq!(
            periods[&source_id("nvml:0:temp")],
            10 * timing.fast_period_ns
        );
        assert_eq!(periods[&source_id("nvml:0:power")], timing.fast_period_ns);
    }
}
