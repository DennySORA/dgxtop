//! Everything a moment is made of, as a test sets it.

use std::sync::Arc;

use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail};
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::testing;
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{DiskHistory, HistoryView, ReaderStatus, SessionState};
use dgxtop_state::Trends;

use super::Moment;
use crate::settings::{RunSettings, StartSettings};
use crate::slowdown::GpuSlowdown;

pub(crate) struct Stage {
    pub(crate) snapshot: Snapshot,
    pub(crate) trends: Trends,
    pub(crate) readers: Vec<ReaderStatus>,
    pub(crate) slowdowns: Vec<GpuSlowdown>,
    pub(crate) session: SessionState,
    pub(crate) settings: RunSettings,
    pub(crate) history: Option<Arc<HistoryView>>,
    pub(crate) disk_history: DiskHistory,
    pub(crate) processes: ProcessHistoryModel,
    pub(crate) opened_run: Option<RunDetail>,
    pub(crate) users: UserNames,
}

impl Stage {
    /// The Overview of a host nothing is known of yet.
    pub(crate) fn new() -> Self {
        Self {
            snapshot: testing::snapshot(),
            trends: Trends::default(),
            readers: Vec::new(),
            slowdowns: Vec::new(),
            session: SessionState::default(),
            settings: RunSettings::new(StartSettings::default(), false, None),
            history: None,
            disk_history: DiskHistory::On,
            processes: ProcessHistoryModel::default(),
            opened_run: None,
            users: UserNames::default(),
        }
    }

    pub(crate) fn moment(&self) -> Moment<'_> {
        Moment {
            revision: 3,
            now_ns: 90_000_000_000,
            snapshot: &self.snapshot,
            trends: &self.trends,
            readers: &self.readers,
            slowdowns: &self.slowdowns,
            session: &self.session,
            columns: 160,
            settings: &self.settings,
            history: self.history.as_ref(),
            disk_history: &self.disk_history,
            processes: &self.processes,
            opened_run: self.opened_run.as_ref(),
            users: &self.users,
            utc_offset_s: 3_600,
        }
    }
}
