//! What the owner made of the screen: where it is, what is picked, opened,
//! folded, marked or scrolled on it, what is typed and what is asked.
//!
//! The controller changes it and the views draw it. Everything about the
//! screen has its one place here; [`UiState::session`] is the part of it
//! that changes what the Manager reads.

mod filter;
mod messages;
mod processes;
mod replay;
mod settings;

use std::collections::BTreeSet;
use std::sync::Arc;

use dgxtop_core::action::Signal;
use dgxtop_core::bars::{BarSize, Stretch};
use dgxtop_core::commands::{Command, ViewKind};
use dgxtop_core::event::folds::Fold;
use dgxtop_core::event::power::Trace;
use dgxtop_core::event::{EventClass, EventsView};
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::view::{RunRowView, SessionState};

pub(crate) use filter::FilterText;
pub(crate) use messages::{Answer, Message, Messages};
pub(crate) use processes::ProcessList;
pub(crate) use replay::{Replay, SPANS};
pub(crate) use settings::ShownSettings;

use crate::num::beside;
use crate::views::{Look, Tab};

/// Everything of the screen that is not a reading.
#[derive(Debug, Clone, Default)]
pub(crate) struct UiState {
    /// Where the owner went, and what shows until its readings are there.
    pub asked: Look,
    pub shown: Look,
    /// The page of every tab, or the first of the panels in sight (D-107,
    /// D-110, D-112).
    pub pages: [usize; Tab::ALL.len()],
    /// The GPU of the GPU view and of the GPU History; the first until one
    /// is picked (D-107).
    pub gpu: Option<EntityId>,
    pub mode: Mode,
    pub messages: Messages,
    /// The CPU panel shows its sensors and cores.
    pub cpu_open: bool,
    /// The processes have the Overview to themselves (D-121).
    pub zoomed: bool,
    /// Lines the memory panel's GPU processes are scrolled by (D-70).
    pub memory_scroll: usize,
    pub processes: ProcessList,
    pub history: HistoryState,
    pub system: SystemState,
    pub power: Option<PowerInspection>,
    pub replay: Replay,
    pub settings: ShownSettings,
    /// The row under the cursor of their form.
    pub setting: usize,
    pub export: Export,
    pub limits: Limits,
    /// The number of this build, for the corner of the screen.
    pub build: &'static str,
}

/// What the terminal cannot show of the settings, in words (D-185).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    pub colors: Option<&'static str>,
    pub motion: Option<&'static str>,
}

/// The package about the machine's errors (D-184).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Export {
    /// It is being written.
    pub is_running: bool,
    /// Where the last one is.
    pub last: Option<String>,
}

impl UiState {
    /// The readings are of `view`: what was asked for shows once they are
    /// its own. Those of a view left again meanwhile show their first tab.
    pub(crate) fn arrive(&mut self, view: ViewKind) {
        if self.asked.view() == view {
            self.shown = self.asked;
        } else if self.shown.view() != view {
            self.shown = Look::at(view);
        }
    }

    /// Shows `gpu` from now on, on the GPU view and the GPU History; without
    /// one the GPU History shows all of them.
    pub(crate) fn pick_gpu(&mut self, gpu: Option<EntityId>) {
        self.history.one_gpu = gpu.is_some();
        self.gpu = gpu.or_else(|| self.gpu.take());
    }

    /// The page of the System view has charts of the time that the chart
    /// pages share.
    pub(crate) const fn shows_recorded(&self) -> bool {
        let page = self.system.page;
        matches!(page, SystemPage::Load | SystemPage::Machine) || self.shows_recorded_power()
    }

    /// The Power page has them too, in place of the last seconds.
    pub(crate) const fn shows_recorded_power(&self) -> bool {
        matches!(self.system.page, SystemPage::Power) && self.history.is_picked
    }

    /// The page of the tab shown.
    pub(crate) const fn page(&self) -> usize {
        self.pages[self.shown.tab as usize]
    }

    /// The filter of the list on this tab: the runs' on the Process
    /// History, else the processes'.
    pub(crate) const fn filter(&self) -> &FilterText {
        match self.asked.tab {
            Tab::ProcessHistory => &self.history.filter,
            _ => &self.processes.filter,
        }
    }

    pub(crate) const fn filter_mut(&mut self) -> &mut FilterText {
        match self.asked.tab {
            Tab::ProcessHistory => &mut self.history.filter,
            _ => &mut self.processes.filter,
        }
    }

    /// What the Manager is to read for this screen. A run is read as a whole
    /// before it is opened.
    pub(crate) fn session(&self) -> SessionState {
        let run = self.history.run_charts;
        let is_opened = self.history.opened_from.is_some();
        SessionState {
            view: self.asked.view(),
            selected_process: self.history.run.clone(),
            filter: self.history.filter.text().to_owned(),
            charts: self.history.charts,
            run: Stretch {
                until_s: run.until_s.filter(|_| is_opened),
                ..run
            },
        }
    }
}

/// Who chose how long the bars of the chart pages are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum BarsBy {
    /// Nobody yet: they are the usual ones.
    #[default]
    Nobody,
    /// The System view, by how much was recorded, until it is left (D-187).
    System,
    Owner,
}

/// What the history tabs show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryState {
    /// The time that the chart pages show, and an opened run (D-78, D-80).
    pub charts: Stretch,
    pub run_charts: Stretch,
    /// Who made the bars of the chart pages as long as they are.
    pub bars_by: BarsBy,
    /// The owner picked the time of `charts`, so the Power page shows it as
    /// well; else that has the last seconds, which are a choice too (D-191).
    pub is_picked: bool,
    /// The GPU History shows one GPU, the picked one; else all of them side
    /// by side (D-173).
    pub one_gpu: bool,
    /// The run under the cursor, and its row in the list, which the next
    /// one takes when it goes.
    pub run: Option<ProcessKey>,
    pub row: usize,
    /// Where that run was opened, and where closing it leads; the list of
    /// runs shows while none is.
    pub opened_from: Option<Look>,
    /// Keeps the runs whose name or PID hold it (D-113).
    pub filter: FilterText,
    /// The runs marked in the list (D-108).
    pub marked: BTreeSet<ProcessKey>,
    /// An opened run's command line shows in full (D-76).
    pub whole_command: bool,
}

impl Default for HistoryState {
    fn default() -> Self {
        Self {
            charts: Stretch {
                bar: BarSize::OF_THE_MACHINE,
                until_s: None,
            },
            run_charts: Stretch::default(),
            bars_by: BarsBy::default(),
            is_picked: false,
            one_gpu: false,
            run: None,
            row: 0,
            opened_from: None,
            filter: FilterText::default(),
            marked: BTreeSet::new(),
            whole_command: false,
        }
    }
}

impl HistoryState {
    /// The row of the run under the cursor among `runs`; `None` when there
    /// are none.
    pub(crate) fn row_in(&self, runs: &[RunRowView]) -> Option<usize> {
        let last = runs.len().checked_sub(1)?;
        let run = self.run.as_ref();
        let found = run.and_then(|key| runs.iter().position(|run| run.key == *key));
        Some(found.unwrap_or_else(|| self.row.min(last)))
    }

    /// Puts the cursor on the `row`th of `runs`.
    pub(crate) fn stand_on(&mut self, row: usize, runs: &[RunRowView]) {
        self.row = row;
        self.run = runs.get(row).map(|run| run.key.clone());
    }
}

/// A page of the System view (D-177, D-182, D-192).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SystemPage {
    /// When the machine was busy, and with what.
    #[default]
    Load,
    /// How warm that makes it, and what it is.
    Machine,
    Class(EventClass),
    Power,
    Timeline,
}

impl SystemPage {
    pub(crate) const ALL: [Self; 4 + EventClass::ALL.len()] = [
        Self::Load,
        Self::Machine,
        Self::Class(EventClass::Crashes),
        Self::Class(EventClass::Gpu),
        Self::Class(EventClass::Hardware),
        Self::Class(EventClass::Programs),
        Self::Power,
        Self::Timeline,
    ];

    pub(crate) fn beside(self, forward: bool) -> Self {
        let at = Self::ALL.iter().position(|page| *page == self);
        Self::ALL[beside(at.unwrap_or(0), Self::ALL.len(), forward)]
    }
}

/// Keep the same readings under the cursor even as the rolling recorder advances.
#[derive(Debug, Clone)]
pub(crate) struct PowerInspection {
    pub trace: Arc<Trace>,
    pub event: Option<i64>,
    pub index: usize,
    pub back_page: usize,
}

/// What the System view shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SystemState {
    pub page: SystemPage,
    /// The number of the row under the cursor; the first one listed until
    /// another is picked.
    pub event: Option<i64>,
    /// Which trouble of that row is told of, by its number; the latest until
    /// another is picked.
    pub occurrence: Option<i64>,
    /// It has the view to itself.
    pub is_open: bool,
    /// How much room each day has in the chart under a list of troubles.
    pub day_width: DayWidth,
}

/// The more room a day has the fewer of them show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DayWidth {
    /// Two columns.
    Wide,
    #[default]
    Column,
    Half,
}

impl DayWidth {
    /// The bars of a chart that it takes, two a column.
    pub(crate) const fn bars(self) -> usize {
        match self {
            Self::Wide => 4,
            Self::Column => 2,
            Self::Half => 1,
        }
    }

    /// The next one, closer or farther; the last one stays.
    pub(crate) const fn step(self, closer: bool) -> Self {
        match (self, closer) {
            (Self::Half, true) | (Self::Wide, false) => Self::Column,
            (_, true) => Self::Wide,
            (_, false) => Self::Half,
        }
    }
}

impl SystemState {
    pub(crate) const fn is_timeline(&self) -> bool {
        matches!(self.page, SystemPage::Timeline)
    }

    /// The place of the row under the cursor; `None` when there are none.
    pub(crate) fn row_in(&self, rows: &[&Fold]) -> Option<usize> {
        let found = rows.iter().position(|row| Some(row.number) == self.event);
        (!rows.is_empty()).then(|| found.unwrap_or(0))
    }

    /// Which trouble of `row` is told of, 0 the latest.
    pub(crate) fn occurrence_in(&self, row: &Fold, view: &EventsView) -> usize {
        let picked = |number| view.members(row).position(|it| it.number == number);
        self.occurrence.and_then(picked).unwrap_or(0)
    }
}

/// What a key means now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Normal,
    /// It is typed into the filter of the list shown.
    Filter,
    /// It answers this question.
    Asking(Question),
}

/// What is asked before something that cannot be undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Question {
    /// Sends `signal` to `target`, `name` as the process table shows it.
    Signal {
        target: ProcessKey,
        name: String,
        signal: Signal,
    },
    /// Deletes ended runs from the Process History (D-108); `running` ones
    /// stay.
    DeleteRuns { runs: RunSet, running: usize },
}

impl Question {
    /// The command that does it, and what an answer calls it.
    pub(crate) fn command(&self) -> (Command, &'static str) {
        match self {
            Self::Signal { target, signal, .. } => {
                let command = Command::StopProcess {
                    target: target.clone(),
                    signal: *signal,
                };
                (command, "the signal")
            }
            Self::DeleteRuns { runs, .. } => (runs.command(), "the deletion"),
        }
    }
}

/// The runs a deletion takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunSet {
    /// The marked ones listed, or the one under the cursor.
    Listed(Vec<ProcessKey>),
    /// Every ended run `filter` keeps (D-128), listed or not: `count` of
    /// them when it was asked.
    Every { filter: String, count: usize },
}

impl RunSet {
    pub(crate) const fn len(&self) -> usize {
        match self {
            Self::Listed(runs) => runs.len(),
            Self::Every { count, .. } => *count,
        }
    }

    fn command(&self) -> Command {
        match self {
            Self::Listed(runs) => Command::DeleteRuns(runs.clone()),
            Self::Every { filter, .. } => Command::DeleteAllRuns {
                filter: filter.clone(),
            },
        }
    }
}
