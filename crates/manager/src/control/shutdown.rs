//! Bounded shutdown (AT39): stop scheduling and collection, tell frontends
//! to stop, wait at most 3 s (boot clock and real time) for the
//! configuration and the process history, answer every accepted command
//! once and report what is unfinished.

use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use dgxtop_core::commands::CommandResult;
use dgxtop_core::errors::{ErrorCode, ErrorDetail};
use dgxtop_core::ports::LogLevel;
use uuid::Uuid;

use super::{ControlCore, Draining, Phase, SHUTDOWN_WAIT_NS};
use crate::session::QueuedCommand;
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
        self.sessions.mark_shutdown_requested_all();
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
    pub(crate) fn progress_shutdown(
        &mut self,
        commands: &Receiver<QueuedCommand>,
    ) -> Option<ShutdownSummary> {
        let Phase::Draining(draining) = &self.phase else {
            return None;
        };
        let timed_out = self.clock.now_boot_ns() >= draining.deadline_ns
            || Instant::now() >= draining.real_deadline;
        let settled = !self.config.has_pending() && self.process_history.settled();
        if !settled && !timed_out {
            return None;
        }
        Some(self.finish_shutdown(commands, !settled))
    }

    fn finish_shutdown(
        &mut self,
        commands: &Receiver<QueuedCommand>,
        timed_out: bool,
    ) -> ShutdownSummary {
        let now_ns = self.clock.now_boot_ns();
        let (reason, started_ns) = match &self.phase {
            Phase::Draining(draining) => (draining.reason.clone(), draining.started_ns),
            _ => (self.shutdown.reason(), now_ns),
        };
        let mut unfinished = Vec::new();
        let config_pending = self.config.pending_request();
        if let Some(request_id) = config_pending {
            unfinished.push(format!(
                "config persist {request_id}: no receipt; on-disk state unknown"
            ));
        }
        // No command can enter the queue after this point.
        self.inbox.close();
        while let Ok(queued) = commands.try_recv() {
            self.reject_for_shutdown(&queued.envelope);
        }
        let pending: Vec<Uuid> = self.routes.keys().copied().collect();
        for request_id in pending {
            let result = if config_pending == Some(request_id) {
                let detail = ErrorDetail::new(
                    ErrorCode::PersistFailed,
                    "shutdown before the persist receipt (commit_uncertain); on-disk state unknown",
                )
                .uncertain();
                CommandResult::from_error(request_id, &detail)
            } else {
                CommandResult::rejected(
                    request_id,
                    ErrorCode::Unavailable,
                    "dgxtop is shutting down",
                )
            };
            self.finish(result);
        }
        self.sessions.mark_shutdown_requested_all();
        self.phase = Phase::Finished;
        if !unfinished.is_empty() {
            self.logger.log(
                LogLevel::Warn,
                "manager.shutdown",
                &format!("shutdown left work unfinished: {}", unfinished.join("; ")),
            );
        }
        ShutdownSummary {
            reason,
            started_boot_ns: started_ns,
            finished_boot_ns: now_ns,
            timed_out,
            unfinished,
        }
    }
}
