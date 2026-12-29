//! What the user asks for, handed to the part that does it, and what became
//! of it, told in words.

use dgxtop_core::action::{Refusal, Signal, StopOutcome, StopReport, StopRequest};
use dgxtop_core::commands::{About, Command, CommandResult, Setting};
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::ports::ControlCompletion;
use dgxtop_core::view::Severity;

use crate::manager::Manager;
use crate::presentation::ended_runs;

impl Manager {
    pub(crate) fn on_command(&mut self, command: Command) {
        match command {
            Command::Show(asked) => {
                self.session.show(asked);
                let shown = self.session.state().view;
                self.telemetry.show(shown);
            }
            Command::StopProcess { target, signal } => self.stop_process(target, signal),
            Command::Set(setting) => self.change_setting(&setting),
            Command::DeleteRuns(runs) => self.delete_runs(&runs),
            Command::DeleteAllRuns { filter } => {
                let runs = ended_runs(&self.history.runs(), &filter);
                self.delete_runs(&runs);
            }
            Command::Export => self.export(),
        }
        self.outdate_frame();
    }

    pub(crate) fn on_completion(&mut self, completion: ControlCompletion) {
        match completion {
            ControlCompletion::SettingsSaved(saved) => {
                if let Some((severity, text)) = self.settings.on_saved(saved) {
                    self.tell(About::Setting, severity, text);
                }
                self.outdate_frame();
            }
            ControlCompletion::Stop(report) => self.on_stop(report),
            ControlCompletion::HistoryRead => self.outdate_frame(),
            ControlCompletion::Events(events) => self.take_events(events),
            ControlCompletion::Power(trace) => self.take_power(trace),
            ControlCompletion::Exported(written) => self.on_exported(written),
        }
    }

    /// Has the package about the machine's errors written (D-184). One that
    /// is being written already is enough.
    fn export(&self) {
        let Some(export) = &self.export else {
            self.on_exported(Err("a recording has no errors of its own".to_owned()));
            return;
        };
        export.try_send(()).unwrap_or_default();
    }

    fn on_exported(&self, written: Result<String, String>) {
        let (file, severity, text) = match written {
            Ok(file) => {
                let text = format!("report written: {file}");
                (Some(file), Severity::Info, text)
            }
            Err(why) => (None, Severity::Error, format!("no report: {why}")),
        };
        self.tell(About::Export(file), severity, text);
    }

    pub(crate) fn tell(&self, about: About, severity: Severity, text: String) {
        self.session.tell(CommandResult {
            about,
            severity,
            text,
        });
    }

    fn change_setting(&mut self, setting: &Setting) {
        let told = self.settings.change(setting);
        let interval_ms = self.settings.current().interval_ms;
        self.telemetry
            .read_every(interval_ms, self.settings.current().gpu_enabled);
        if let Some((severity, text)) = told {
            self.tell(About::Setting, severity, text);
        }
    }

    /// Deletes `runs` from the Process History (D-108).
    fn delete_runs(&self, runs: &[ProcessKey]) {
        let text = match runs.len() {
            0 => "no ended run to delete".to_owned(),
            1 => "deleted 1 run from the Process History".to_owned(),
            count => format!("deleted {count} runs from the Process History"),
        };
        self.history.delete(runs);
        self.tell(About::Deletion, Severity::Info, text);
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
            self.tell(About::Stop(target), Severity::Error, text);
        }
    }

    fn on_stop(&self, report: StopReport) {
        let StopReport {
            target,
            signal,
            outcome,
        } = report;
        match outcome {
            StopOutcome::Sent => self.history.note_signal(&target, signal),
            // The process table still shows it, or the one before it.
            StopOutcome::Exited
            | StopOutcome::Refused(Refusal::Exited | Refusal::IdentityChanged) => {
                self.telemetry.look_at_processes();
            }
            StopOutcome::StillRunning | StopOutcome::Refused(_) => {}
        }
        let pid = target.pid;
        let (severity, text) = match outcome {
            StopOutcome::Sent => (
                Severity::Info,
                format!("pid {pid}: signal sent (exit not observed)"),
            ),
            StopOutcome::Exited => (Severity::Info, format!("pid {pid}: exit observed")),
            StopOutcome::StillRunning => (Severity::Warning, format!("pid {pid}: still running")),
            StopOutcome::Refused(refusal) => (
                Severity::Error,
                format!("signal not sent to pid {pid}: {refusal}"),
            ),
        };
        self.tell(About::Stop(target), severity, text);
    }
}
