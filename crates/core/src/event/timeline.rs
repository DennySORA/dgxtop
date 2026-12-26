//! Time shared by the recorder, playback and incident exports.
//! All bounds are inclusive UTC milliseconds, including across a restart.

use std::fmt::Debug;
use std::sync::Arc;

use serde::Serialize;

use super::figures::Record;
use super::{EventKind, Logged};

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 24 * HOUR_MS;
pub const INCIDENT_MS: i64 = 6 * HOUR_MS;
/// A quiet machine normally reports every ten seconds.
pub const GAP_MS: i64 = 15_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Window {
    pub from_ms: i64,
    pub to_ms: i64,
}

impl Window {
    /// Keep all occurrences in a grouped report. A sudden stop runs until
    /// the machine returns, so even a long outage leaves room for recovery.
    #[must_use]
    pub fn of(logged: &Logged) -> Option<Self> {
        let event = &logged.event;
        (logged.kind != EventKind::Restart).then(|| Self {
            from_ms: event.at_ms.saturating_sub(INCIDENT_MS),
            to_ms: event.last_ms.max(event.at_ms).saturating_add(INCIDENT_MS),
        })
    }

    /// In an hour or less show each sample. Wider views use fixed UTC
    /// buckets, so a live chart can reuse its completed minutes.
    #[must_use]
    pub const fn bucket_ms(self) -> i64 {
        let span = self.to_ms.saturating_sub(self.from_ms);
        if span <= HOUR_MS {
            1
        } else {
            (span - 1) / 1_440 + 1
        }
    }
}

/// The logical size of the database and recent sample payload per day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub file_bytes: u64,
    pub day_bytes: Option<u64>,
}

/// What the selected interval actually contains. Counts refer to raw
/// samples, even when the chart combines several of them into one bar.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Playback {
    pub window: Window,
    pub record: Option<Record>,
    pub count: usize,
    pub gaps: usize,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    pub full_ms: Option<i64>,
    pub trouble: Option<String>,
    pub usage: Option<Usage>,
}

/// The UI polls while the reader works, without holding up new samples.
pub trait Timeline: Send + Sync + Debug {
    fn now_ms(&self) -> i64;
    /// Returns `None` while a new window is loading.
    fn read(&self, window: Window) -> Option<Arc<Playback>>;
}
