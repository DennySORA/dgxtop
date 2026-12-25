//! What the user asks for, handed to the part that does it, and what became
//! of it, told in words.

use dgxtop_core::action::{Refusal, Signal, StopOutcome, StopReport, StopRequest};
use dgxtop_core::commands::{About, Command, CommandResult, Setting, ViewKind};
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::ports::ControlCompletion;
use dgxtop_core::view::BannerLevel;

use crate::manager::Manager;
use crate::presentation::ended_runs;

impl Manager {
    pub(crate) fn on_command(&mut self, command: Command) {
        match command {
            Command::Show(asked) => {
                self.session.show(asked);
                let shown = self.session.state().view;
                self.telemetry
                    .show_gpu_details(shown == ViewKind::GpuDetail);
            }
            Command::StopProcess { target, signal } => self.stop_process(target, signal),
            Command::Set(setting) => self.change_setting(&setting),
            Command::DeleteRuns(runs) => self.delete_runs(&runs),
            Command::DeleteAllRuns { filter } => {
                let runs = ended_runs(&self.processes.latest(), &filter);
                self.delete_runs(&runs);
            }
        }
        self.outdate_frame();
    }

    pub(crate) fn on_completion(&mut self, completion: ControlCompletion) {
        match completion {
            ControlCompletion::SettingsSaved(saved) => {
                if let Some((level, text)) = self.settings.on_saved(saved) {
                    self.tell(About::Setting, level, text);
                }
                self.outdate_frame();
            }
            ControlCompletion::Stop(report) => self.on_stop(report),
        }
    }

    pub(crate) fn tell(&self, about: About, level: BannerLevel, text: String) {
        self.session.tell(CommandResult { about, level, text });
    }

    fn change_setting(&mut self, setting: &Setting) {
        let told = self.settings.change(setting);
        let interval_ms = self.settings.current().interval_ms;
        self.telemetry
            .read_every(interval_ms, self.settings.current().gpu_enabled);
        if let Some((level, text)) = told {
            self.tell(About::Setting, level, text);
        }
    }

    /// Deletes `runs` from the Process History (D-108).
    fn delete_runs(&self, runs: &[ProcessKey]) {
        let text = match runs.len() {
            0 => "no ended run to delete".to_owned(),
            1 => "deleted 1 run from the Process History".to_owned(),
            count => format!("deleted {count} runs from the Process History"),
        };
        self.processes.delete(runs);
        self.tell(About::Deletion, BannerLevel::Info, text);
    }

    /// Hands the request to its worker, with the rule in force now.
    fn stop_process(&self, target: ProcessKey, signal: Signal) {
        let request = StopRequest {
            target: target.clone(),
            signal,
            stopping: self.settings.current().stopping,
            actor: self.actor.clone(),
        };
        if self.stops.try_send(request).is_err() {
            let pid = target.pid;
            let text = format!("signal not sent to pid {pid}: too many processes are being ended");
            self.tell(About::Stop(target), BannerLevel::Error, text);
        }
    }

    fn on_stop(&self, report: StopReport) {
        let StopReport {
            target,
            signal,
            outcome,
        } = report;
        match outcome {
            StopOutcome::Sent => self.processes.note_signal(&target, signal),
            // The process table still shows it, or the one before it.
            StopOutcome::Exited
            | StopOutcome::Refused(Refusal::Exited | Refusal::IdentityChanged) => {
                self.telemetry.look_at_processes();
            }
            StopOutcome::StillRunning | StopOutcome::Refused(_) => {}
        }
        let pid = target.pid;
        let (level, text) = match outcome {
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
        self.tell(About::Stop(target), level, text);
    }
}
