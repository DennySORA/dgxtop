//! Bounded shutdown (AT39): stop scheduling and collection, tell the screen
//! to stop and wait at most 3 s (boot clock and real time) for the
//! configuration and the process history; the summary names what is
//! unfinished.

use std::time::{Duration, Instant};

use dgxtop_core::ports::LogLevel;

use super::{ControlCore, Draining, Phase, SHUTDOWN_WAIT_NS};
use crate::shutdown::ShutdownSummary;

impl ControlCore {
    /// Whether the out-of-band flag was raised since the last iteration.
    pub(crate) fn must_begin_shutdown(&self) -> bool {
        self.is_running() && self.shutdown.is_requested()
    }

    pub(crate) fn begin_shutdown(&mut self) {
        let now_ns = self.clock.now_boot_ns();
        let reason = self.shutdown.reason();
        // The process actor's store worker writes these while the shutdown
        // drains.
        self.process_history.flush();
        self.scheduler.stop();
        self.ingestion.stop();
        self.history.cancel_all();
        self.screen.session().end();
        self.logger.log(
            LogLevel::Info,
            "manager.shutdown",
            &format!("shutdown started: {reason}"),
        );
        self.phase = Phase::Draining(Draining {
            reason,
            started_ns: now_ns,
            deadline_ns: now_ns.saturating_add(SHUTDOWN_WAIT_NS),
            real_deadline: Instant::now() + Duration::from_nanos(SHUTDOWN_WAIT_NS),
        });
    }

    /// Returns the summary once nothing is worth waiting for or the bounded
    /// wait is over.
    pub(crate) fn progress_shutdown(&mut self) -> Option<ShutdownSummary> {
        let Phase::Draining(draining) = &self.phase else {
            return None;
        };
        let now_ns = self.clock.now_boot_ns();
        let timed_out = now_ns >= draining.deadline_ns || Instant::now() >= draining.real_deadline;
        let saving = self.config.has_pending() || !self.settings_waiting.is_empty();
        let settled = !saving && self.process_history.settled();
        if !settled && !timed_out {
            return None;
        }
        let mut unfinished = Vec::new();
        if saving {
            unfinished.push("a changed setting may not be saved".to_owned());
            self.logger.log(
                LogLevel::Warn,
                "manager.shutdown",
                &format!("shutdown left work unfinished: {}", unfinished.join("; ")),
            );
        }
        let summary = ShutdownSummary {
            reason: draining.reason.clone(),
            started_boot_ns: draining.started_ns,
            finished_boot_ns: now_ns,
            timed_out: !settled,
            unfinished,
        };
        self.phase = Phase::Finished;
        Some(summary)
    }
}
