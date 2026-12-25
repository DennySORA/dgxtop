//! The Manager and the history's process actor (D-79): what it hands the
//! actor, and what it waits for.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use dgxtop_core::ports::ProcessHistoryInput;
use dgxtop_core::process_history::{EndCause, RunBucket, RunEnd};
use dgxtop_core::process_model::{ProcessHistoryModel, RunRequest, RunRow, WriteProgress};
use dgxtop_core::testing::{gpu_process, process_table, test_process_key};
use dgxtop_core::tiers::BarSize;

use super::*;

fn harness() -> Harness {
    ready_harness(&HarnessOptions {
        process_history: true,
        ..HarnessOptions::default()
    })
}

/// Every commit hands over the snapshot's table: the first goes to the
/// actor with what its sample takes, the commits after it only tick.
#[test]
fn a_committed_table_goes_to_the_process_actor_once() {
    let mut harness = harness();
    let plans = jobs_of_every_collector(&mut harness);
    harness.ports.snapshots.update(|snapshot| {
        snapshot.process_table = Arc::new(process_table(
            5,
            7_000,
            vec![gpu_process(9, "train", &[("gpu:GPU-aaaa", Some(1 << 30))])],
        ));
    });
    harness.ports.process_inputs.take();
    for (revision, plan) in (2..).zip(&plans) {
        commit(&mut harness, plan, revision);
    }
    let inputs = harness.ports.process_inputs.take();
    let tables: Vec<_> = inputs
        .iter()
        .filter_map(|input| match input {
            ProcessHistoryInput::Table(sample) => Some(sample),
            _ => None,
        })
        .collect();
    assert_eq!(tables.len(), 1, "{inputs:?}");
    assert_eq!(tables[0].table().cycle_id, 5);
    assert_eq!(tables[0].table().rows.len(), 1);
    assert!(tables[0].process_period_ms > 0);
    // Handed over as committed, with the catalog of the moment (D-99).
    let committed = dgxtop_core::ports::SnapshotReader::latest(harness.ports.snapshots.as_ref());
    assert!(Arc::ptr_eq(
        &tables[0].snapshot.process_table,
        &committed.process_table
    ));
    assert_eq!(
        *tables[0].catalog,
        *harness.manager.core().catalog.snapshot()
    );
    let ticks = inputs
        .iter()
        .filter(|input| matches!(input, ProcessHistoryInput::Tick))
        .count();
    assert!(ticks >= plans.len() - 1, "{inputs:?}");
}

/// The run the History view opened is asked of the actor with the next
/// frame, at its bar size and plot width.
#[test]
fn the_opened_run_is_asked_of_the_process_actor() {
    let mut harness = harness();
    let opened = test_process_key(9);
    harness.show(|state| {
        state.view = ViewKind::History;
        state.selected_process = Some(opened.clone());
    });
    harness.ports.clock.advance_ms(100);
    harness.settle();
    let shown: Vec<RunRequest> = harness
        .ports
        .process_inputs
        .take()
        .into_iter()
        .filter_map(|input| match input {
            ProcessHistoryInput::Show(request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((&shown[0].key, shown[0].bar), (&opened, BarSize::Auto));
    assert!(shown[0].columns > 0);
}

/// The shutdown sends the flush and waits until the actor says it was
/// handled and its writes answered.
#[test]
fn the_shutdown_waits_for_the_process_history_flush() {
    let mut harness = harness();
    harness.manager.shutdown_trigger().trigger("test");
    harness.step();
    assert!(
        harness
            .ports
            .process_inputs
            .take()
            .iter()
            .any(|input| matches!(input, ProcessHistoryInput::Flush))
    );
    assert!(harness.manager.summary().is_none(), "the flush is pending");
    harness.ports.process_history.publish(ProcessHistoryModel {
        revision: 1,
        writes: WriteProgress {
            flushes: 1,
            pending: 0,
        },
        ..ProcessHistoryModel::default()
    });
    harness.step();
    let summary = harness.manager.summary().expect("finished");
    assert!(!summary.timed_out);
}

/// A deletion of runs (D-108) is handed to the process actor as it came;
/// a busy actor and a Manager without a process history refuse it, and
/// nothing is deleted.
#[test]
fn a_deletion_of_runs_is_handed_to_the_process_actor() {
    let mut harness = harness();
    harness.ports.process_inputs.take();
    let runs = vec![test_process_key(9), test_process_key(10)];
    harness.submit(Command::DeleteRuns(runs.clone()));
    harness.settle();
    assert_eq!(
        harness.results(),
        [CommandResult {
            about: About::Deletion,
            level: BannerLevel::Info,
            text: "deleted 2 runs from the Process History".into(),
        }]
    );
    let deleted: Vec<Vec<ProcessKey>> = harness
        .ports
        .process_inputs
        .take()
        .into_iter()
        .filter_map(|input| match input {
            ProcessHistoryInput::Delete(keys) => Some(keys),
            _ => None,
        })
        .collect();
    assert_eq!(deleted, vec![runs]);
    harness.ports.process_inputs.set_busy(true);
    let without = ready_harness(&HarnessOptions::default());
    for mut refusing in [harness, without] {
        refusing.submit(Command::DeleteRuns(vec![test_process_key(9)]));
        refusing.settle();
        let results = refusing.results();
        assert_ne!(results[0].level, BannerLevel::Info, "{results:?}");
        assert!(results[0].text.starts_with("runs not deleted: "));
    }
}

/// Every ended run the filter keeps goes (D-128), found in the whole list
/// the process actor published; with none there is nothing to hand over.
#[test]
fn a_deletion_of_every_run_finds_the_ended_ones_itself() {
    let mut harness = harness();
    let run = |pid, name: &str, ended: bool| RunRow {
        key: test_process_key(pid),
        name: name.to_owned(),
        started_utc_ns: 0,
        runtime_ns: 1,
        live: !ended,
        end: ended.then_some(RunEnd {
            utc_ns: 1,
            cause: EndCause::Exit(0),
        }),
        gpus: Vec::new(),
        whole: RunBucket::new(0),
    };
    harness.ports.process_history.publish(ProcessHistoryModel {
        revision: 1,
        runs: vec![
            run(1, "train", true),
            run(2, "train", false),
            run(3, "serve", true),
        ],
        ..ProcessHistoryModel::default()
    });
    for (filter, text) in [
        ("train", "deleted 1 run from the Process History"),
        ("nothing", "no ended run to delete"),
    ] {
        harness.submit(Command::DeleteAllRuns {
            filter: filter.into(),
        });
        harness.settle();
        assert_eq!(harness.told(), [text]);
    }
    let deleted: Vec<Vec<ProcessKey>> = harness
        .ports
        .process_inputs
        .take()
        .into_iter()
        .filter_map(|input| match input {
            ProcessHistoryInput::Delete(keys) => Some(keys),
            _ => None,
        })
        .collect();
    assert_eq!(deleted, vec![vec![test_process_key(1)]]);
}
