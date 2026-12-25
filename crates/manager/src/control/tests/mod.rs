//! Manager-level tests: the real control loop with every port faked.
//! AT05 (ingestion handshake), AT08 (configuration), AT22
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
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::naming::groups;
use dgxtop_core::observation::{
    BatchStatus, IPC_PROTOCOL_VERSION, Observation, ObservationBatch, PAGE_CONTINUES, ReadPlan,
    split_page,
};
use dgxtop_core::overview_history::OverviewBucket;
use dgxtop_core::ports::{
    AdapterJob, ConfigJob, ControlCompletion, DispatchError, IngestionCompletion, IngressBatch,
    PersistError, PersistReceipt, SessionPort, StateJob,
};
use dgxtop_core::testing::{boot_id, metric_key};
use dgxtop_core::view::{BannerLevel, DiskHistory, SessionState};
use uuid::Uuid;

use crate::error::ManagerError;
use crate::manager::Manager;
use crate::test_support::{
    Harness, HarnessOptions, committed_snapshot, harness_ports, harness_setup, manifest,
    sample_entry,
};

const MS: u64 = 1_000_000;

fn batch_reply(
    plan: &ReadPlan,
    records: Vec<Observation>,
    continues: bool,
    now: u64,
) -> IngestionCompletion {
    let batch = ObservationBatch {
        protocol_version: IPC_PROTOCOL_VERSION,
        adapter_id: plan.adapter_id.clone(),
        host_generation: plan.host_generation,
        catalog_revision: plan.catalog_revision,
        config_revision: plan.config_revision,
        request_id: plan.request_id,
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
        result: Ok(Arc::new(IngressBatch::new(batch, None))),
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
    loop {
        let jobs = harness.ports.adapters.take();
        let plans = harness.ports.collectors.take();
        if jobs.is_empty() && plans.is_empty() {
            return harness;
        }
        for job in jobs {
            if let AdapterJob::Read(plan) = job {
                let now = harness.now_ns();
                harness.ingest(batch_reply(&plan, Vec::new(), false, now));
            }
        }
        harness.settle();
        for plan in plans {
            commit(&mut harness, &plan, 1);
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
        config_revision: plan.config_revision,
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

/// Answers the one save that waits as durable; returns what it saved.
fn save(harness: &mut Harness) -> dgxtop_core::config::Config {
    let mut jobs = harness.ports.config.take();
    let Some(ConfigJob::Persist {
        request_id,
        expected_revision,
        candidate,
    }) = jobs.pop()
    else {
        panic!("nothing to save");
    };
    assert_eq!(jobs.len(), 0, "one save at a time");
    harness.control(ControlCompletion::Config {
        request_id,
        result: Ok(PersistReceipt {
            revision: expected_revision + 1,
            sha256: "0".repeat(64),
            path: "/x".into(),
            file_bytes: 1,
        }),
    });
    harness.settle();
    *candidate
}

/// Changes the interval and saves it.
fn apply_interval(harness: &mut Harness, interval_ms: u32) {
    harness.submit(Command::Set(Setting::Interval(interval_ms)));
    harness.settle();
    assert_eq!(save(harness).sampling.interval_ms, interval_ms);
}

// ----- AT22 -----------------------------------------------------------------

#[test]
fn a_late_reply_of_the_old_epoch_is_dropped_after_an_interval_change() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let stale_plan = next_read_of(&mut harness, "memory");
    apply_interval(&mut harness, 2000);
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

/// The sampling configurations the state was told to apply.
fn applied_samplings(harness: &Harness) -> Vec<u32> {
    harness
        .ports
        .state
        .take()
        .into_iter()
        .filter_map(|job| match job {
            StateJob::ApplySampling(sampling) => Some(sampling.interval_ms),
            _ => None,
        })
        .collect()
}

/// The state keeps its own sampling timing (stale windows, the history's
/// finalize grace), so a durable interval change must reach it.
#[test]
fn a_sampling_change_is_sent_to_the_state() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.ports.state.take();
    apply_interval(&mut harness, 2000);
    assert_eq!(applied_samplings(&harness), vec![2000]);
}

/// A busy state queue must not lose the change: the state would keep the old
/// timing for the rest of the run.
#[test]
fn a_sampling_change_refused_by_a_busy_store_is_sent_again() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.ports.state.take();
    harness.ports.state.set_busy(true);
    apply_interval(&mut harness, 2000);
    assert_eq!(applied_samplings(&harness).len(), 0);
    harness.ports.state.set_busy(false);
    harness.ports.clock.advance_ms(1_100);
    harness.settle();
    assert_eq!(applied_samplings(&harness), vec![2000]);
    harness.ports.clock.advance_ms(1_100);
    harness.settle();
    assert!(applied_samplings(&harness).is_empty(), "sent once");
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
    assert_eq!(second.page, 1);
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
        harness.control(ControlCompletion::Config {
            request_id: Uuid::new_v4(),
            result: Err(PersistError::Conflict { current: 1 }),
        });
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

/// Changes asked for one after the other are saved one after the other, and
/// each says what became of it; panels folded away need no words.
#[test]
fn at08_settings_are_saved_in_the_order_they_were_changed() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let disk = dgxtop_core::identity::ModuleId::new("disk").unwrap();
    harness.submit(Command::Set(Setting::Interval(500)));
    harness.submit(Command::Set(Setting::Folded(vec![
        "network".into(),
        "disk".into(),
    ])));
    harness.submit(Command::Set(Setting::Module {
        id: disk,
        shown: false,
    }));
    harness.settle();
    assert_eq!(save(&mut harness).sampling.interval_ms, 500);
    let folded = save(&mut harness);
    assert_eq!(folded.sampling.interval_ms, 500);
    assert_eq!(folded.viewer.folded, ["disk", "network"]);
    assert!(
        !save(&mut harness)
            .viewer
            .enabled_modules
            .contains(&"disk".to_owned())
    );
    assert_eq!(
        harness.told(),
        [
            "sampling interval: configured 500 ms, effective 500 ms",
            "module disk disabled"
        ]
    );
    harness.show(|_| {});
    harness.ports.clock.advance_ms(100);
    harness.settle();
    let projection = harness.session.take_projection().expect("a projection");
    assert_eq!(projection.folded, ["disk", "network"]);
}

#[test]
fn at08_persist_failure_keeps_the_running_configuration() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.submit(Command::Set(Setting::Interval(3000)));
    harness.settle();
    let mut jobs = harness.ports.config.take();
    let Some(ConfigJob::Persist { request_id, .. }) = jobs.pop() else {
        panic!("nothing to save");
    };
    harness.control(ControlCompletion::Config {
        request_id,
        result: Err(PersistError::Io(
            dgxtop_core::errors::InfraError::DiskFull {
                operation: "config.write",
            },
        )),
    });
    harness.settle();
    let results = harness.results();
    assert_eq!(results[0].level, BannerLevel::Error);
    assert!(
        results[0].text.starts_with("interval not changed: "),
        "{results:?}"
    );
    assert_eq!(harness.manager.core().scheduler.epoch(), 1, "no new epoch");
    assert_eq!(
        harness
            .manager
            .core()
            .config
            .effective()
            .sampling
            .interval_ms,
        1000
    );
}

// ----- AT39 -----------------------------------------------------------------

#[test]
fn at39_clean_shutdown_finishes_at_once() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.manager.shutdown_trigger().trigger("test");
    harness.step();
    let summary = harness.manager.summary().expect("finished");
    assert!(!summary.timed_out);
    assert_eq!(summary.unfinished.len(), 0);
    assert_eq!(summary.reason, "test");
    assert!(harness.session.shutdown_requested());
}

#[test]
fn at39_shutdown_waits_at_most_three_seconds_and_reports_unfinished_work() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.submit(Command::Set(Setting::Interval(2000)));
    harness.settle();
    assert_eq!(harness.ports.config.len(), 1);
    harness.manager.shutdown_trigger().trigger("bounded");
    harness.step();
    assert!(harness.manager.summary().is_none(), "waits for the receipt");
    harness.ports.clock.advance_ms(1_000);
    harness.step();
    assert!(harness.manager.summary().is_none());
    harness.ports.clock.advance_ms(2_000);
    harness.step();
    let summary = harness.manager.summary().expect("bounded wait ended");
    assert!(summary.timed_out);
    assert_eq!(summary.unfinished, ["a changed setting may not be saved"]);
    assert!(summary.finished_boot_ns - summary.started_boot_ns <= 3_000 * MS);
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
        adapters: vec![manifest("procfs", 100), manifest("procfs", 100)],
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
    let mut restart = HarnessOptions::default();
    restart.effective.store.max_series = 100;
    let (ports, _) = harness_ports(&restart);
    assert!(Manager::new(harness_setup(&restart), ports).is_err());
}

mod process_history;
mod stops;
