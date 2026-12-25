//! What was just said: refusals, and what became of a command. Each goes by
//! itself after a while.

use std::collections::VecDeque;
use std::time::Duration;

use dgxtop_core::commands::{About, CommandResult};
use dgxtop_core::view::BannerLevel;

use crate::format::clean;

/// At most this many stand on the screen.
const MOST: usize = 4;

/// One message.
#[derive(Debug, Clone)]
pub(crate) struct Notice {
    /// Which one it is; it keeps this while its words change.
    pub id: u64,
    pub level: BannerLevel,
    pub text: String,
    /// What a command's words are about.
    about: Option<About>,
    until: Duration,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Notices {
    entries: VecDeque<Notice>,
    /// How many there were.
    count: u64,
}

impl Notices {
    /// Says `text`; the same words again only stay longer.
    pub(crate) fn push(&mut self, level: BannerLevel, text: impl Into<String>, now: Duration) {
        self.put(level, text.into(), None, now);
    }

    /// A command's words take the place of what was said about the same
    /// before: `signal sent`, then `exit observed`.
    pub(crate) fn tell(&mut self, result: &CommandResult, now: Duration) {
        let about = Some(result.about.clone());
        self.put(result.level, clean(&result.text), about, now);
    }

    fn put(&mut self, level: BannerLevel, text: String, about: Option<About>, now: Duration) {
        let until = now + stays(level);
        let same =
            |entry: &&mut Notice| entry.about == about && (about.is_some() || entry.text == text);
        if let Some(entry) = self.entries.iter_mut().find(same) {
            (entry.level, entry.text, entry.until) = (level, text, until);
            return;
        }
        if self.entries.len() == MOST {
            self.entries.pop_front();
        }
        self.count += 1;
        self.entries.push_back(Notice {
            id: self.count,
            level,
            text,
            about,
            until,
        });
    }

    /// Lets the old ones go; whether there were any.
    pub(crate) fn expire(&mut self, now: Duration) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.until > now);
        before != self.entries.len()
    }

    /// Lets all go; whether there were any.
    pub(crate) fn clear(&mut self) -> bool {
        !std::mem::take(&mut self.entries).is_empty()
    }

    /// Lets this one go.
    pub(crate) fn dismiss(&mut self, id: u64) {
        self.entries.retain(|entry| entry.id != id);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The oldest first.
    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = &Notice> {
        self.entries.iter()
    }
}

const fn stays(level: BannerLevel) -> Duration {
    match level {
        BannerLevel::Info => Duration::from_secs(5),
        BannerLevel::Warning => Duration::from_secs(8),
        BannerLevel::Error => Duration::from_secs(12),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::test_process_key;

    use super::*;

    const START: Duration = Duration::from_secs(1);

    fn texts(notices: &Notices) -> Vec<&str> {
        notices.iter().map(|notice| notice.text.as_str()).collect()
    }

    #[test]
    fn the_newest_stay_and_every_one_goes_in_time() {
        let mut notices = Notices::default();
        for index in 0..10 {
            notices.push(BannerLevel::Info, format!("n{index}"), START);
        }
        assert_eq!(texts(&notices), ["n6", "n7", "n8", "n9"]);
        notices.push(BannerLevel::Info, "n9", START + Duration::from_secs(3));
        assert!(notices.expire(START + Duration::from_secs(6)));
        assert_eq!(texts(&notices), ["n9"], "said again, it stays longer");
        assert!(notices.clear());
        assert!(!notices.clear() && !notices.expire(START));
    }

    #[test]
    fn a_commands_later_words_take_the_place_of_its_first() {
        let mut notices = Notices::default();
        let told = |pid, level, text: &str| CommandResult {
            about: About::Stop(test_process_key(pid)),
            level,
            text: text.to_owned(),
        };
        notices.tell(&told(1, BannerLevel::Info, "1: signal sent"), START);
        notices.tell(&told(2, BannerLevel::Info, "2: signal sent"), START);
        let first = notices.iter().next().map(|notice| notice.id);
        let later = START + Duration::from_secs(4);
        notices.tell(&told(1, BannerLevel::Warning, "1: still running"), later);
        assert_eq!(texts(&notices), ["1: still running", "2: signal sent"]);
        assert_eq!(notices.iter().next().map(|notice| notice.id), first);
        assert!(notices.expire(START + Duration::from_secs(6)));
        assert_eq!(texts(&notices), ["1: still running"], "a warning stays");
    }
}
