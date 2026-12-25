//! What the user asks for, handed to the part that does it.

use dgxtop_core::commands::{About, Command, CommandResult, Setting};
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::view::BannerLevel;

use super::ControlCore;
use crate::presentation::ended_runs_kept;
use crate::process_link::Deletion;
use crate::settings::Told;

impl ControlCore {
    pub(crate) fn on_command(&mut self, command: Command) {
        if !self.is_running() {
            // The screen that asked is closing as well.
            return;
        }
        match command {
            Command::Show(state) => {
                self.screen.show(state);
            }
            Command::StopProcess { target, signal } => self.stop_process(target, signal),
            Command::Set(setting) => self.change_setting(&setting),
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

    fn change_setting(&mut self, setting: &Setting) {
        let read = self.what_is_read();
        let told = self.settings.change(setting);
        if self.what_is_read() != read {
            self.read_as_set();
        }
        if let Some((level, text)) = told.or_else(|| self.changed(setting)) {
            self.tell(About::Setting, level, text);
        }
        self.screen.mark_dirty();
    }

    /// How often everything is read, and whether the GPUs are.
    const fn what_is_read(&self) -> (u32, bool) {
        (
            self.settings.current().interval_ms,
            self.settings.reads_gpus(),
        )
    }

    fn read_as_set(&mut self) {
        let (interval_ms, gpus) = self.what_is_read();
        let now_ns = self.clock.now_boot_ns();
        self.scheduler.reconfigure(interval_ms, gpus, now_ns);
        self.ingestion.set_interval(interval_ms);
        self.refresh_policy();
    }

    /// Says what a key without a visible effect of its own did.
    fn changed(&self, setting: &Setting) -> Option<Told> {
        let text = match setting {
            Setting::Interval(_) => format!(
                "sampling interval: configured {} ms, effective {} ms",
                self.settings.current().interval_ms,
                self.scheduler.effective_fast_interval_ms()
            ),
            Setting::Module { id, shown } => {
                format!(
                    "module {id} {}",
                    if *shown { "enabled" } else { "disabled" }
                )
            }
            _ => return None,
        };
        Some((BannerLevel::Info, text))
    }
}
