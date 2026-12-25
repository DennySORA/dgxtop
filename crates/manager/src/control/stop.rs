//! Ending a process: the request goes to its worker with the rules in
//! force, and what the worker reports comes back to the user in words.

use dgxtop_core::action::{Refusal, Signal, StopOutcome, StopReport, StopRequest};
use dgxtop_core::commands::About;
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::view::BannerLevel;

use super::ControlCore;

impl ControlCore {
    pub(super) fn stop_process(&self, target: ProcessKey, signal: Signal) {
        let request = StopRequest {
            target: target.clone(),
            signal,
            rules: self.config.effective().actions.rules(),
            actor: self.actor.clone(),
        };
        if self.stops.try_dispatch(request).is_err() {
            let text = format!(
                "signal not sent to pid {}: too many processes are being ended",
                target.pid
            );
            self.tell(About::Stop(target), BannerLevel::Error, text);
        }
    }

    pub(super) fn on_stop(&mut self, report: StopReport) {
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
        let pid = report.target.pid;
        let (level, text) = match report.outcome {
            StopOutcome::Sent => (
                BannerLevel::Info,
                format!("pid {pid}: signal sent (exit not observed)"),
            ),
            StopOutcome::Exited => (BannerLevel::Info, format!("pid {pid}: exit observed")),
            StopOutcome::StillRunning => {
                (BannerLevel::Warning, format!("pid {pid}: still running"))
            }
            StopOutcome::Refused(refusal) => (
                BannerLevel::Error,
                format!("signal not sent to pid {pid}: {refusal}"),
            ),
        };
        self.tell(About::Stop(report.target), level, text);
    }
}
