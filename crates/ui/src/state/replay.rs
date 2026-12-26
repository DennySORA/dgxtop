//! A time selection in the recorder. The window stays put while looking
//! closer. A reset goes back to the incident, or follows the last day again.

use std::sync::Arc;
use std::time::Duration;

use dgxtop_core::event::Logged;
use dgxtop_core::event::timeline::{
    DAY_MS, GAP_MS, HOUR_MS, INCIDENT_MS, Playback, Timeline, Window,
};

use super::SystemState;

const REFRESH_MS: i64 = 10_000;
const MINUTE: i64 = 60_000;
const INSPECT_MS: i64 = 10 * MINUTE;
const SPANS: [i64; 7] = [
    30_000,
    2 * MINUTE,
    INSPECT_MS,
    HOUR_MS,
    INCIDENT_MS,
    2 * INCIDENT_MS,
    DAY_MS,
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct Incident {
    pub number: i64,
    pub at_ms: i64,
    pub kind: &'static str,
    pub window: Window,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Replay {
    pub back: SystemState,
    pub back_page: usize,
    pub incident: Option<Incident>,
    pub loaded: Option<Arc<Playback>>,
    inspection: Option<Window>,
    pub unavailable: bool,
    pub now_ms: i64,
    pub due: Duration,
    // A slow read must have time to finish, even as the day moves on.
    waiting: Option<Window>,
    fixed: Option<Window>,
    pointer: Option<i64>,
}

impl Replay {
    pub(crate) fn start(&mut self, logged: Option<&Logged>, back: SystemState, back_page: usize) {
        let incident = logged.and_then(|it| {
            Some(Incident {
                number: it.number,
                at_ms: it.event.at_ms,
                kind: it.kind.title(),
                window: Window::of(it)?,
            })
        });
        *self = Self {
            back,
            back_page,
            incident,
            ..Self::default()
        };
    }

    fn bounds(&self) -> Window {
        self.incident.map_or_else(
            || {
                let to_ms = self.now_ms.div_euclid(REFRESH_MS) * REFRESH_MS;
                Window {
                    from_ms: to_ms.saturating_sub(DAY_MS),
                    to_ms,
                }
            },
            |it| it.window,
        )
    }

    pub(crate) fn window(&self) -> Window {
        self.inspection
            .or(self.fixed)
            .unwrap_or_else(|| self.bounds())
    }

    /// Only the visible timeline asks for a read. While a refresh is in
    /// flight, keep the last chart on its own axis.
    pub(crate) fn poll(&mut self, reader: &dyn Timeline, now: Duration) -> bool {
        self.now_ms = reader.now_ms();
        let window = self.waiting.unwrap_or_else(|| self.window());
        let Some(playback) = reader.read(window).filter(|it| it.window == window) else {
            self.waiting = Some(window);
            self.due = now + Duration::from_millis(40);
            return false;
        };
        self.waiting = None;
        self.due = if self.fixed.is_none() && self.incident.is_none() && !self.inspecting()
            || window.to_ms >= self.now_ms.saturating_sub(REFRESH_MS)
            || playback.trouble.is_some()
        {
            now + Duration::from_secs(10)
        } else {
            Duration::MAX
        };
        self.loaded = Some(playback);
        true
    }

    pub(crate) fn cursor(&self) -> i64 {
        self.pointer
            .or_else(|| self.incident.map(|it| it.at_ms))
            .or_else(|| self.loaded.as_ref()?.last_ms)
            .unwrap_or_else(|| self.window().to_ms)
    }

    /// Actual reading under the cursor, never a value across a hole.
    pub(crate) fn selected(&self) -> Option<usize> {
        let playback = self.loaded.as_ref()?;
        let rows = &playback.record.as_ref()?.rows;
        let cursor = self.cursor();
        let next = rows.partition_point(|(at, _)| *at < cursor);
        let nearest = [next.saturating_sub(1), next]
            .into_iter()
            .filter_map(|i| Some((rows.get(i)?.0.abs_diff(cursor), i)))
            .min()?;
        (nearest.0 <= (GAP_MS + playback.window.bucket_ms()).unsigned_abs()).then_some(nearest.1)
    }

    pub(crate) fn reset(&mut self) {
        self.fixed = None;
        self.pointer = None;
        self.inspection = None;
        self.reload();
    }

    fn reload(&mut self) {
        self.waiting = None;
        self.loaded = None;
        self.due = Duration::ZERO;
    }

    /// A zoom stays within the archive. A very short archive still opens as
    /// a whole, even when somebody asks to see more than it holds.
    fn position(&mut self, center: i64, span: i64, cursor: i64) {
        let bounds = self.bounds();
        let span = span.min(width(bounds));
        let from_ms = center
            .saturating_sub(span / 2)
            .clamp(bounds.from_ms, bounds.to_ms - span);
        let to_ms = from_ms + span;
        self.fixed = Some(Window { from_ms, to_ms });
        self.pointer = Some(cursor.clamp(from_ms, to_ms));
        self.reload();
    }

    /// A new recorder may hold only minutes in the day. Show those at
    /// full width, keeping any holes between them in place.
    pub(crate) fn fit(&mut self) {
        let Some(loaded) = self.loaded.as_ref() else {
            return;
        };
        let (Some(first), Some(last)) = (loaded.first_ms, loaded.last_ms) else {
            return;
        };
        let span = last.saturating_sub(first);
        let cursor = self.cursor();
        let cursor = if (first..=last).contains(&cursor) {
            cursor
        } else {
            last
        };
        self.position(first + span / 2, span.max(SPANS[0]), cursor);
    }

    pub(crate) fn pan(&mut self, forward: bool) {
        let window = self.window();
        let span = width(window);
        let step = span / 2;
        let next = window.from_ms + step + if forward { step } else { -step };
        self.position(next, span, next);
    }

    pub(crate) fn zoom(&mut self, closer: bool, at_ms: i64) {
        let span = width(self.window());
        let next = if closer {
            SPANS
                .iter()
                .rev()
                .copied()
                .find(|s| *s < span)
                .unwrap_or(span)
        } else {
            SPANS
                .into_iter()
                .find(|s| *s > span)
                .unwrap_or_else(|| width(self.bounds()))
        };
        self.inspection = None;
        self.position(at_ms, next, at_ms);
    }

    pub(crate) const fn inspecting(&self) -> bool {
        self.inspection.is_some()
    }

    pub(crate) fn inspect(&mut self) {
        if self.inspection.take().is_none() {
            let to_ms = self.cursor();
            // Never show a full sample from after the selected time.
            let from_ms = to_ms
                .saturating_sub(INSPECT_MS)
                .max(self.bounds().from_ms.min(to_ms));
            self.inspection = Some(Window { from_ms, to_ms });
        }
        self.reload();
    }

    pub(crate) fn step(&mut self, forward: bool) {
        let Some(playback) = self.loaded.as_ref() else {
            return;
        };
        let Some(record) = playback.record.as_ref() else {
            return;
        };
        let cursor = self.cursor();
        let next = if forward {
            Some(record.rows.partition_point(|(at, _)| *at <= cursor))
        } else {
            record
                .rows
                .partition_point(|(at, _)| *at < cursor)
                .checked_sub(1)
        };
        if let Some((at, _)) = next.and_then(|next| record.rows.get(next)) {
            self.fixed = Some(playback.window);
            self.pointer = Some(*at);
        }
    }
}

fn width(window: Window) -> i64 {
    window.to_ms.saturating_sub(window.from_ms).max(1)
}
