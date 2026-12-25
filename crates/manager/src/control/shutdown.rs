//! The shutdown (AT39): stop scheduling and collection and tell the screen
//! to stop. Nothing is waited for here: what is not on disk yet belongs to
//! the threads that keep the histories and the settings, which are stopped
//! after this one.

use dgxtop_core::ports::LogLevel;

use super::ControlCore;

impl ControlCore {
    /// Whether the out-of-band flag was raised since the last iteration.
    pub(crate) fn must_shut_down(&self) -> bool {
        self.is_running() && self.shutdown.is_requested()
    }

    pub(crate) fn shut_down(&mut self) {
        self.scheduler.stop();
        self.ingestion.stop();
        self.screen.session().end();
        let line = format!("shutdown started: {}", self.shutdown.reason());
        self.logger.log(LogLevel::Info, "manager.shutdown", &line);
        self.running = false;
    }
}
