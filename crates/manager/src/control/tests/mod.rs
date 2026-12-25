//! Manager-level tests: the real control loop with every port faked.
//! AT05 (ingestion handshake), AT08 (settings), AT22
//! (scheduling/epochs), AT23 (fairness, flood), AT39 (bounded shutdown) and
//! projection pacing.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dgxtop_core::canonical::{
    AckStatus, CollectionBatch, CollectionPlan, CollectorState, StoreAck,
};
use dgxtop_core::commands::{About, Command, CommandResult, Setting, ViewKind};
use dgxtop_core::config::Theme;
use dgxtop_core::identity::{ModuleId, ProcessKey};
use dgxtop_core::naming::groups;
use dgxtop_core::observation::{
    BatchStatus, Observation, ObservationBatch, PAGE_CONTINUES, ReadPlan, split_page,
};
use dgxtop_core::overview_history::OverviewBucket;
use dgxtop_core::ports::{
    AdapterJob, ControlCompletion, DispatchError, IngestionCompletion, SessionPort, StateJob,
};
use dgxtop_core::testing::{adapter_id, boot_id, metric_key};
use dgxtop_core::view::{BannerLevel, DiskHistory, SessionState};

use crate::error::ManagerError;
use crate::manager::Manager;
use crate::settings::StartSettings;
use crate::test_support::{
    Harness, HarnessOptions, committed_snapshot, harness_ports, harness_setup, sample_entry,
};

const MS: u64 = 1_000_000;

fn batch_reply(
    plan: &ReadPlan,
    records: Vec<Observation>,
    continues: bool,
    now: u64,
) -> IngestionCompletion {
    let batch = ObservationBatch {
        adapter_id: plan.adapter_id.clone(),
        cycle_id: plan.cycle_id,
        read_group: plan.read_group.clone(),
        started_boot_ns: now.saturating_sub(MS),
        finished_boot_ns: now,
        records,
        status: if continues {
            BatchStatus::Partial
        } else {
            BatchStatus::Ok
        },
        error_code: continues.then(|| PAGE_CONTINUES.to_owned()),
    };
    IngestionCompletion::Batch {
        adapter_id: plan.adapter_id.clone(),
        request_id: plan.request_id,
        host_generation: plan.host_generation,
        result: Ok(Arc::new(batch)),
    }
}

fn group_of(plan: &ReadPlan) -> String {
    split_page(plan.read_group.as_str()).0.to_owned()
}

/// Harness with procfs up and its first discovery and readings answered.
fn ready_harness(options: &HarnessOptions) -> Harness {
    let mut harness = Harness::new(options);
    harness.host_up("procfs", 1, Some(5000));
    let reads = harness.answer_discovery(&Vec::new());
    assert_eq!(reads.len(), 0);
    answer_reads(&mut harness);
    harness
}

/// Answers the reads that wait, and those that follow on them, with an
/// empty reading.
fn answer_reads(harness: &mut Harness) {
    loop {
        let jobs = harness.ports.adapters.take();
        let plans = harness.ports.collectors.take();
        if jobs.is_empty() && plans.is_empty() {
            return;
        }
        for job in jobs {
            if let AdapterJob::Read(plan) = job {
                let now = harness.now_ns();
                harness.ingest(batch_reply(&plan, Vec::new(), false, now));
            }
        }
        harness.settle();
        for plan in plans {
            commit(harness, &plan, 1);
        }
    }
}

/// Advances time until a read of `group` is dispatched; other reads get an
/// immediate empty final reply.
fn next_read_of(harness: &mut Harness, group: &str) -> ReadPlan {
    for _ in 0..500 {
        harness.ports.clock.advance_ms(10);
        harness.settle();
        let mut found = None;
        for job in harness.ports.adapters.take() {
            match job {
                AdapterJob::Read(plan) if group_of(&plan) == group && found.is_none() => {
                    found = Some(plan);
                }
                AdapterJob::Read(plan) => {
                    let now = harness.now_ns();
                    harness.ingest(batch_reply(&plan, Vec::new(), false, now));
                }
                AdapterJob::Discover(_) => {}
            }
        }
        harness.settle();
        if let Some(plan) = found {
            return plan;
        }
    }
    panic!("no read of {group}");
}

/// Answers reads for up to `limit_ms`; returns whether a discovery request
/// was dispatched meanwhile.
fn discovery_within(harness: &mut Harness, limit_ms: u64) -> bool {
    for _ in 0..limit_ms / 10 {
        for job in harness.ports.adapters.take() {
            match job {
                AdapterJob::Discover(_) => return true,
                AdapterJob::Read(plan) => {
                    let now = harness.now_ns();
                    harness.ingest(batch_reply(&plan, Vec::new(), false, now));
                }
            }
        }
        harness.ports.clock.advance_ms(10);
        harness.settle();
    }
    false
}

fn collected(plan: &CollectionPlan) -> Box<CollectionBatch> {
    Box::new(CollectionBatch {
        batch_id: plan.batch_id,
        collector_id: plan.collector_id.clone(),
        cycle_id: plan.cycle_id,
        epoch: plan.epoch,
        catalog_revision: plan.catalog.revision,
        policy_revision: plan.policy.revision,
        state_base_revision: plan.state_revision,
        canonical: Vec::new(),
        explanations: Vec::new(),
        inputs: plan.inputs.clone(),
        process_table: None,
        next_state: CollectorState::default(),
        failures: Vec::new(),
    })
}

fn change(harness: &mut Harness, setting: Setting) {
    harness.submit(Command::Set(setting));
    harness.settle();
}

// ----- AT22 -----------------------------------------------------------------

#[test]
fn a_late_reply_of_the_old_epoch_is_dropped_after_an_interval_change() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let stale_plan = next_read_of(&mut harness, "memory");
    change(&mut harness, Setting::Interval(2000));
    assert_eq!(
        harness.results(),
        [CommandResult {
            about: About::Setting,
            level: BannerLevel::Info,
            text: "sampling interval: configured 2000 ms, effective 2000 ms".into(),
        }]
    );
    // The reply to the old-epoch request arrives late: dropped.
    let collectors_before = harness.ports.collectors.len();
    let now = harness.now_ns();
    harness.ingest(batch_reply(&stale_plan, Vec::new(), false, now));
    harness.settle();
    assert_eq!(
        harness.ports.collectors.len(),
        collectors_before,
        "no pollution"
    );
    let intervals = harness.manager.core().scheduler.intervals();
    let memory = intervals
        .iter()
        .find(|view| view.read_group == "memory")
        .unwrap();
    assert_eq!((memory.configured_ms, memory.effective_ms), (2000, 2000));
}

/// The intervals the state was told.
fn told_intervals(harness: &Harness) -> Vec<u32> {
    harness
        .ports
        .state
        .take()
        .into_iter()
        .filter_map(|job| match job {
            StateJob::SetInterval(interval_ms) => Some(interval_ms),
            _ => None,
        })
        .collect()
}

/// The state keeps its own timing (how long a value is current), so another
/// interval must reach it, also when its queue is full at that moment.
#[test]
fn another_interval_reaches_the_state_once_it_takes_jobs() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.ports.state.take();
    change(&mut harness, Setting::Interval(2000));
    assert_eq!(told_intervals(&harness), [2000]);
    harness.ports.state.set_busy(true);
    change(&mut harness, Setting::Interval(500));
    assert_eq!(told_intervals(&harness), [0; 0]);
    harness.ports.state.set_busy(false);
    for expected in [vec![500], vec![]] {
        harness.ports.clock.advance_ms(1_100);
        harness.settle();
        assert_eq!(told_intervals(&harness), expected, "told once");
    }
}

#[test]
fn at22_host_restart_drops_the_request_records_a_gap_and_rediscovers() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let lost = next_read_of(&mut harness, "cpu");
    harness.ports.state.take();
    harness.ports.clock.advance_ms(2_000);
    harness.host_up("procfs", 2, Some(6000));
    let gaps: Vec<_> = harness
        .ports
        .state
        .take()
        .into_iter()
        .filter_map(|job| match job {
            StateJob::Gap(gap) => Some(gap),
            _ => None,
        })
        .collect();
    assert!(gaps.iter().any(|gap| gap.reason == "host_restarted"));
    assert!(
        discovery_within(&mut harness, 200),
        "the new incarnation is rediscovered early (earliest-deadline order)"
    );
    let collectors_before = harness.ports.collectors.len();
    let now = harness.now_ns();
    harness.ingest(batch_reply(&lost, Vec::new(), false, now));
    harness.settle();
    assert_eq!(
        harness.ports.collectors.len(),
        collectors_before,
        "the lost request's late reply is never collected"
    );
}

#[test]
fn a_refused_read_dispatch_is_deferred_and_retried() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.ports.state.take();
    harness.ports.adapters.set_busy(true);
    for _ in 0..200 {
        if harness.ports.adapters.refused() > 0 {
            break;
        }
        harness.ports.clock.advance_ms(10);
        harness.settle();
    }
    assert!(
        harness.ports.adapters.refused() > 0,
        "a due read met the busy worker"
    );
    harness.ports.adapters.set_busy(false);
    harness.ports.clock.advance_ms(30);
    harness.settle();
    let retried = harness
        .ports
        .adapters
        .take()
        .into_iter()
        .any(|job| matches!(job, AdapterJob::Read(_)));
    assert!(
        retried,
        "the deferred read goes out once the worker accepts"
    );
    let gaps = harness
        .ports
        .state
        .take()
        .into_iter()
        .filter(|job| matches!(job, StateJob::Gap(_)))
        .count();
    assert_eq!(gaps, 0, "a short deferral misses no slot");
}

// ----- AT05 -----------------------------------------------------------------

#[test]
fn at05_pages_accumulate_into_one_job_and_state_advances_only_after_the_ack() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let first = next_read_of(&mut harness, "cpu");
    harness.ports.collectors.take();
    let now = harness.now_ns();
    harness.ingest(batch_reply(&first, Vec::new(), true, now));
    harness.settle();
    // The next page of the same cycle is requested immediately.
    let jobs = harness.ports.adapters.take();
    let AdapterJob::Read(second) = &jobs[0] else {
        panic!("page request expected: {jobs:?}");
    };
    assert_eq!(second.cycle_id, first.cycle_id);
    assert_eq!(second.read_group.as_str(), "cpu:1");
    assert!(
        harness
            .ports
            .collectors
            .take()
            .iter()
            .all(|plan| plan.collector_id.as_str() != "cpu"),
        "no cpu job before the last page"
    );
    harness.ingest(batch_reply(second, Vec::new(), false, now));
    harness.settle();
    let plans: Vec<_> = harness
        .ports
        .collectors
        .take()
        .into_iter()
        .filter(|plan| plan.collector_id.as_str() == "cpu")
        .collect();
    assert_eq!(plans.len(), 1);
    let plan = &plans[0];
    assert_eq!(plan.collector_id.as_str(), "cpu");
    assert_eq!(plan.inputs.len(), 2, "both pages in one job");
    assert_eq!(plan.state_revision, 0);
    // Collected -> guarded commit.
    harness.ingest(IngestionCompletion::Collected(collected(plan)));
    harness.settle();
    let commits: Vec<_> = harness
        .ports
        .state
        .take()
        .into_iter()
        .filter_map(|job| match job {
            StateJob::Commit { guard, .. } => Some(guard),
            _ => None,
        })
        .collect();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].expected_epoch, 1);
    assert_eq!(commits[0].state_base_revision, 0);
    // The state adopted next_state; the ack lets the collector run again.
    let cpu = metric_key("cpu", "cpu.utilization.total", "host");
    harness.ports.snapshots.set(committed_snapshot(
        2,
        vec![("cpu", sample_entry(&cpu, Some(42.0), now))],
    ));
    harness.ports.snapshots.set_collector_state("cpu", 1);
    harness.ingest(IngestionCompletion::Committed(StoreAck {
        batch_id: plan.batch_id,
        collector_id: plan.collector_id.clone(),
        status: AckStatus::Committed,
        committed_revision: 2,
        state_revision: 1,
        reason: None,
    }));
    harness.settle();
    let next = next_read_of(&mut harness, "cpu");
    let now = harness.now_ns();
    harness.ingest(batch_reply(&next, Vec::new(), false, now));
    harness.settle();
    let plans = harness.ports.collectors.take();
    let cpu_plan = plans
        .iter()
        .find(|plan| plan.collector_id.as_str() == "cpu")
        .unwrap();
    assert_eq!(cpu_plan.state_revision, 1, "new base only after the ack");
}

// ----- AT23 -----------------------------------------------------------------

#[test]
fn at23_iteration_is_fair_8_control_8_commands_4_ingestion() {
    let mut harness = ready_harness(&HarnessOptions::default());
    for _ in 0..20 {
        harness.control(ControlCompletion::SettingsSaved(Ok(())));
        harness.show(|_| {});
        harness.ingest(IngestionCompletion::HostStatus(
            dgxtop_core::view::HostStatus {
                adapter_id: "ghost".into(),
                state: dgxtop_core::view::HostState::Healthy,
                generation: 1,
                pid: None,
                last_success_boot_ns: None,
                consecutive_failures: 0,
                backoff_until_boot_ns: None,
                detail: None,
            },
        ));
    }
    let iteration = harness.step();
    assert!(iteration.more_ready);
    let (control, commands, ingestion) = harness.manager.queued();
    assert!((12..20).contains(&control), "control left {control}");
    assert!((12..20).contains(&commands), "commands left {commands}");
    assert!((16..20).contains(&ingestion), "ingestion left {ingestion}");
    harness.settle();
    assert_eq!(harness.manager.queued(), (0, 0, 0));
}

/// A flood of commands meets a full queue at once instead of waiting, the
/// timers keep firing between them, and a quit goes past them.
#[test]
fn at23_a_command_flood_starves_neither_the_timers_nor_a_quit() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let started = Instant::now();
    let mut busy = 0u32;
    let mut reads = 0u32;
    for _ in 0..100 {
        for _ in 0..1000 {
            let show = Command::Show(SessionState::default());
            match harness.session.submit(show) {
                Ok(()) => {}
                Err(refused) => {
                    assert_eq!(refused, DispatchError::Busy);
                    busy += 1;
                }
            }
        }
        harness.ports.clock.advance_ms(20);
        harness.step();
        for job in harness.ports.adapters.take() {
            if let AdapterJob::Read(plan) = job {
                reads += 1;
                let now = harness.now_ns();
                harness.ingest(batch_reply(&plan, Vec::new(), false, now));
            }
        }
    }
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(busy > 90_000, "busy {busy}");
    assert!(reads >= 3, "{reads} reads during the flood");
    harness.session.request_shutdown("flood test");
    harness.step();
    assert!(harness.session.shutdown_requested());
    harness.settle();
    let summary = harness.manager.summary().expect("shutdown finished");
    assert!(!summary.timed_out);
}

// ----- AT08 -----------------------------------------------------------------

/// A change counts at once and is given out to be saved; what the screen
/// shows of it needs no words.
#[test]
fn at08_a_changed_setting_counts_at_once_and_is_saved() {
    let mut harness = ready_harness(&HarnessOptions::default());
    for setting in [
        Setting::Interval(500),
        Setting::Folded(vec!["network".into(), "disk".into()]),
        Setting::Module {
            id: ModuleId::new("disk").unwrap(),
            shown: false,
        },
        Setting::Theme(Theme::Green),
    ] {
        harness.submit(Command::Set(setting));
    }
    harness.settle();
    assert_eq!(
        harness.told(),
        [
            "sampling interval: configured 500 ms, effective 500 ms",
            "module disk disabled"
        ]
    );
    harness.ports.clock.advance_ms(100);
    harness.settle();
    let projection = harness.session.take_projection().expect("a projection");
    assert_eq!(projection.header.configured_interval_ms, 500);
    assert_eq!(projection.header.theme, Theme::Green);
    assert_eq!(projection.settings.folded, ["disk", "network"]);
    assert!(!projection.settings.shows("disk"));
    let saved: Vec<_> = harness.ports.saved.try_iter().collect();
    assert_eq!(saved.len(), 4, "one for each change");
    assert_eq!(saved[3], projection.settings);
}

/// Switched off, the GPUs are not asked any more; switched on again, they
/// are.
#[test]
fn at08_the_gpus_are_read_as_set() {
    let options = HarnessOptions {
        adapters: vec![adapter_id("nvml")],
        ..HarnessOptions::default()
    };
    let mut harness = Harness::new(&options);
    harness.host_up("nvml", 1, None);
    harness.answer_discovery(&[]);
    let read = |harness: &mut Harness| {
        harness.ports.clock.advance_ms(1_100);
        harness.settle();
        let jobs = harness.ports.adapters.take();
        for job in &jobs {
            if let AdapterJob::Read(plan) = job {
                harness.ingest(batch_reply(plan, Vec::new(), false, harness.now_ns()));
            }
        }
        harness.settle();
        !jobs.is_empty()
    };
    assert!(read(&mut harness));
    change(&mut harness, Setting::GpuEnabled(false));
    harness.ports.adapters.take();
    assert!(!read(&mut harness) && !read(&mut harness));
    change(&mut harness, Setting::GpuEnabled(true));
    assert!(read(&mut harness));
}

/// A setting that cannot be saved still counts in this run; the user is
/// told once, and the Settings view as long as it lasts.
#[test]
fn at08_a_failed_save_is_told_and_the_change_stays() {
    let mut harness = ready_harness(&HarnessOptions::default());
    change(&mut harness, Setting::NetworkRows(5));
    harness.control(ControlCompletion::SettingsSaved(Err("disk full".into())));
    harness.settle();
    let trouble = "settings not saved: disk full";
    assert_eq!(
        harness.results(),
        [CommandResult {
            about: About::Setting,
            level: BannerLevel::Error,
            text: trouble.into(),
        }]
    );
    harness.ports.clock.advance_ms(100);
    harness.settle();
    let projection = harness.session.take_projection().expect("a projection");
    assert_eq!(projection.settings_trouble.as_deref(), Some(trouble));
    assert_eq!(projection.settings.network_max_visible, 5);
}

/// What is wrong with the file is the first thing the screen is told.
#[test]
fn at08_a_trouble_with_the_file_is_told_at_the_start() {
    let trouble = "viewer.theme: \"neon\" is not dark, cyan, green or amber, so dark holds";
    let options = HarnessOptions {
        settings: StartSettings {
            trouble: Some(trouble.into()),
            ..StartSettings::default()
        },
        ..HarnessOptions::default()
    };
    let harness = Harness::new(&options);
    let results = harness.results();
    assert_eq!(results.len(), 1);
    assert_eq!(
        (results[0].level, results[0].text.as_str()),
        (BannerLevel::Warning, trouble)
    );
    let projection = harness.session.take_projection().expect("a projection");
    assert_eq!(projection.settings_trouble.as_deref(), Some(trouble));
}

// ----- AT39 -----------------------------------------------------------------

#[test]
fn at39_clean_shutdown_finishes_at_once() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.manager.shutdown_trigger().trigger("test");
    harness.step();
    let summary = harness.manager.summary().expect("finished");
    assert!(!summary.timed_out);
    assert_eq!(summary.reason, "test");
    assert!(harness.session.shutdown_requested());
}

// ----- presentation ------------------------------------------------------------

/// Answers every read until each collector holds a job.
fn jobs_of_every_collector(harness: &mut Harness) -> Vec<CollectionPlan> {
    let mut plans: Vec<CollectionPlan> = Vec::new();
    for _ in 0..500 {
        harness.ports.clock.advance_ms(10);
        harness.settle();
        for job in harness.ports.adapters.take() {
            if let AdapterJob::Read(plan) = job {
                let now = harness.now_ns();
                harness.ingest(batch_reply(&plan, Vec::new(), false, now));
            }
        }
        harness.settle();
        plans.extend(harness.ports.collectors.take());
        let collectors: BTreeSet<_> = plans.iter().map(|plan| &plan.collector_id).collect();
        if collectors.len() == 3 {
            return plans;
        }
    }
    panic!("not every collector got a job: {plans:?}");
}

/// Collects and commits `plan` without moving the clock.
fn commit(harness: &mut Harness, plan: &CollectionPlan, revision: u64) {
    harness.ingest(IngestionCompletion::Collected(collected(plan)));
    harness.settle();
    harness.ports.state.take();
    harness.ingest(IngestionCompletion::Committed(StoreAck {
        batch_id: plan.batch_id,
        collector_id: plan.collector_id.clone(),
        status: AckStatus::Committed,
        committed_revision: revision,
        state_revision: 0,
        reason: None,
    }));
    harness.settle();
}

/// Takes every pending projection; returns how many there were.
fn projections(harness: &Harness) -> usize {
    std::iter::from_fn(|| harness.session.take_projection()).count()
}

/// Every collector's commit used to build a projection; the commits of one
/// cycle now share one, built as soon as the last has committed.
#[test]
fn the_commits_of_one_cycle_share_one_projection() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let plans = jobs_of_every_collector(&mut harness);
    // Past the input spacing, so only the pacing can hold a frame back.
    harness.ports.clock.advance_ms(60);
    harness.settle();
    assert!(
        harness.ports.adapters.take().is_empty(),
        "no read in flight"
    );
    projections(&harness);
    let (last, first) = plans.split_last().unwrap();
    for (revision, plan) in (2..).zip(first) {
        commit(&mut harness, plan, revision);
        assert_eq!(projections(&harness), 0, "the cycle is still committing");
    }
    commit(&mut harness, last, 9);
    assert_eq!(projections(&harness), 1, "one frame for the whole cycle");
}

/// A collector that takes long holds the cycle's frame back for at most
/// the settle window.
#[test]
fn a_slow_collector_delays_the_projection_by_at_most_the_settle_window() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let plans = jobs_of_every_collector(&mut harness);
    projections(&harness);
    commit(&mut harness, &plans[0], 2);
    harness.ports.clock.advance_ms(49);
    harness.settle();
    assert_eq!(projections(&harness), 0);
    harness.ports.clock.advance_ms(1);
    harness.settle();
    assert_eq!(projections(&harness), 1);
}

/// Input never waits for a settling cycle.
#[test]
fn a_view_change_gets_a_projection_while_a_cycle_settles() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let plans = jobs_of_every_collector(&mut harness);
    harness.ports.clock.advance_ms(50);
    harness.settle();
    projections(&harness);
    commit(&mut harness, &plans[0], 2);
    assert_eq!(projections(&harness), 0);
    harness.show(|state| state.view = ViewKind::Settings);
    harness.settle();
    let projection = harness.session.take_projection().expect("prompt frame");
    assert_eq!(projection.session.view, ViewKind::Settings);
}

// ----- history -----------------------------------------------------------------

/// The history view draws the series the snapshot reports with the bars the
/// history holds, in the frame that answers the view change.
#[test]
fn the_history_view_draws_its_charts_in_its_first_frame() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let cpu = metric_key("cpu", "cpu.utilization.total", "host");
    let now = harness.now_ns();
    harness.ports.snapshots.set(committed_snapshot(
        2,
        vec![("cpu", sample_entry(&cpu, Some(42.0), now))],
    ));
    let mut bar = OverviewBucket::new(1_790_000_000_000_000_000);
    bar.hold(42.0, 1_000_000_000);
    let issue = DiskHistory::Failed("no space left".to_owned());
    harness.ports.overview.set(vec![bar], issue.clone());
    harness.session.take_projection();
    harness.show(|state| state.view = ViewKind::History);
    harness.ports.clock.advance_ms(50);
    harness.settle();
    let projection = harness.session.take_projection().expect("a frame");
    let history = projection.modules.history.as_deref().expect("the view");
    assert_eq!(history.disk, issue);
    assert_eq!(history.charts.len(), 1);
    assert_eq!(history.charts[0].series, cpu);
    assert_eq!(history.charts[0].points[0].mean, Some(42.0));
    assert!(
        projection.banners[0].text.contains("no space left"),
        "{:?}",
        projection.banners
    );
    let asked = harness.ports.overview.take_asked();
    assert_eq!(asked.len(), 1, "one chart, read once");
}

// ----- construction ----------------------------------------------------------------

#[test]
fn invalid_setups_are_rejected() {
    let duplicate = HarnessOptions {
        adapters: vec![adapter_id("procfs"), adapter_id("procfs")],
        ..HarnessOptions::default()
    };
    let (ports, _) = harness_ports(&duplicate);
    assert!(matches!(
        Manager::new(harness_setup(&duplicate), ports),
        Err(ManagerError::InvalidSetup(_))
    ));
    let options = HarnessOptions::default();
    let mut setup = harness_setup(&options);
    setup.boot_id = boot_id("another-boot");
    let (ports, _) = harness_ports(&options);
    assert!(matches!(
        Manager::new(setup, ports),
        Err(ManagerError::InvalidSetup(_))
    ));
}

mod process_history;
mod stops;
