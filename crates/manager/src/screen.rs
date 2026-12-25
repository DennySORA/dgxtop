//! What the screen shows and when its next projection is due.

use dgxtop_core::commands::{MAX_FILTER_BYTES, ViewKind};
use dgxtop_core::text::sanitize_display;
use dgxtop_core::view::SessionState;

use crate::pacing::{FrameDemand, FramePacing};
use crate::session::Session;

pub(crate) struct Screen {
    session: Session,
    state: SessionState,
    demand: FrameDemand,
    /// The viewport the last frame was built for.
    viewport: (u16, u16),
}

impl Screen {
    pub(crate) fn new(session: Session) -> Self {
        Self {
            viewport: session.viewport(),
            session,
            state: SessionState::default(),
            demand: FrameDemand::first_frame(),
        }
    }

    pub(crate) const fn session(&self) -> &Session {
        &self.session
    }

    pub(crate) const fn state(&self) -> &SessionState {
        &self.state
    }

    pub(crate) const fn viewport(&self) -> (u16, u16) {
        self.viewport
    }

    pub(crate) fn shows(&self, view: ViewKind) -> bool {
        self.state.view == view
    }

    /// Shows what the user asked for; whether it is anything new.
    pub(crate) fn show(&mut self, asked: SessionState) -> bool {
        let state = SessionState {
            filter: sanitize_display(&asked.filter, MAX_FILTER_BYTES),
            overview_bar: asked.overview_bar.for_overview(),
            ..asked
        };
        let changed = self.state != state;
        if changed {
            self.state = state;
            self.mark_dirty();
        }
        changed
    }

    /// Asks for a prompt frame: what shows now answers the user.
    pub(crate) const fn mark_dirty(&mut self) {
        self.demand.on_input();
    }

    /// New data (a commit): a frame at the viewer's frame rate, shared by
    /// the commits of one cycle.
    pub(crate) fn mark_data_changed(&mut self, now_ns: u64) {
        self.demand.on_data(now_ns);
    }

    /// Takes over the terminal's size; whether it changed.
    pub(crate) fn follow_viewport(&mut self) -> bool {
        let viewport = self.session.viewport();
        let changed = viewport != self.viewport;
        if changed {
            self.viewport = viewport;
            self.mark_dirty();
        }
        changed
    }

    /// When the next frame is due.
    pub(crate) fn next_frame_ns(&self, pacing: &FramePacing) -> u64 {
        self.demand.due_ns(pacing)
    }

    pub(crate) const fn on_frame(&mut self, now_ns: u64) {
        self.demand.on_frame(now_ns);
    }

    /// A skipped frame still counts against the rate limit (no retry storm).
    pub(crate) const fn on_skipped(&mut self, now_ns: u64) {
        self.demand.on_skipped(now_ns);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::clock::NANOS_PER_MILLI;
    use dgxtop_core::ports::SessionPort;
    use dgxtop_core::tiers::BarSize;

    use super::*;
    use crate::pacing::{AGE_REFRESH_NS, SETTLE_NS};
    use crate::session::SessionHandle;
    use crate::shutdown::ShutdownSignal;

    const MS: u64 = NANOS_PER_MILLI;
    const PACING: FramePacing = FramePacing {
        input_interval_ns: 50 * MS,
        data_interval_ns: 250 * MS,
        cycle_settling: false,
    };

    fn screen() -> (Screen, SessionHandle) {
        let (wake, _woken) = crossbeam_channel::bounded(1);
        let shutdown = Arc::new(ShutdownSignal::new(wake));
        let (session, handle, _commands) = Session::open(shutdown);
        (Screen::new(session), handle)
    }

    /// What the user asks for shows at once, cleaned of what a terminal
    /// would act on; asking again for the same asks for no frame.
    #[test]
    fn what_was_asked_for_shows_and_the_same_again_is_nothing_new() {
        let (mut screen, _handle) = screen();
        screen.on_frame(0);
        let asked = SessionState {
            view: ViewKind::History,
            filter: "Comfy\u{1b}[31m".to_owned(),
            overview_bar: BarSize::Auto,
            process_bar: BarSize::EighteenHours,
            ..SessionState::default()
        };
        assert!(screen.show(asked.clone()));
        assert!(screen.shows(ViewKind::History));
        let state = screen.state();
        assert_eq!(state.filter, "Comfy");
        assert_eq!(state.overview_bar, BarSize::OneMinute, "never auto");
        assert_eq!(state.process_bar, BarSize::EighteenHours);
        assert_eq!(screen.next_frame_ns(&PACING), 50 * MS);
        screen.on_frame(60 * MS);
        assert!(!screen.show(asked));
        assert_eq!(
            screen.next_frame_ns(&PACING),
            60 * MS + AGE_REFRESH_NS + SETTLE_NS
        );
    }

    #[test]
    fn a_resize_asks_for_a_frame_once() {
        let (mut screen, handle) = screen();
        screen.on_frame(0);
        assert!(!screen.follow_viewport());
        handle.set_viewport(120, 40);
        assert!(screen.follow_viewport());
        assert_eq!(screen.viewport(), (120, 40));
        assert_eq!(screen.next_frame_ns(&PACING), 50 * MS);
        assert!(!screen.follow_viewport());
    }

    /// Commits ask for a frame at the data pace; the frame answers them.
    #[test]
    fn data_is_paced_and_answered_by_the_frame() {
        let (mut screen, _handle) = screen();
        screen.mark_data_changed(0);
        screen.on_frame(0);
        screen.mark_data_changed(100 * MS);
        screen.mark_data_changed(110 * MS);
        assert_eq!(screen.next_frame_ns(&PACING), 250 * MS);
        screen.on_frame(250 * MS);
        let age = 250 * MS + AGE_REFRESH_NS + SETTLE_NS;
        assert_eq!(screen.next_frame_ns(&PACING), age);
    }
}
