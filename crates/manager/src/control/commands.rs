//! What the user asks for, handed to the part that does it.

use dgxtop_core::commands::{About, Command, CommandResult, Setting};
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::view::BannerLevel;
use uuid::Uuid;

use super::ControlCore;
use crate::config::{ConfigDecision, ConfigRequest, SettingAnswer};
use crate::presentation::ended_runs_kept;
use crate::process_link::Deletion;

impl ControlCore {
    pub(crate) fn on_command(&mut self, command: Command) {
        if !self.is_running() {
            // The screen that asked is closing as well.
            return;
        }
        let now_ns = self.clock.now_boot_ns();
        match command {
            Command::Show(state) => {
                if self.screen.show(state) {
                    self.sync_history(now_ns);
                }
            }
            Command::StopProcess { target, signal } => self.stop_process(target, signal),
            Command::Set(setting) => {
                self.settings_waiting.push_back(setting);
                self.save_next_setting(now_ns);
            }
            Command::DeleteRuns(runs) => self.delete_runs(runs),
            Command::DeleteAllRuns { filter } => {
                // The whole run list of the process actor, not the part a
                // projection carries (D-128).
                let runs = ended_runs_kept(&self.process_history.model(), &filter);
                self.delete_runs(runs);
            }
        }
    }

    pub(super) fn tell(&self, about: About, level: BannerLevel, text: String) {
        self.screen
            .session()
            .tell(CommandResult { about, level, text });
    }

    /// Hands runs of the Process History to the process actor to delete
    /// (D-108); the list loses the ended ones with the actor's next model.
    fn delete_runs(&self, runs: Vec<ProcessKey>) {
        if runs.is_empty() {
            self.tell(
                About::Deletion,
                BannerLevel::Info,
                "no ended run to delete".to_owned(),
            );
            return;
        }
        let count = match runs.len() {
            1 => "1 run".to_owned(),
            count => format!("{count} runs"),
        };
        let (level, text) = match self.process_history.delete(runs) {
            Deletion::Sent => (
                BannerLevel::Info,
                format!("deleted {count} from the Process History"),
            ),
            Deletion::Busy => (
                BannerLevel::Warning,
                "runs not deleted: the process history is busy; try again".to_owned(),
            ),
            Deletion::Off => (
                BannerLevel::Error,
                "runs not deleted: there is no process history".to_owned(),
            ),
        };
        self.tell(About::Deletion, level, text);
    }

    /// Changes the next setting that waits; one is saved at a time.
    pub(super) fn save_next_setting(&mut self, now_ns: u64) {
        while !self.config.has_pending() {
            let Some(setting) = self.settings_waiting.pop_front() else {
                return;
            };
            let expected_revision = self.config.saved().revision;
            let request = match setting.clone() {
                Setting::Interval(interval_ms) => ConfigRequest::SetInterval {
                    interval_ms,
                    expected_revision,
                },
                Setting::Module { id, shown } => ConfigRequest::SetModule {
                    module_id: id,
                    enabled: shown,
                    expected_revision,
                },
                Setting::Folded(panels) => ConfigRequest::Folds { panels },
            };
            let catalog = self.catalog.snapshot();
            let decision = self
                .config
                .submit(Uuid::new_v4(), request, &catalog, now_ns);
            self.setting_saved = Some(setting);
            if let ConfigDecision::Reply(answer) = decision {
                self.tell_setting(&answer);
            }
            self.screen.mark_dirty();
        }
    }

    /// Says what became of the setting being saved. The panels fold on the
    /// screen the moment their key is pressed, so only a failure is news.
    pub(super) fn tell_setting(&mut self, answer: &SettingAnswer) {
        let Some(setting) = self.setting_saved.take() else {
            return;
        };
        let done = answer.code.is_ok();
        let why = &answer.message;
        let text = match setting {
            Setting::Interval(interval_ms) if done => {
                let effective = self.scheduler.effective_fast_interval_ms();
                format!("sampling interval: configured {interval_ms} ms, effective {effective} ms")
            }
            Setting::Interval(_) => format!("interval not changed: {why}"),
            Setting::Module { id, shown } => {
                let action = if shown { "enabled" } else { "disabled" };
                if done {
                    format!("module {id} {action}")
                } else {
                    format!("module {id} not {action}: {why}")
                }
            }
            Setting::Folded(_) if done => return,
            Setting::Folded(_) => format!("folded panels not saved: {why}"),
        };
        let level = if done {
            BannerLevel::Info
        } else {
            BannerLevel::Error
        };
        self.tell(About::Setting, level, text);
    }

    /// Re-derives what the history reads from the view and its columns.
    pub(super) fn sync_history(&mut self, now_ns: u64) {
        let columns = self.screen.viewport().0;
        if self.history.show(self.screen.state(), columns, now_ns) {
            self.screen.mark_dirty();
        }
    }
}
