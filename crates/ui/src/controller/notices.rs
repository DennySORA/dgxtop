//! Bounded, expiring notices: refusals, and what became of a command.

use std::collections::VecDeque;
use std::time::Duration;

use dgxtop_core::commands::{About, CommandResult};
use dgxtop_core::view::BannerLevel;

use crate::format::clean;
use crate::viewer::Notice;

/// At most this many notices are shown at once.
pub const MAX_NOTICES: usize = 4;

const INFO_TTL: Duration = Duration::from_secs(5);
const WARNING_TTL: Duration = Duration::from_secs(8);
const ERROR_TTL: Duration = Duration::from_secs(12);

#[derive(Debug)]
struct TimedNotice {
    notice: Notice,
    /// What a command's words are about.
    about: Option<About>,
    expires_at: Duration,
}

#[derive(Debug, Default)]
pub struct Notices {
    entries: VecDeque<TimedNotice>,
}

impl Notices {
    /// Adds a notice; an identical text refreshes its expiry instead of
    /// duplicating, and the oldest notice is evicted beyond the bound.
    pub fn push(&mut self, level: BannerLevel, text: impl Into<String>, now: Duration) {
        let notice = Notice {
            level,
            text: text.into(),
        };
        self.put(notice, None, now);
    }

    /// A command's words take the place of what was said about the same
    /// before: `signal sent`, then `exit observed`.
    pub fn tell(&mut self, result: &CommandResult, now: Duration) {
        let notice = Notice {
            level: result.level,
            text: clean(&result.text),
        };
        self.put(notice, Some(result.about.clone()), now);
    }

    fn put(&mut self, notice: Notice, about: Option<About>, now: Duration) {
        let ttl = match notice.level {
            BannerLevel::Info => INFO_TTL,
            BannerLevel::Warning => WARNING_TTL,
            BannerLevel::Error => ERROR_TTL,
        };
        let same = |entry: &&mut TimedNotice| {
            entry.about == about && (about.is_some() || entry.notice == notice)
        };
        let expires_at = now.saturating_add(ttl);
        if let Some(entry) = self.entries.iter_mut().find(same) {
            entry.notice = notice;
            entry.expires_at = expires_at;
            return;
        }
        if self.entries.len() == MAX_NOTICES {
            self.entries.pop_front();
        }
        self.entries.push_back(TimedNotice {
            notice,
            about,
            expires_at,
        });
    }

    /// Drops expired notices; returns whether anything changed.
    pub fn expire(&mut self, now: Duration) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.expires_at > now);
        before != self.entries.len()
    }

    /// Removes everything; returns whether anything was shown.
    pub fn clear(&mut self) -> bool {
        let had = !self.entries.is_empty();
        self.entries.clear();
        had
    }

    pub fn visible(&self) -> Vec<Notice> {
        self.entries
            .iter()
            .map(|entry| entry.notice.clone())
            .collect()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::test_process_key;

    use super::*;

    #[test]
    fn notices_are_bounded_deduplicated_and_expire() {
        let mut notices = Notices::default();
        let start = Duration::from_secs(1);
        for index in 0..10 {
            notices.push(BannerLevel::Info, format!("n{index}"), start);
        }
        assert_eq!(notices.len(), MAX_NOTICES);
        assert_eq!(notices.visible()[0].text, "n6");
        notices.push(BannerLevel::Info, "n9", start + Duration::from_secs(3));
        assert_eq!(notices.len(), MAX_NOTICES);
        assert!(notices.expire(start + Duration::from_secs(6)));
        assert_eq!(notices.visible().len(), 1, "refreshed notice survives");
        notices.push(BannerLevel::Error, "bad", start);
        assert!(notices.clear());
        assert!(notices.is_empty());
        assert!(!notices.expire(start));
    }

    #[test]
    fn a_commands_later_words_take_the_place_of_its_first() {
        let mut notices = Notices::default();
        let told = |pid, level, text: &str| CommandResult {
            about: About::Stop(test_process_key(pid)),
            level,
            text: text.to_owned(),
        };
        let start = Duration::from_secs(1);
        notices.tell(&told(1, BannerLevel::Info, "1: signal sent"), start);
        notices.tell(&told(2, BannerLevel::Info, "2: signal sent"), start);
        let later = start + Duration::from_secs(4);
        notices.tell(&told(1, BannerLevel::Warning, "1: still running"), later);
        let shown: Vec<String> = notices.visible().into_iter().map(|n| n.text).collect();
        assert_eq!(shown, ["1: still running", "2: signal sent"]);
        assert!(notices.expire(start + Duration::from_secs(6)));
        assert_eq!(notices.visible().len(), 1, "a warning stays longer");
    }
}
