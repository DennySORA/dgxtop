//! What the owner made of the screen: the view shown, what is picked,
//! opened, folded, marked or scrolled on it, what is typed and what is
//! asked.
//!
//! The controller changes it and the views draw it. Everything about the
//! screen has its one place here; [`UiState::session`] is the part of it
//! that changes what the Manager reads.

mod filter;
mod hidden_banners;
mod notices;
mod processes;
mod settings;

use std::collections::BTreeSet;

use dgxtop_core::action::Signal;
use dgxtop_core::commands::{Command, ViewKind};
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::tiers::BarSize;
use dgxtop_core::view::{RunRowView, SessionState};

pub(crate) use filter::FilterText;
pub(crate) use hidden_banners::HiddenBanners;
pub(crate) use notices::Notices;
pub(crate) use processes::ProcessList;
pub(crate) use settings::ShownSettings;

use crate::views::{HistoryPage, Tab};

/// Everything of the screen that is not a reading.
#[derive(Debug, Clone, Default)]
pub(crate) struct UiState {
    /// The view asked for. It shows once its readings are there.
    pub view: ViewKind,
    pub live: Live,
    pub mode: Mode,
    pub notices: Notices,
    /// The CPU panel shows its sensors and cores.
    pub cpu_open: bool,
    /// The processes have the Overview to themselves (D-121).
    pub zoomed: bool,
    /// Lines the memory panel's GPU processes are scrolled by (D-70).
    pub memory_scroll: u16,
    pub processes: ProcessList,
    /// The GPU of the GPU view; the first until one is picked.
    pub gpu: Option<EntityId>,
    /// The page of its sections (D-110).
    pub gpu_page: u16,
    pub history: HistoryState,
    pub settings: ShownSettings,
    /// The row under the cursor of their form.
    pub setting: usize,
    /// The banners hidden with `Esc` once known (D-147).
    pub hidden_banners: HiddenBanners,
}

impl UiState {
    /// The tab asked for.
    pub(crate) const fn tab(&self) -> Tab {
        Tab::of(self.view, self.history.page)
    }

    /// The filter of the list on this tab: the runs' on the Process
    /// History, else the processes'.
    pub(crate) const fn filter(&self) -> &FilterText {
        match self.tab() {
            Tab::ProcessHistory => &self.history.filter,
            _ => &self.processes.filter,
        }
    }

    pub(crate) const fn filter_mut(&mut self) -> &mut FilterText {
        match self.tab() {
            Tab::ProcessHistory => &mut self.history.filter,
            _ => &mut self.processes.filter,
        }
    }

    /// What the Manager is to read for this screen.
    pub(crate) fn session(&self) -> SessionState {
        SessionState {
            view: if self.live == Live::On {
                ViewKind::Overview
            } else {
                self.view
            },
            selected_process: self.history.run.clone(),
            filter: self.history.filter.text().to_owned(),
            overview_bar: self.history.charts_bar,
            process_bar: self.history.run_bar,
        }
    }
}

/// Whether the live view, which stands on the Overview's readings, covers
/// the screen (D-161).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Live {
    #[default]
    Off,
    On,
    /// It goes once the readings of the view under it are there.
    Leaving,
}

/// What the history view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryState {
    pub page: HistoryPage,
    /// The first band of panels in sight, or the page of an opened run
    /// (D-107, D-112).
    pub first: u16,
    /// The GPU the GPU History charts; the first until one is picked
    /// (D-107).
    pub gpu: Option<EntityId>,
    /// What one bar covers on the chart pages, and in an opened run (D-78,
    /// D-80).
    pub charts_bar: BarSize,
    pub run_bar: BarSize,
    /// The run under the cursor, and its row in the list, which the next
    /// one takes when it goes.
    pub run: Option<ProcessKey>,
    pub row: usize,
    /// It was opened from the Overview's table, where closing it leads.
    pub from_overview: bool,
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
            page: HistoryPage::default(),
            first: 0,
            gpu: None,
            charts_bar: BarSize::overview_default(),
            run_bar: BarSize::default(),
            run: None,
            row: 0,
            from_overview: false,
            filter: FilterText::default(),
            marked: BTreeSet::new(),
            whole_command: false,
        }
    }
}

impl HistoryState {
    /// Shows `page`, from its top when it is another.
    pub(crate) fn turn_to(&mut self, page: HistoryPage) {
        if self.page != page {
            self.page = page;
            self.first = 0;
            self.from_overview = false;
        }
    }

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
    /// The command that does it, and what a notice calls it.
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
    /// Every ended run `filter` keeps (D-128): `count` of them as far as
    /// the projection says, most beyond its rows.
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
