//! The loop of the terminal's main thread.
//!
//! It sleeps until a key, the Manager's wake or the next due frame. A key
//! goes to the controller, which never waits for anything; what changed is
//! drawn once on the stage, and the stage composes the frames until
//! everything stands still again. While the terminal does not read, no frame
//! is made and keys keep working.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::Event;
use dgxtop_core::ports::{SessionPort, TerminalTransport};
use dgxtop_core::view::ViewModel;
use ratatui::layout::Rect;

use super::clock::LoopClock;
use super::error::TuiError;
use super::input::InputSource;
use super::output::Output;
use super::pace::Pace;
use super::screen::Screen;
use super::setup;
use crate::controller::{Controller, ControllerContext};
use crate::motion::next_due;
use crate::stage::{Need, Stage};
use crate::viewer::{self, HitMap, RenderInput, Viewer};
use crate::widgets::key_name;

/// The longest sleep: the Manager's wake ends it earlier.
const LONGEST_SLEEP: Duration = Duration::from_secs(60);
/// Between two looks at a terminal that takes no more bytes.
const BLOCKED_SLEEP: Duration = Duration::from_millis(5);
/// How long the terminal is waited for at the end.
const EXIT_WAIT: Duration = Duration::from_millis(250);
/// Events and results handled before the screen is looked at again.
const EVENTS_PER_STEP: usize = 64;
const RESULTS_PER_STEP: usize = 64;
/// Readings older than two intervals, and at least this, say how old they
/// are.
const FRESH: Duration = Duration::from_secs(2);
/// The longest the first view waits for its readings.
const OPENING: Duration = Duration::from_millis(1400);
/// How long after the last key or click somebody is taken to watch.
const ATTENTION: Duration = Duration::from_secs(150);

/// Why the loop ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiExitReason {
    /// `q` or `Ctrl-C`.
    UserQuit,
    /// The Manager stopped.
    ManagerShutdown,
    /// The terminal takes no more output.
    OutputClosed(String),
    /// The terminal hung up.
    InputClosed,
    /// Reading the terminal failed.
    InputFailed(String),
}

/// How a run of the interface ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiExit {
    pub reason: TuiExitReason,
    /// Whether the terminal took everything that restores it.
    pub restored: bool,
}

/// Everything a drawing depends on: as long as it stays the same, so does
/// the drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Drawing {
    revision: Option<u64>,
    viewport: (u16, u16),
    ui_version: u64,
    /// The second, while something on the screen counts them.
    second: Option<u64>,
}

/// Builds the controller's context from single fields, so the controller
/// itself can be borrowed beside it.
macro_rules! context {
    ($tui:ident, $now:expr) => {
        ControllerContext {
            model: $tui.model.as_deref(),
            hit_map: &$tui.hit_map,
            frame_revision: $tui.hit_map.frame_revision(),
            now: $now,
            projection_received_at: $tui.model.is_some().then_some($tui.received_at),
        }
    };
}

pub(super) struct TuiLoop {
    session: Box<dyn SessionPort>,
    input: Box<dyn InputSource>,
    clock: Box<dyn LoopClock>,
    output: Output,
    screen: Screen,
    stage: Stage,
    viewer: Viewer,
    controller: Controller,
    pace: Pace,
    model: Option<Arc<ViewModel>>,
    received_at: Duration,
    /// Until the first view opens: when it does at the latest.
    opens_at: Option<Duration>,
    hit_map: HitMap,
    viewport: (u16, u16),
    /// Whether the terminal has the focus, and when it last heard from the
    /// owner.
    focused: bool,
    touched_at: Duration,
    /// What the stage shows.
    drawn: Option<Drawing>,
    /// When the last frame left, and when the next is due.
    shown_at: Duration,
    due: Option<Duration>,
    sleep: Duration,
}

impl TuiLoop {
    pub(super) fn new(
        session: Box<dyn SessionPort>,
        transport: Box<dyn TerminalTransport>,
        input: Box<dyn InputSource>,
        clock: Box<dyn LoopClock>,
        pace: Pace,
        viewport: (u16, u16),
    ) -> Self {
        session.set_viewport(viewport.0, viewport.1);
        Self {
            session,
            input,
            clock,
            output: Output::new(transport),
            screen: Screen::new(),
            stage: Stage::new(true),
            viewer: Viewer::builtin(),
            controller: Controller::new(),
            pace,
            model: None,
            received_at: Duration::ZERO,
            opens_at: Some(Duration::MAX),
            hit_map: HitMap::default(),
            viewport,
            focused: true,
            touched_at: Duration::ZERO,
            drawn: None,
            shown_at: Duration::ZERO,
            due: None,
            sleep: Duration::ZERO,
        }
    }

    /// Runs until the owner quits, the Manager stops or the terminal is
    /// gone, and gives the terminal back.
    ///
    /// # Errors
    ///
    /// Returns a `TuiError` when reading the terminal fails.
    pub(super) fn run(&mut self) -> Result<TuiExit, TuiError> {
        self.output.bytes_mut().extend(setup::enter_sequence());
        loop {
            match self.step() {
                Ok(None) => {}
                Ok(Some(reason)) => return Ok(self.finish(reason)),
                Err(error) => {
                    self.session.request_shutdown("terminal input failed");
                    self.finish(TuiExitReason::InputFailed(error.to_string()));
                    return Err(error);
                }
            }
        }
    }

    /// One turn of the loop; `Some` ends it.
    fn step(&mut self) -> Result<Option<TuiExitReason>, TuiError> {
        match self.handle_input() {
            Ok(()) => {}
            Err(TuiError::InputClosed) => {
                self.session.request_shutdown("terminal hung up");
                return Ok(Some(TuiExitReason::InputClosed));
            }
            Err(error) => return Err(error),
        }
        let now = self.clock.now();
        self.controller
            .finish_input_batch(&context!(self, now), &*self.session);
        if self.controller.quit_requested() {
            self.session.request_shutdown("user");
            return Ok(Some(TuiExitReason::UserQuit));
        }
        for result in self.session.drain_results(RESULTS_PER_STEP) {
            self.controller
                .on_result(&result, &context!(self, now), &*self.session);
        }
        if self.session.shutdown_requested() {
            return Ok(Some(TuiExitReason::ManagerShutdown));
        }
        self.controller.tick(now);
        if let Err(error) = self.show(now) {
            self.session.request_shutdown("terminal output closed");
            return Ok(Some(TuiExitReason::OutputClosed(error.to_string())));
        }
        self.sleep = self.sleep_from(self.clock.now());
        Ok(None)
    }

    fn handle_input(&mut self) -> Result<(), TuiError> {
        let mut event = self.input.poll_event(self.sleep)?;
        for _ in 0..EVENTS_PER_STEP {
            let Some(current) = event.take() else { break };
            self.handle(&current);
            if self.controller.quit_requested() {
                break;
            }
            // What is already there is taken without waiting.
            event = self.input.poll_event(Duration::ZERO)?;
        }
        Ok(())
    }

    fn handle(&mut self, event: &Event) {
        let now = self.clock.now();
        self.touched_at = now;
        match event {
            Event::Resize(columns, rows) => {
                self.session.set_viewport(*columns, *rows);
                self.viewport = (*columns, *rows);
            }
            Event::FocusGained => {
                self.focused = true;
                // Another program may have written here in the meantime.
                self.screen.forget();
            }
            Event::FocusLost => self.focused = false,
            _ => {
                if let Event::Key(key) = event
                    && let Some(name) = key_name(key)
                {
                    self.stage.press(name, now);
                }
                self.controller
                    .handle_event(event, &context!(self, now), &*self.session);
            }
        }
    }

    /// Brings the terminal up to `now`: what is left of the last frame
    /// first, then the next one if it is due.
    fn show(&mut self, now: Duration) -> io::Result<()> {
        if !self.output.flush()? {
            return Ok(());
        }
        if let Some(model) = self.session.take_projection() {
            self.model = Some(model);
            self.received_at = now;
            self.stage.beat(now);
            if let Some(model) = self.model.as_deref() {
                self.controller.on_projection(model, &context!(self, now));
            }
        }
        self.open(now);
        if self.next_frame(now).is_none_or(|due| due > now) {
            return Ok(());
        }
        let drawing = self.drawing(now);
        if self.drawn != Some(drawing) {
            self.draw(now);
            self.drawn = Some(drawing);
        }
        // A copied command line goes out with the frame.
        if let Some(text) = self.controller.take_clipboard() {
            self.output
                .bytes_mut()
                .extend(crate::clipboard::osc52(&text));
        }
        let since = now.saturating_sub(self.touched_at);
        self.stage.set_watched(self.focused && since < ATTENTION);
        let (frame, need) = self.stage.frame(now);
        self.screen.update(frame, self.output.bytes_mut());
        self.due = self.next_after(need, now);
        self.shown_at = now;
        self.output.flush()?;
        Ok(())
    }

    /// Opens the first view once its readings are there, so nothing on it is
    /// still to come, or when they are late.
    fn open(&mut self, now: Duration) {
        let (Some(latest), Some(model)) = (self.opens_at, self.model.as_deref()) else {
            return;
        };
        let latest = latest.min(now + OPENING);
        self.opens_at = (latest > now && !viewer::is_read(model)).then_some(latest);
    }

    /// The readings the screen shows.
    fn shown(&self) -> Option<&ViewModel> {
        self.model.as_deref().filter(|_| self.opens_at.is_none())
    }

    fn draw(&mut self, now: Duration) {
        let ui = self.controller.ui_state(now);
        let model = self.model.clone().filter(|_| self.opens_at.is_none());
        let input = RenderInput {
            model: model.as_deref(),
            ui: &ui,
            projection_age_ms: u64::try_from(self.age(now).as_millis()).unwrap_or(u64::MAX),
        };
        let area = Rect::new(0, 0, self.viewport.0, self.viewport.1);
        let viewer = &self.viewer;
        self.hit_map = self
            .stage
            .draw(area, now, |canvas| viewer.render(canvas, &input));
    }

    /// When the frame after this one is due.
    fn next_after(&self, need: Need, now: Duration) -> Option<Duration> {
        self.pace
            .gap(need)
            .map(|gap| next_due(self.due.unwrap_or(now), now, gap))
    }

    /// When the next frame is due: at once for something new, but never
    /// faster than the screen moves.
    fn next_frame(&self, now: Duration) -> Option<Duration> {
        if self.drawn == Some(self.drawing(now)) {
            return self.due;
        }
        let soonest = if self.drawn.is_some() {
            self.pace
                .gap(Need::Answer)
                .map_or(now, |gap| self.shown_at + gap)
        } else {
            now
        };
        Some(self.due.map_or(soonest, |due| due.min(soonest)))
    }

    fn drawing(&self, now: Duration) -> Drawing {
        Drawing {
            revision: self.shown().map(|model| model.frame_revision),
            viewport: self.viewport,
            ui_version: self.controller.version(),
            second: (self.controller.is_timed() || self.age(now) >= self.fresh_for())
                .then_some(now.as_secs()),
        }
    }

    /// How old the readings on the screen are.
    const fn age(&self, now: Duration) -> Duration {
        if self.model.is_some() {
            now.saturating_sub(self.received_at)
        } else {
            Duration::ZERO
        }
    }

    /// How old readings get before their age counts on the screen.
    fn fresh_for(&self) -> Duration {
        self.model.as_ref().map_or(LONGEST_SLEEP, |model| {
            FRESH.max(Duration::from_millis(
                u64::from(model.header.effective_interval_ms) * 2,
            ))
        })
    }

    /// How long nothing will be to do.
    fn sleep_from(&self, now: Duration) -> Duration {
        if self.output.is_pending() {
            return BLOCKED_SLEEP;
        }
        let next_second = Duration::from_secs(now.as_secs() + 1);
        let tick = if self.controller.is_timed() || self.age(now) >= self.fresh_for() {
            next_second
        } else if self.model.is_some() {
            self.received_at + self.fresh_for()
        } else {
            now + LONGEST_SLEEP
        };
        let tick = self.opens_at.map_or(tick, |latest| latest.min(tick));
        let wake_at = self.next_frame(now).map_or(tick, |due| due.min(tick));
        wake_at.saturating_sub(now).min(LONGEST_SLEEP)
    }

    /// Gives the terminal back, within a bounded time.
    fn finish(&mut self, reason: TuiExitReason) -> TuiExit {
        // Nobody sees what is sent to a terminal that is gone.
        let gone = matches!(
            reason,
            TuiExitReason::OutputClosed(_) | TuiExitReason::InputClosed
        );
        let restored = !gone && {
            self.output.bytes_mut().extend(setup::restore_sequence());
            let deadline = self.clock.now() + EXIT_WAIT;
            self.output.drain(deadline, &*self.clock).unwrap_or(false)
        };
        self.output.restore();
        TuiExit { reason, restored }
    }
}

impl Drop for TuiLoop {
    fn drop(&mut self) {
        self.output.restore();
    }
}

#[cfg(test)]
mod tests;
