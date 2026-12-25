//! What the user asks for, handed to the part that does it.

use dgxtop_core::commands::{About, Command, CommandResult, Setting};
use dgxtop_core::identity::ProcessKey;
use dgxtop_core::view::BannerLevel;

use super::ControlCore;
use crate::presentation::ended_runs_kept;

impl ControlCore {
    pub(crate) fn on_command(&mut self, command: Command) {
        match command {
            Command::Show(state) => {
                self.screen.show(state);
            }
            Command::StopProcess { target, signal } => self.stop_process(target, signal),
            Command::Set(setting) => self.change_setting(&setting),
            Command::DeleteRuns(runs) => self.delete_runs(&runs),
            Command::DeleteAllRuns { filter } => {
                // Every run, not only the ones a projection carries (D-128).
                let runs = ended_runs_kept(&self.process_history.latest(), &filter);
                self.delete_runs(&runs);
            }
        }
    }

    pub(super) fn tell(&self, about: About, level: BannerLevel, text: String) {
        self.screen
            .session()
            .tell(CommandResult { about, level, text });
    }

    /// Deletes the ended ones among `runs` from the Process History (D-108).
    fn delete_runs(&self, runs: &[ProcessKey]) {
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
        self.process_history.delete(runs);
        self.tell(
            About::Deletion,
            BannerLevel::Info,
            format!("deleted {count} from the Process History"),
        );
    }

    fn change_setting(&mut self, setting: &Setting) {
        let read = self.what_is_read();
        let told = self.settings.change(setting);
        if self.what_is_read() != read {
            self.read_as_set();
        }
        if let Some((level, text)) = told {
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
}
