//! The thread that writes the settings' file.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use dgxtop_core::config::Settings;
use dgxtop_core::ports::{ControlCompletion, LogLevel};
use dgxtop_store::settings::SettingsFile;

use super::StartError;
use super::assemble::Wiring;
use super::workers::Workers;

/// Least time between two writes: a key held down changes a setting thirty
/// times a second.
const PAUSE: Duration = Duration::from_secs(1);

impl Wiring {
    /// Writes to `file` what comes through the sender it returns, until that
    /// is dropped, and tells `results` how each write went.
    pub(super) fn save_settings(
        &self,
        mut file: SettingsFile,
        results: Sender<ControlCompletion>,
        workers: &mut Workers,
    ) -> Result<Sender<Settings>, StartError> {
        let (to_save, changes) = unbounded();
        let logger = Arc::clone(&self.logger);
        workers.looping("settings", move |_stop| {
            write_changes(&changes, PAUSE, |settings| {
                let saved = file
                    .save(settings)
                    .map_err(|error| format!("{}: {error}", file.path().display()));
                if let Err(why) = &saved {
                    logger.log(LogLevel::Error, "settings", &format!("not saved: {why}"));
                }
                // After the quit nobody is left to tell.
                results
                    .send(ControlCompletion::SettingsSaved(saved))
                    .unwrap_or_default();
            });
        })?;
        Ok(to_save)
    }
}

/// Saves what changed, once each `pause` at most: the latest of what came
/// meanwhile. The last change is saved without a wait once nobody can send
/// another.
fn write_changes(changes: &Receiver<Settings>, pause: Duration, mut save: impl FnMut(&Settings)) {
    let mut next_write = Instant::now();
    while let Ok(mut latest) = changes.recv() {
        while let Ok(later) = changes.recv_deadline(next_write) {
            latest = later;
        }
        save(&latest);
        next_write = Instant::now() + pause;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A writer on a thread of its own: where changes go, and the intervals
    /// it saved.
    fn writer(pause: Duration) -> (Sender<Settings>, Receiver<u32>) {
        let (changes, to_save) = unbounded();
        let (report, saved) = unbounded();
        std::thread::spawn(move || {
            write_changes(&to_save, pause, |settings| {
                report.send(settings.interval_ms).unwrap();
            });
        });
        (changes, saved)
    }

    fn change(changes: &Sender<Settings>, interval_ms: u32) {
        let settings = Settings {
            interval_ms,
            ..Settings::default()
        };
        changes.send(settings).unwrap();
    }

    #[test]
    fn the_latest_of_many_changes_is_saved_after_the_pause() {
        let (changes, saved) = writer(Duration::from_millis(150));
        change(&changes, 500);
        assert_eq!(saved.recv(), Ok(500));
        let first = Instant::now();
        for interval_ms in [600, 700, 800] {
            change(&changes, interval_ms);
        }
        assert_eq!(saved.recv(), Ok(800));
        assert!(first.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn a_change_right_before_the_quit_is_saved_at_once() {
        let (changes, saved) = writer(Duration::from_secs(60));
        change(&changes, 500);
        assert_eq!(saved.recv(), Ok(500));
        change(&changes, 600);
        change(&changes, 700);
        drop(changes);
        assert_eq!(saved.recv_timeout(Duration::from_secs(5)), Ok(700));
        assert!(saved.recv().is_err(), "the writer ends with it");
    }
}
