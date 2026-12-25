//! The settings of this run.
//!
//! What the user changes counts at once, and the thread that writes the
//! settings' file gets it for the next start. What an option of the command
//! line says counts instead of the file until the user changes it on the
//! screen, and is never saved.

use crossbeam_channel::Sender;
use dgxtop_core::action::Stopping;
use dgxtop_core::commands::Setting;
use dgxtop_core::config::{HeldByCommandLine, Settings};
use dgxtop_core::view::BannerLevel;

/// What a run starts with.
#[derive(Debug, Clone, Default)]
pub struct StartSettings {
    /// What the settings' file says; the defaults without one.
    pub saved: Settings,
    /// What the command line sets for this run.
    pub options: Vec<Setting>,
    /// What is wrong with the file, in words for the user.
    pub trouble: Option<String>,
}

impl StartSettings {
    /// What counts at the start: the options where there are any.
    #[must_use]
    pub fn in_force(&self) -> Settings {
        let mut settings = self.saved.clone();
        for option in &self.options {
            settings.set(option);
        }
        settings
    }
}

/// Something to tell the user, and how loud.
pub(crate) type Told = (BannerLevel, String);

pub(crate) struct RunSettings {
    /// What the next start finds.
    saved: Settings,
    /// What the user sees set, and what counts unless the run was built
    /// without it.
    current: Settings,
    held: HeldByCommandLine,
    trouble: Option<String>,
    /// Takes what the file shall say; `None` in a run that saves nothing.
    writer: Option<Sender<Settings>>,
    /// The threads that keep the histories on disk exist from the start or
    /// not at all, and so does the reader that loads the GPUs' driver.
    built_with: Built,
}

struct Built {
    history_on_disk: bool,
    gpus: bool,
}

impl RunSettings {
    pub(crate) fn new(
        start: StartSettings,
        any_user: bool,
        writer: Option<Sender<Settings>>,
    ) -> Self {
        let current = start.in_force();
        let mut held = HeldByCommandLine {
            any_user,
            ..HeldByCommandLine::default()
        };
        for option in &start.options {
            if let Some(flag) = held.flag(option) {
                *flag = true;
            }
        }
        Self {
            saved: start.saved,
            held,
            trouble: start.trouble,
            writer,
            built_with: Built {
                history_on_disk: current.archive_enabled,
                gpus: current.gpu_enabled,
            },
            current,
        }
    }

    pub(crate) const fn current(&self) -> &Settings {
        &self.current
    }

    pub(crate) const fn held(&self) -> HeldByCommandLine {
        self.held
    }

    pub(crate) fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Whether the GPUs are read now.
    pub(crate) const fn reads_gpus(&self) -> bool {
        self.current.gpu_enabled && self.built_with.gpus
    }

    /// Changes `setting` for this run and the next ones; what the user has
    /// to be told where the change does not do that.
    pub(crate) fn change(&mut self, setting: &Setting) -> Option<Told> {
        self.save(setting);
        // No key lifts what `--read-only` promised, and a replay stays
        // read-only.
        if let Setting::Stopping(stopping) = setting
            && self.held.stopping
        {
            return (*stopping != Stopping::Never).then(|| {
                let text = "still read-only: this run was started that way";
                (BannerLevel::Warning, text.to_owned())
            });
        }
        self.current.set(setting);
        if let Some(flag) = self.held.flag(setting) {
            *flag = false;
        }
        self.at_the_next_start(setting)
    }

    fn save(&mut self, setting: &Setting) {
        let mut next = self.saved.clone();
        next.set(setting);
        if next == self.saved {
            return;
        }
        self.saved = next.clone();
        if let Some(writer) = &self.writer {
            // The writer ends after its last sender, which is this one.
            writer.send(next).unwrap_or_default();
        }
    }

    /// What to say of a setting this run was built without, or with.
    fn at_the_next_start(&self, setting: &Setting) -> Option<Told> {
        let (what, wanted, built) = match setting {
            Setting::ArchiveEnabled(on) => {
                ("history on disk", *on, self.built_with.history_on_disk)
            }
            Setting::GpuEnabled(true) if !self.built_with.gpus => ("GPU monitoring", true, false),
            _ => return None,
        };
        let text = if wanted == built || self.writer.is_none() {
            format!("{what} stays {}", on_or_off(built))
        } else {
            format!("{what}: {} from the next start", on_or_off(wanted))
        };
        Some((BannerLevel::Info, text))
    }

    /// The file was written, or not: why. What to tell the user.
    pub(crate) fn on_saved(&mut self, saved: Result<(), String>) -> Option<Told> {
        self.trouble = saved.err().map(|why| format!("settings not saved: {why}"));
        let trouble = self.trouble.clone()?;
        Some((BannerLevel::Error, trouble))
    }
}

const fn on_or_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::{Receiver, unbounded};
    use dgxtop_core::config::{Motion, Theme};

    use super::*;

    fn run_with(options: &[Setting]) -> (RunSettings, Receiver<Settings>) {
        let (writer, written) = unbounded();
        let start = StartSettings {
            options: options.to_vec(),
            ..StartSettings::default()
        };
        (RunSettings::new(start, false, Some(writer)), written)
    }

    #[test]
    fn a_change_counts_at_once_and_is_saved_once() {
        let (mut run, written) = run_with(&[]);
        assert_eq!(run.change(&Setting::Theme(Theme::Green)), None);
        assert_eq!(run.current().theme, Theme::Green);
        assert_eq!(written.try_recv().unwrap(), *run.current());
        // The same again changes nothing, so nothing is written.
        assert_eq!(run.change(&Setting::Theme(Theme::Green)), None);
        assert!(written.is_empty());
    }

    /// An option counts in this run alone: it is not saved with something
    /// else, and a change on the screen takes its place.
    #[test]
    fn an_option_counts_until_the_user_changes_it_and_is_never_saved() {
        let (mut run, written) = run_with(&[Setting::Interval(250), Setting::Theme(Theme::Amber)]);
        assert_eq!(run.current().interval_ms, 250);
        assert!(run.held().interval_ms && run.held().theme && !run.held().stopping);
        run.change(&Setting::Motion(Motion::Off));
        let saved = written.try_recv().unwrap();
        assert_eq!((saved.interval_ms, saved.theme), (1000, Theme::Dark));
        assert_eq!(saved.motion, Motion::Off);
        run.change(&Setting::Interval(500));
        assert_eq!(run.current().interval_ms, 500);
        assert_eq!(written.try_recv().unwrap().interval_ms, 500);
        assert!(!run.held().interval_ms && run.held().theme);
    }

    /// `--read-only` holds for the whole run; the change is for the next.
    #[test]
    fn a_run_started_read_only_stays_so() {
        let (mut run, written) = run_with(&[Setting::Stopping(Stopping::Never)]);
        for stopping in [Stopping::Never, Stopping::Ask] {
            let told = run.change(&Setting::Stopping(stopping));
            assert_eq!(told.is_some(), stopping == Stopping::Ask, "{told:?}");
            assert_eq!(written.try_recv().unwrap().stopping, stopping);
            assert_eq!(run.current().stopping, Stopping::Never);
            assert!(run.held().stopping);
        }
    }

    #[test]
    fn what_a_run_is_built_with_changes_at_the_next_start() {
        let (mut run, written) = run_with(&[Setting::GpuEnabled(false)]);
        let told = |told: Option<Told>| told.unwrap().1;
        assert_eq!(
            told(run.change(&Setting::ArchiveEnabled(false))),
            "history on disk: off from the next start"
        );
        assert!(!written.try_recv().unwrap().archive_enabled);
        assert_eq!(
            told(run.change(&Setting::ArchiveEnabled(true))),
            "history on disk stays on"
        );
        // Without the reader of the GPUs their readings cannot begin.
        assert!(!run.reads_gpus());
        assert_eq!(
            told(run.change(&Setting::GpuEnabled(true))),
            "GPU monitoring: on from the next start"
        );
        assert!(run.current().gpu_enabled && !run.reads_gpus());

        // With it they stop and go on at any time.
        let (mut run, _written) = run_with(&[]);
        for enabled in [false, true] {
            assert_eq!(run.change(&Setting::GpuEnabled(enabled)), None);
            assert_eq!(run.reads_gpus(), enabled);
        }
    }

    #[test]
    fn a_failed_save_is_told_until_one_succeeds() {
        let (mut run, _written) = run_with(&[]);
        let failed = run.on_saved(Err("no space left on device".to_owned()));
        let trouble = "settings not saved: no space left on device";
        assert_eq!(failed, Some((BannerLevel::Error, trouble.to_owned())));
        assert_eq!(run.trouble(), Some(trouble));
        assert_eq!(run.on_saved(Ok(())), None);
        assert_eq!(run.trouble(), None);
    }

    /// A replay saves nothing, so nothing waits for the next start.
    #[test]
    fn a_replay_changes_only_itself() {
        let mut replay = RunSettings::new(StartSettings::default(), false, None);
        assert_eq!(replay.change(&Setting::NetworkRows(5)), None);
        assert_eq!(replay.current().network_max_visible, 5);
        assert_eq!(
            replay.change(&Setting::ArchiveEnabled(false)),
            Some((BannerLevel::Info, "history on disk stays on".to_owned()))
        );
    }
}
