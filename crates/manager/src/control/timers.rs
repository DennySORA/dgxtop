//! Due timers of one control iteration: config deadlines, scheduling,
//! collector jobs, history refreshes, overload sampling, state maintenance
//! and the next frame.

use dgxtop_core::canonical::GapRecord;
use dgxtop_core::clock::ms_to_ns;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::ports::LogLevel;
use dgxtop_core::view::ViewModel;

use super::{ControlCore, MAINTAIN_NS, QueueLevels};
use crate::ingestion::PumpContext;
use crate::overload::{OVERLOAD_SAMPLE_MS, OverloadSignals};
use crate::presentation::{
    PresentationContext, SettingsInputs, build_view_model_measured, history_charts, run_request,
};
use crate::projection::PublishOutcome;
use crate::scheduler::{DispatchContext, RequestKind, TickReport};

impl ControlCore {
    pub(crate) fn run_timers(&mut self, levels: QueueLevels) {
        let now_ns = self.clock.now_boot_ns();
        if let Some(result) = self.config.expire(now_ns) {
            self.tell_setting(&result);
            self.screen.mark_dirty();
        }
        if !self.is_running() {
            return;
        }
        self.tick_scheduler(now_ns);
        let gaps = self.ingestion.expire_jobs(now_ns);
        for gap in gaps {
            self.record_gap(gap);
        }
        self.pump_collectors(now_ns);
        self.tick_history(now_ns);
        // The process actor published what the screen may show.
        if self.process_history.take_changed() {
            self.followed.take_live_runs(&self.process_history.model());
            self.scheduler.ask_about(self.followed.pids());
            self.screen.mark_data_changed(now_ns);
        }
        self.sample_overload(now_ns, levels);
        self.periodic(now_ns);
        if self.screen.follow_viewport() {
            self.sync_history(now_ns);
        }
        if now_ns >= self.screen.next_frame_ns(&self.frame_pacing()) {
            self.publish_frame(now_ns);
        }
    }

    /// Dispatches one coalesced job to every idle collector with inputs.
    pub(super) fn pump_collectors(&mut self, now_ns: u64) {
        if !self.is_running() {
            return;
        }
        let context = PumpContext {
            awaited: self
                .scheduler
                .awaited_reads()
                .map(|(adapter, group)| (adapter.clone(), group.to_owned()))
                .collect(),
            epoch: self.scheduler.epoch(),
            config_revision: self.config.effective().revision,
            catalog: self.catalog.snapshot(),
            policy: self.policy.snapshot(),
        };
        let report = self.ingestion.pump(now_ns, &context);
        for gap in report.gaps {
            self.record_gap(gap);
        }
    }

    fn tick_scheduler(&mut self, now_ns: u64) {
        self.scheduler
            .show_gpu_details(self.screen.shows(ViewKind::GpuDetail), now_ns);
        let context = DispatchContext {
            catalog_revision: self.catalog.revision(),
            defer_metadata: self.overload.defer_metadata(),
        };
        let report = self.scheduler.tick(now_ns, context);
        self.handle_tick_report(report, now_ns);
    }

    fn handle_tick_report(&mut self, report: TickReport, now_ns: u64) {
        for expired in report.expired {
            match expired.kind {
                RequestKind::Read { .. } => {
                    let records = self
                        .ingestion
                        .pages()
                        .abandon(&expired.adapter_id)
                        .map_or(0, |cycle| cycle.records);
                    let span =
                        ms_to_ns(u64::from(self.config.effective().sampling.read_deadline_ms));
                    self.record_gap(GapRecord {
                        key: None,
                        adapter_id: Some(expired.adapter_id),
                        start_boot_ns: expired.deadline_ns.saturating_sub(span),
                        end_boot_ns: now_ns,
                        reason: "read_deadline_expired".to_owned(),
                        affected_count: records,
                    });
                }
                RequestKind::Discover { .. } => self.catalog.abandon_round(&expired.adapter_id),
            }
        }
        for missed in report.missed {
            self.record_gap(GapRecord {
                key: None,
                adapter_id: Some(missed.adapter_id),
                start_boot_ns: missed.slot_ns,
                end_boot_ns: missed.next_ns,
                reason: format!("host_unavailable:{}", missed.group),
                affected_count: 0,
            });
        }
    }

    /// Picks the charts of the view that shows from a new snapshot (D-46),
    /// then refreshes and dispatches their reads.
    fn tick_history(&mut self, now_ns: u64) {
        let snapshot = self.ingestion.snapshots().latest();
        if self.history.wants_charts(snapshot.revision) {
            let catalog = self.catalog.snapshot();
            let changed = self.history.update_charts(
                snapshot.revision,
                |request| history_charts(&snapshot, &catalog, now_ns, request),
                now_ns,
            );
            if changed {
                self.screen.mark_data_changed(now_ns);
            }
        }
        if self.history.tick(now_ns, self.overload.limit_history()) {
            self.screen.mark_dirty();
        }
    }

    fn sample_overload(&mut self, now_ns: u64, levels: QueueLevels) {
        if now_ns < self.timers.next_overload_ns {
            return;
        }
        self.timers.next_overload_ns = now_ns.saturating_add(ms_to_ns(OVERLOAD_SAMPLE_MS));
        let period_ns = ms_to_ns(u64::from(self.scheduler.effective_fast_interval_ms()));
        let backlog = self.ingestion.backlog_utilization();
        let signals = OverloadSignals {
            queue_utilization: levels.commands.max(levels.ingestion).max(backlog),
            ingress_utilization: self.ingress.utilization(),
            memory_utilization: self.ledger.total_utilization(),
            service_overrun: self.ingestion.service_overrun(period_ns),
        };
        let Some(transition) = self.overload.sample(now_ns, signals) else {
            return;
        };
        self.logger.log(
            LogLevel::Warn,
            "manager.overload",
            &format!(
                "overload {} -> {} (fast multiplier x{})",
                transition.from.label(),
                transition.to.label(),
                transition.multiplier
            ),
        );
        if self
            .scheduler
            .set_multiplier(self.overload.multiplier(), now_ns)
        {
            self.refresh_policy();
        }
        self.screen.mark_dirty();
    }

    fn periodic(&mut self, now_ns: u64) {
        if now_ns >= self.timers.next_maintain_ns {
            self.timers.next_maintain_ns = now_ns.saturating_add(MAINTAIN_NS);
            // Refused for a full state queue: asked again next period.
            self.ingestion.retry_sampling().unwrap_or_default();
            self.ingestion.request_maintenance().unwrap_or_default();
            // The process history's writes leave on time without commits.
            self.process_history.tick();
        }
    }

    fn publish_frame(&mut self, now_ns: u64) {
        // The run the screen shows is asked of the process actor until its
        // model answers it; the frame draws the latest answer meanwhile.
        let shown = run_request(self.screen.state(), self.screen.viewport());
        self.process_history.show(shown, now_ns);
        let frame_revision = self.presentation.next_frame_revision();
        // The frame budget is admitted before the model is built (AT21).
        let outcome = match self.presentation.reserve_frame(self.screen.session()) {
            Ok(permit) => {
                let (model, measured_bytes) = self.build_model(frame_revision, now_ns);
                self.presentation.publish_reserved(
                    model,
                    measured_bytes,
                    permit,
                    self.screen.session(),
                )
            }
            Err(skipped) => skipped,
        };
        match outcome {
            PublishOutcome::Published { .. } => self.screen.on_frame(now_ns),
            PublishOutcome::TooLarge { bytes } | PublishOutcome::LedgerFull { bytes } => {
                self.screen.on_skipped(now_ns);
                self.logger.log(
                    LogLevel::Warn,
                    "manager.presentation",
                    &format!("projection of {bytes} bytes skipped (presentation budget)"),
                );
            }
        }
    }

    fn build_model(&mut self, frame_revision: u64, now_ns: u64) -> (ViewModel, usize) {
        let snapshot = self.ingestion.snapshots().latest();
        // The GPUs their driver slows down now or did a moment ago (D-146).
        let slowdowns = self.slowdowns.observe(&snapshot, now_ns);
        let effective = self.config.effective();
        build_view_model_measured(&PresentationContext {
            frame_revision,
            now_boot_ns: now_ns,
            snapshot: &snapshot,
            catalog: &self.catalog.snapshot(),
            session: self.screen.state(),
            viewport: self.screen.viewport(),
            settings: SettingsInputs {
                saved: self.config.saved(),
                effective,
                origins: self.config.origins(),
                restart_pending: self.config.restart_pending(),
                pending: self.config.pending_label(),
                last_result: self.config.last_result(),
                status: self.config.status(),
            },
            hosts: &self.hosts.statuses(),
            intervals: &self.scheduler.intervals(),
            overload: self.overload.state(),
            history: self.history.view(),
            trends: self.trends.as_ref(),
            processes: &self.process_history.model(),
            facts: &self.facts,
            enabled_modules: &effective.viewer.enabled_modules,
            archive: self.archive.status(),
            slowdowns: &slowdowns,
        })
    }
}
