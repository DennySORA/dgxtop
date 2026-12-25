//! Ending a process: one request to the worker, the exit answered with an
//! early read of the process table, and every outcome in words.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use dgxtop_core::action::{ActionRules, Refusal, Signal, StopOutcome, StopReport};
use dgxtop_core::ports::ProcessHistoryInput;
use dgxtop_core::testing::test_process_key;

use super::*;
use crate::test_support::harness_actor;

fn harness() -> Harness {
    ready_harness(&HarnessOptions {
        process_history: true,
        ..HarnessOptions::default()
    })
}

fn kill_command(target: &ProcessKey) -> Command {
    Command::StopProcess {
        target: target.clone(),
        signal: Signal::Sigkill,
    }
}

fn kill(harness: &mut Harness, target: &ProcessKey) {
    harness.submit(kill_command(target));
    harness.settle();
}

fn report(harness: &mut Harness, target: &ProcessKey, outcome: StopOutcome) {
    harness.control(ControlCompletion::Stop(StopReport {
        target: target.clone(),
        signal: Signal::Sigkill,
        outcome,
    }));
    harness.settle();
}

/// The read groups asked for since the last look.
fn reads(harness: &Harness) -> Vec<String> {
    harness
        .ports
        .adapters
        .take()
        .into_iter()
        .filter_map(|job| match job {
            AdapterJob::Read(plan) => Some(group_of(&plan)),
            AdapterJob::Discover(_) => None,
        })
        .collect()
}

/// The worker gets the target, the rules in force and who asks, and the
/// signal it sent is noted for the run's end in the process history.
#[test]
fn a_stop_goes_to_its_worker_with_the_rules_in_force() {
    let mut harness = harness();
    let target = test_process_key(4242);
    harness.ports.process_inputs.take();
    kill(&mut harness, &target);
    let sent = harness.ports.stops.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0].target, sent[0].signal),
        (&target, Signal::Sigkill)
    );
    assert_eq!(
        sent[0].rules,
        ActionRules {
            enabled: true,
            read_only: false,
            allow_force: true
        }
    );
    assert_eq!(sent[0].actor, harness_actor());
    report(&mut harness, &target, StopOutcome::Sent);
    assert_eq!(
        harness.results(),
        [CommandResult {
            about: About::Stop(target.clone()),
            level: BannerLevel::Info,
            text: "pid 4242: signal sent (exit not observed)".into(),
        }]
    );
    assert!(harness.ports.process_inputs.take().iter().any(|input| {
        matches!(input, ProcessHistoryInput::Signal { key, signal: Signal::Sigkill } if *key == target)
    }));
}

/// Once a process is seen exiting, the process table is read again at once,
/// outside its slot, so the process leaves the list without waiting for the
/// next sampling (D-109).
#[test]
fn an_observed_exit_reads_the_process_table_at_once() {
    let mut harness = harness();
    let target = test_process_key(4242);
    kill(&mut harness, &target);
    report(&mut harness, &target, StopOutcome::Sent);
    // Right after the slot's own read of the processes.
    let plan = next_read_of(&mut harness, groups::PROCESS);
    let now = harness.now_ns();
    harness.ingest(batch_reply(&plan, Vec::new(), false, now));
    harness.settle();
    harness.ports.adapters.take();
    harness.results();
    report(&mut harness, &target, StopOutcome::Exited);
    assert_eq!(reads(&harness), vec![groups::PROCESS.to_owned()]);
    assert_eq!(harness.told(), ["pid 4242: exit observed"]);
}

/// What the worker found is said in words, and a process found gone is
/// read out of the table like one that exited.
#[test]
fn every_outcome_is_told_in_words() {
    let mut harness = harness();
    let target = test_process_key(4242);
    for (outcome, level, text, rereads) in [
        (
            StopOutcome::StillRunning,
            BannerLevel::Warning,
            "pid 4242: still running",
            false,
        ),
        (
            StopOutcome::Refused(Refusal::OtherUser),
            BannerLevel::Error,
            "signal not sent to pid 4242: ",
            false,
        ),
        (
            StopOutcome::Refused(Refusal::Exited),
            BannerLevel::Error,
            "signal not sent to pid 4242: ",
            true,
        ),
    ] {
        kill(&mut harness, &target);
        // Past the least time between two early reads.
        harness.ports.clock.advance_ms(250);
        harness.settle();
        for job in harness.ports.adapters.take() {
            if let AdapterJob::Read(plan) = job {
                let now = harness.now_ns();
                harness.ingest(batch_reply(&plan, Vec::new(), false, now));
            }
        }
        harness.settle();
        harness.ports.adapters.take();
        report(&mut harness, &target, outcome.clone());
        let results = harness.results();
        assert_eq!(results.len(), 1, "{results:?}");
        assert_eq!(results[0].level, level, "{outcome:?}");
        assert!(results[0].text.starts_with(text), "{results:?}");
        assert_eq!(
            reads(&harness).contains(&groups::PROCESS.to_owned()),
            rereads,
            "{outcome:?}"
        );
    }
}

/// With every worker busy the user hears that nothing was sent.
#[test]
fn a_stop_no_worker_takes_is_refused() {
    let mut harness = harness();
    harness.ports.stops.set_busy(true);
    kill(&mut harness, &test_process_key(4242));
    assert_eq!(
        harness.told(),
        ["signal not sent to pid 4242: too many processes are being ended"]
    );
}

/// `F9`, `y` and `q` pressed at once: the signal asked for before the quit
/// still goes to its worker.
#[test]
fn a_stop_asked_for_before_the_quit_is_still_sent() {
    let mut harness = harness();
    let target = test_process_key(4242);
    harness.submit(kill_command(&target));
    harness.session.request_shutdown("quit");
    harness.step();
    let sent = harness.ports.stops.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].target, target);
}
