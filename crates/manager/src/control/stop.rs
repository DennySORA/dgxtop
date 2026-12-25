//! Ending a process: the request goes to its worker with the rules in
//! force, and what the worker reports comes back to the user in words.

use dgxtop_core::action::{Refusal, Signal, StopOutcome, StopReport, StopRequest};
use dgxtop_core::commands::CommandResult;
use dgxtop_core::errors::ErrorCode;
use dgxtop_core::identity::ProcessKey;
use uuid::Uuid;

use super::ControlCore;

impl ControlCore {
    pub(super) fn stop_process(&mut self, request_id: Uuid, target: ProcessKey, signal: Signal) {
        let request = StopRequest {
            target: target.clone(),
            signal,
            rules: self.config.effective().actions.rules(),
            actor: self.actor.clone(),
        };
        let pid = target.pid;
        if self.stops.try_dispatch(request).is_err() {
            self.finish(CommandResult::rejected(
                request_id,
                ErrorCode::Busy,
                &format!("signal not sent to pid {pid}: too many processes are being ended"),
            ));
            return;
        }
        self.stopping.push((target, request_id));
    }

    pub(super) fn on_stop(&mut self, report: &StopReport) {
        match report.outcome {
            StopOutcome::Sent => self
                .process_history
                .note_signal(&report.target, report.signal),
            // The process table still shows it, or the one before it.
            StopOutcome::Exited
            | StopOutcome::Refused(Refusal::Exited | Refusal::IdentityChanged) => {
                self.reread_processes();
            }
            StopOutcome::StillRunning | StopOutcome::Refused(_) => {}
        }
        let Some(index) = self
            .stopping
            .iter()
            .position(|(target, _)| *target == report.target)
        else {
            return;
        };
        let request_id = self.stopping[index].1;
        let pid = report.target.pid;
        let result = match &report.outcome {
            StopOutcome::Sent => {
                let sent = CommandResult::in_progress(
                    request_id,
                    &format!("pid {pid}: signal sent (exit not observed)"),
                );
                if let Some(session) = self.routes.get(&request_id) {
                    self.deliver(&session.clone(), sent);
                }
                return;
            }
            StopOutcome::Exited => {
                CommandResult::completed(request_id, &format!("pid {pid}: exit observed"))
            }
            StopOutcome::StillRunning => {
                CommandResult::unknown(request_id, &format!("pid {pid}: still running"))
            }
            StopOutcome::Refused(refusal) => CommandResult::rejected(
                request_id,
                ErrorCode::CapabilityDenied,
                &format!("signal not sent to pid {pid}: {refusal}"),
            ),
        };
        self.stopping.remove(index);
        self.finish(result);
    }
}
