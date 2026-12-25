//! Global banners ordered by priority: errors (persistence failures,
//! quarantined hosts), then warnings (overload, conflicts, degraded hosts)
//! and info.

use dgxtop_core::action::{PersistenceState, PersistenceStatus};
use dgxtop_core::canonical::ImmutableSnapshot;
use dgxtop_core::naming::adapters;
use dgxtop_core::quality::SelectionState;
use dgxtop_core::view::{
    Banner, BannerLevel, DiskHistory, HostState, HostStatus, IntervalView, OverloadState,
};

use super::PresentationContext;
use super::gpu_directory::GpuDirectory;
use super::index::SnapshotLookup;
use super::labels::{bounded_list, host_state_text, label_text, note_text};
use super::slowdown_banner::slowdown_banner;

/// Banners kept per projection, the most severe first.
pub(crate) const MAX_BANNERS: usize = 8;
const MAX_LISTED_PATHS: usize = 4;

/// Facts computed while building the module views.
pub(crate) struct BannerFacts<'a> {
    pub(crate) disabled_in_view: &'a [&'static str],
    pub(crate) conflict_count: usize,
}

pub(crate) fn build_banners(
    context: &PresentationContext<'_>,
    facts: &BannerFacts<'_>,
) -> Vec<Banner> {
    let mut banners = Vec::new();
    settings_file_banner(context.settings.status, &mut banners);
    if let DiskHistory::Failed(issue) = context.disk_history {
        let text = format!("history archive failed: {issue}; only in-memory history is kept");
        push(&mut banners, BannerLevel::Error, note_text(&text));
    }
    host_banners(
        context.hosts,
        context.settings.effective.sampling.gpu_enabled,
        &mut banners,
    );
    slowdown_banners(context, &mut banners);
    overload_banner(
        context.overload,
        context.intervals,
        context.settings.effective.sampling.interval_ms,
        &mut banners,
    );
    if facts.conflict_count > 0 {
        push(
            &mut banners,
            BannerLevel::Warning,
            format!(
                "{} metric(s) in source conflict: values withheld (see Sources)",
                facts.conflict_count
            ),
        );
    }
    if !facts.disabled_in_view.is_empty() {
        push(
            &mut banners,
            BannerLevel::Info,
            format!(
                "module disabled: {} (enable in Settings)",
                facts.disabled_in_view.join(", ")
            ),
        );
    }
    if !context.settings.restart_pending.is_empty() {
        push(
            &mut banners,
            BannerLevel::Info,
            note_text(&format!(
                "restart required to apply: {}",
                bounded_list(context.settings.restart_pending, MAX_LISTED_PATHS)
            )),
        );
    }
    order_and_bound(banners)
}

/// A banner on every view for each GPU its driver slows down (D-146),
/// in words the owner can act on and hide once known (D-147).
fn slowdown_banners(context: &PresentationContext<'_>, banners: &mut Vec<Banner>) {
    if context.slowdowns.is_empty() {
        return;
    }
    let index = SnapshotLookup::new(context.snapshot);
    let directory = GpuDirectory::new(context.catalog, index);
    for slowdown in context.slowdowns {
        let label = label_text(&directory.label_of(&slowdown.gpu));
        banners.push(slowdown_banner(&label, slowdown));
    }
}

/// Highest level first (stable within a level), at most [`MAX_BANNERS`].
pub(crate) fn order_and_bound(mut banners: Vec<Banner>) -> Vec<Banner> {
    banners.sort_by_key(|banner| std::cmp::Reverse(banner.level));
    banners.truncate(MAX_BANNERS);
    banners
}

pub(crate) fn push(banners: &mut Vec<Banner>, level: BannerLevel, text: String) {
    banners.push(Banner::new(level, text));
}

fn settings_file_banner(status: &PersistenceStatus, banners: &mut Vec<Banner>) {
    let detail = status
        .detail
        .as_deref()
        .map_or_default(|detail| format!(": {detail}"));
    let (level, text) = match status.state {
        PersistenceState::Failed => (
            BannerLevel::Error,
            format!("settings could not be saved{detail}; previous values stay active"),
        ),
        PersistenceState::ReadOnlyDiagnostic => (
            BannerLevel::Error,
            format!("settings store has an unknown schema; read-only{detail}"),
        ),
        PersistenceState::Degraded => (
            BannerLevel::Warning,
            format!("settings persistence degraded{detail}"),
        ),
        PersistenceState::Healthy | PersistenceState::Disabled => return,
    };
    push(banners, level, note_text(&text));
}

/// Quarantined hosts need intervention (error); degraded, circuit-open and
/// unavailable hosts are warnings. NVML is skipped when GPU sampling is off.
fn host_banners(hosts: &[HostStatus], gpu_enabled: bool, banners: &mut Vec<Banner>) {
    for host in hosts {
        let level = match host.state {
            HostState::Quarantined => BannerLevel::Error,
            HostState::Degraded | HostState::CircuitOpen | HostState::Unavailable => {
                BannerLevel::Warning
            }
            HostState::Starting | HostState::Healthy | HostState::Disabled => continue,
        };
        if host.adapter_id == adapters::NVML && !gpu_enabled {
            continue;
        }
        let subject = format!("adapter {}", label_text(&host.adapter_id));
        push(banners, level, host_state_text(&subject, host));
    }
}

/// The slowest effective period is what the user must know about.
fn overload_banner(
    overload: OverloadState,
    intervals: &[IntervalView],
    configured_ms: u32,
    banners: &mut Vec<Banner>,
) {
    if overload == OverloadState::Normal {
        return;
    }
    let effective_ms = intervals
        .iter()
        .map(|interval| interval.effective_ms)
        .max()
        .unwrap_or(configured_ms);
    push(
        banners,
        BannerLevel::Warning,
        format!(
            "overload {}: sampling every {effective_ms} ms (configured {configured_ms} ms)",
            overload.label()
        ),
    );
}

/// Series whose independent sources currently disagree.
pub(crate) fn count_conflicts(snapshot: &ImmutableSnapshot) -> usize {
    snapshot
        .domains
        .values()
        .flat_map(|domain| domain.samples.values())
        .filter(|entry| entry.sample.selection_state == SelectionState::Conflict)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::testkit::{Fixture, host_status};

    fn build(fixture: &Fixture, facts: &BannerFacts<'_>) -> Vec<Banner> {
        build_banners(&fixture.context(), facts)
    }

    const NO_FACTS: BannerFacts<'static> = BannerFacts {
        disabled_in_view: &[],
        conflict_count: 0,
    };

    #[test]
    fn errors_sort_before_warnings_and_info() {
        let mut fixture = Fixture::new();
        fixture.overload = OverloadState::Throttled;
        fixture.intervals = vec![IntervalView {
            adapter_id: "procfs".into(),
            read_group: "cpu".into(),
            configured_ms: 1000,
            effective_ms: 2000,
            reason: "overload".into(),
        }];
        fixture.hosts = vec![
            host_status("hwmon", HostState::CircuitOpen, Some("3 timeouts")),
            host_status("nvml", HostState::Quarantined, Some("child not reaped")),
        ];
        fixture.restart_pending = vec!["queues".into()];
        let facts = BannerFacts {
            disabled_in_view: &["disk"],
            conflict_count: 1,
        };
        let banners = build(&fixture, &facts);
        let levels: Vec<BannerLevel> = banners.iter().map(|banner| banner.level).collect();
        assert_eq!(
            levels,
            vec![
                BannerLevel::Error,
                BannerLevel::Warning,
                BannerLevel::Warning,
                BannerLevel::Warning,
                BannerLevel::Info,
                BannerLevel::Info,
            ]
        );
        assert_eq!(
            banners[0].text,
            "adapter nvml quarantined (requires intervention): child not reaped"
        );
        assert_eq!(banners[1].text, "adapter hwmon circuit open: 3 timeouts");
        assert_eq!(
            banners[2].text,
            "overload throttled: sampling every 2000 ms (configured 1000 ms)"
        );
        assert!(
            banners[3]
                .text
                .starts_with("1 metric(s) in source conflict")
        );
        assert_eq!(
            banners[4].text,
            "module disabled: disk (enable in Settings)"
        );
        assert_eq!(banners[5].text, "restart required to apply: queues");
    }

    /// A GPU its driver slows down is told on every view (D-146, D-147):
    /// each GPU once, heat as an error before a power cap's warning, and
    /// each banner carries the topic `Esc` hides it by.
    #[test]
    fn a_slowed_gpu_is_told_on_every_view_and_can_be_hidden() {
        use crate::slowdown::GpuSlowdown;
        let gpu = |id: &str| dgxtop_core::identity::EntityId::new(id).unwrap();
        let slowed = |id: &str, reasons| GpuSlowdown {
            gpu: gpu(id),
            reasons,
            clock_mhz: None,
            power_limit_w: None,
            power_limit_maximum_w: None,
            temperature_c: None,
        };
        let mut fixture = Fixture::new();
        fixture.slowdowns = vec![
            slowed("gpu:GPU-aaaa1111", 0x4),
            slowed("gpu:GPU-bbbb2222", 0x20 | 0x4),
        ];
        let banners = build(&fixture, &NO_FACTS);
        assert_eq!(banners.len(), 2);
        assert_eq!(banners[0].level, BannerLevel::Error);
        assert!(
            banners[0]
                .text
                .contains(" slowed down: power limit, too hot · "),
            "{}",
            banners[0].text
        );
        assert_eq!(banners[1].level, BannerLevel::Warning);
        assert!(banners[1].text.starts_with("GPU"), "{}", banners[1].text);
        assert!(
            banners[1].text.ends_with("normal under load"),
            "{}",
            banners[1].text
        );
        let topic = banners[1].topic.as_ref().expect("a slowdown can be hidden");
        assert_eq!(
            (topic.subject.as_str(), topic.causes),
            ("gpu-slowdown:gpu:GPU-aaaa1111", 0x4)
        );
    }

    #[test]
    fn a_settings_file_that_failed_is_an_error_and_a_degraded_one_a_warning() {
        let mut fixture = Fixture::new();
        fixture.config_status.state = PersistenceState::Failed;
        fixture.config_status.detail = Some("disk full".into());
        let failed = build(&fixture, &NO_FACTS);
        assert_eq!(
            (failed[0].level, failed[0].text.as_str()),
            (
                BannerLevel::Error,
                "settings could not be saved: disk full; previous values stay active"
            )
        );
        fixture.config_status = PersistenceStatus {
            state: PersistenceState::Degraded,
            ..PersistenceStatus::healthy()
        };
        let degraded = build(&fixture, &NO_FACTS);
        assert_eq!(
            (degraded[0].level, degraded[0].text.as_str()),
            (BannerLevel::Warning, "settings persistence degraded")
        );
    }

    #[test]
    fn a_history_that_cannot_be_kept_on_disk_is_told_while_it_fails() {
        let mut fixture = Fixture::new();
        for disk in [DiskHistory::On, DiskHistory::Off] {
            fixture.disk_history = disk;
            assert_eq!(build(&fixture, &NO_FACTS).len(), 0);
        }
        fixture.disk_history = DiskHistory::Failed("no space left on the device".into());
        let banners = build(&fixture, &NO_FACTS);
        assert_eq!(banners.len(), 1);
        assert_eq!(banners[0].level, BannerLevel::Error);
        assert_eq!(
            banners[0].text,
            "history archive failed: no space left on the device; only in-memory history is kept"
        );
    }

    #[test]
    fn nvml_warning_respects_gpu_setting_and_banners_are_bounded() {
        let mut fixture = Fixture::new();
        fixture.hosts = vec![host_status(
            "nvml",
            HostState::Unavailable,
            Some("no driver"),
        )];
        assert_eq!(
            build(&fixture, &NO_FACTS)[0].text,
            "adapter nvml unavailable: no driver"
        );
        fixture.effective.sampling.gpu_enabled = false;
        assert_eq!(build(&fixture, &NO_FACTS).len(), 0);
        fixture.hosts = (0..20)
            .map(|index| host_status(&format!("host{index}"), HostState::Degraded, None))
            .collect();
        assert_eq!(build(&fixture, &NO_FACTS).len(), MAX_BANNERS);
    }
}
