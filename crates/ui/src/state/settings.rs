//! The settings as this screen shows them. The Manager keeps them; a change
//! made here shows with the next frame, and the Manager's readings follow.

use std::ops::Deref;
use std::time::Duration;

use dgxtop_core::commands::Setting;
use dgxtop_core::config::Settings;

/// For this long after a change, readings that know nothing of it are taken
/// to be older than it.
const ON_ITS_WAY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default)]
pub(crate) struct ShownSettings {
    settings: Settings,
    /// When a change left that no readings show yet.
    changed_at: Option<Duration>,
}

impl ShownSettings {
    pub(crate) fn change(&mut self, setting: &Setting, now: Duration) {
        self.settings.set(setting);
        self.changed_at = Some(now);
    }

    /// Takes over what the Manager has, as readings say that came at `now`.
    pub(crate) fn follow(&mut self, kept: &Settings, now: Duration) {
        let waits = self
            .changed_at
            .is_some_and(|at| now.saturating_sub(at) < ON_ITS_WAY);
        if self.settings == *kept {
            self.changed_at = None;
        } else if !waits {
            self.settings.clone_from(kept);
            self.changed_at = None;
        }
    }

    /// The Manager had something to say to a change: the next readings tell
    /// what became of it.
    pub(crate) const fn answered(&mut self) {
        self.changed_at = None;
    }
}

impl Deref for ShownSettings {
    type Target = Settings;

    fn deref(&self) -> &Settings {
        &self.settings
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::action::Stopping;
    use dgxtop_core::config::Theme;

    use super::*;

    const fn ms(at: u64) -> Duration {
        Duration::from_millis(at)
    }

    #[test]
    fn a_change_stays_while_older_readings_still_come() {
        let mut kept = Settings::default();
        let mut shown = ShownSettings::default();
        for (theme, at) in [(Theme::Cyan, 100), (Theme::Green, 200)] {
            shown.change(&Setting::Theme(theme), ms(at));
        }
        shown.follow(&kept, ms(220));
        assert_eq!(shown.theme, Theme::Green, "older than both");
        kept.theme = Theme::Cyan;
        shown.follow(&kept, ms(240));
        assert_eq!(shown.theme, Theme::Green, "older than the second");
        kept.theme = Theme::Green;
        shown.follow(&kept, ms(260));
        // From here on what the Manager has counts again.
        kept.theme = Theme::Amber;
        shown.follow(&kept, ms(280));
        assert_eq!(shown.theme, Theme::Amber);
    }

    #[test]
    fn a_change_the_manager_does_not_make_goes_again() {
        let kept = Settings {
            stopping: Stopping::Never,
            ..Settings::default()
        };
        let mut shown = ShownSettings::default();
        shown.follow(&kept, ms(0));
        shown.change(&Setting::Stopping(Stopping::Ask), ms(100));
        shown.follow(&kept, ms(150));
        assert_eq!(shown.stopping, Stopping::Ask);
        shown.answered();
        shown.follow(&kept, ms(160));
        assert_eq!(shown.stopping, Stopping::Never, "it said so");
        shown.change(&Setting::Stopping(Stopping::Ask), ms(200));
        shown.follow(&kept, ms(2200));
        assert_eq!(shown.stopping, Stopping::Never, "it was lost");
    }
}
