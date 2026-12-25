//! The Manager and the process history (D-79): what it records, reads and
//! deletes.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use dgxtop_core::process_history::{EndCause, RunBucket, RunDetails, RunEnd, RunInfo};
use dgxtop_core::process_model::{ProcessHistoryModel, RunRow};
use dgxtop_core::testing::{HistoryCall, gpu_process, process_table, test_process_key};
use dgxtop_core::tiers::BarSize;

use super::*;

/// Every commit hands over the snapshot's table with how often it is read;
/// after a new one the processes it follows are probed.
#[test]
fn a_new_table_is_recorded_and_its_processes_probed() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let plans = jobs_of_every_collector(&mut harness);
    harness.ports.snapshots.update(|snapshot| {
        let rows = vec![gpu_process(9, "train", &[("gpu:GPU-aaaa", Some(1 << 30))])];
        snapshot.process_table = Arc::new(process_table(5, 7_000, rows));
    });
    harness.ports.process_history.take_asked();
    harness.ports.process_probe.take();
    for (revision, plan) in (2..).zip(&plans) {
        commit(&mut harness, plan, revision);
    }
    let recorded = harness.ports.process_history.take_asked();
    let period = harness.manager.core().process_period_ms;
    assert!(period > 0);
    assert_eq!(recorded, vec![HistoryCall::Record(5, period); plans.len()]);
    assert_eq!(harness.ports.process_probe.take().len(), 1);
}

/// The run the History view opened is read with each frame, at its bar size
/// and plot width.
#[test]
fn the_opened_run_is_read_at_its_size() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let opened = test_process_key(9);
    harness.ports.process_history.take_asked();
    harness.show(|state| {
        state.view = ViewKind::History;
        state.selected_process = Some(opened.clone());
    });
    harness.ports.clock.advance_ms(100);
    harness.settle();
    let asked = harness.ports.process_history.take_asked();
    let [HistoryCall::Run(request)] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!((&request.key, request.bar), (&opened, BarSize::Auto));
    assert!(request.columns > 0);
}

/// A deletion of runs (D-108) goes to the history as it came.
#[test]
fn a_deletion_of_runs_goes_to_the_history() {
    let mut harness = ready_harness(&HarnessOptions::default());
    harness.ports.process_history.take_asked();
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
    assert_eq!(
        harness.ports.process_history.take_asked(),
        vec![HistoryCall::Delete(runs)]
    );
}

/// Every ended run the filter keeps goes (D-128), found in the whole list;
/// with none there is nothing to delete.
#[test]
fn a_deletion_of_every_run_finds_the_ended_ones_itself() {
    let mut harness = ready_harness(&HarnessOptions::default());
    let run = |pid, name: &str, ended: bool| {
        Arc::new(RunRow {
            info: RunInfo {
                key: test_process_key(pid),
                name: name.to_owned(),
                command: String::new(),
                cwd: String::new(),
                uid: None,
                gpus: Vec::new(),
                details: RunDetails::default(),
                started_utc_ns: 0,
                last_seen_utc_ns: 1,
                end: ended.then_some(RunEnd {
                    utc_ns: 1,
                    cause: EndCause::Exit(0),
                }),
            },
            whole: RunBucket::new(0),
        })
    };
    harness.ports.process_history.publish(ProcessHistoryModel {
        runs: vec![
            run(1, "train", true),
            run(2, "train", false),
            run(3, "serve", true),
        ],
        ..ProcessHistoryModel::default()
    });
    harness.ports.process_history.take_asked();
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
    assert_eq!(
        harness.ports.process_history.take_asked(),
        vec![HistoryCall::Delete(vec![test_process_key(1)])]
    );
}
