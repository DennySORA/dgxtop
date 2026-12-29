//! Everything a moment is made of, as a test sets it.

use std::sync::Arc;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::event::EventsView;
use dgxtop_core::process_model::ProcessHistoryModel;
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::testing::{self, FakeClock};
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{DiskHistory, HistoryView, ReaderStatus, SessionState};
use dgxtop_state::Trends;

use super::Moment;
use crate::history::{OpenedRun, Present};
use crate::settings::{RunSettings, StartSettings};
use crate::watch::Watched;

/// The trends of a host that stayed for a second as `snapshot` has it.
pub(crate) fn a_second_of(snapshot: &Snapshot) -> Trends {
    let mut trends = Trends::default();
    trends.record(snapshot, NANOS_PER_SECOND);
    trends
}

pub(crate) struct Stage {
    pub(crate) snapshot: Snapshot,
    pub(crate) trends: Trends,
    pub(crate) readers: Vec<ReaderStatus>,
    pub(crate) watched: Watched,
    pub(crate) session: SessionState,
    pub(crate) settings: RunSettings,
    pub(crate) history: Option<Arc<HistoryView>>,
    pub(crate) disk_history: DiskHistory,
    pub(crate) processes: ProcessHistoryModel,
    pub(crate) opened_run: Option<OpenedRun>,
    pub(crate) users: UserNames,
    pub(crate) events: Arc<EventsView>,
}

impl Stage {
    /// The Overview of a host nothing is known of yet.
    pub(crate) fn new() -> Self {
        Self {
            snapshot: testing::snapshot(),
            trends: Trends::default(),
            readers: Vec::new(),
            watched: Watched::default(),
            session: SessionState::default(),
            settings: RunSettings::new(StartSettings::default(), false, None),
            history: None,
            disk_history: DiskHistory::On,
            processes: ProcessHistoryModel::default(),
            opened_run: None,
            users: UserNames::default(),
            events: Arc::default(),
        }
    }

    pub(crate) fn moment(&self) -> Moment<'_> {
        Moment {
            revision: 3,
            now_ns: 90_000_000_000,
            present: Present::of(&*FakeClock::new(90 * NANOS_PER_SECOND), 1_000),
            snapshot: &self.snapshot,
            trends: &self.trends,
            readers: &self.readers,
            watched: &self.watched,
            session: &self.session,
            columns: 160,
            settings: &self.settings,
            history: self.history.as_ref(),
            disk_history: &self.disk_history,
            processes: &self.processes,
            opened_run: self.opened_run.as_ref(),
            users: &self.users,
            events: &self.events,
            power: None,
            utc_offset_s: 3_600,
        }
    }
}
