//! Views the interface offers, as tabs in order (D-36, D-75, D-91).
//!
//! Process work (select, sort, filter, terminate) happens in the overview's
//! process table; its question stands over every view and each signal's
//! outcome is a notice.
//!
//! The three history tabs are one view, `History`, on pages of its module:
//! the whole machine's resources, one GPU's (D-148) and the GPU processes
//! (D-75).

use dgxtop_core::commands::ViewKind;

/// A tab of the interface: a view, and for the history view its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Overview,
    Gpu,
    OverviewHistory,
    GpuHistory,
    ProcessHistory,
    Settings,
}

/// Offered tabs in order; the digit keys 1–6 follow this order.
pub const OFFERED_TABS: [Tab; 6] = [
    Tab::Overview,
    Tab::Gpu,
    Tab::OverviewHistory,
    Tab::GpuHistory,
    Tab::ProcessHistory,
    Tab::Settings,
];

/// Page of the history module charting the whole machine: the Overview
/// History, the module's first page.
pub const OVERVIEW_HISTORY_PAGE: u8 = 0;
/// Page of the history module the process history opens on (the list).
pub const PROCESS_LIST_PAGE: u8 = 1;
/// Page of the history module showing the opened run.
pub const RUN_PAGE: u8 = 2;
/// Page of the history module charting one GPU: the GPU History (D-148).
pub const GPU_HISTORY_PAGE: u8 = 3;

/// Whether `page` of the history module charts the history's series (the
/// Overview History and the GPU History) rather than GPU process runs.
#[must_use]
pub const fn is_chart_page(page: u8) -> bool {
    matches!(page, OVERVIEW_HISTORY_PAGE | GPU_HISTORY_PAGE)
}

impl Tab {
    #[must_use]
    pub const fn view(self) -> ViewKind {
        match self {
            Self::Overview => ViewKind::Overview,
            Self::Gpu => ViewKind::GpuDetail,
            Self::OverviewHistory | Self::GpuHistory | Self::ProcessHistory => ViewKind::History,
            Self::Settings => ViewKind::Settings,
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Gpu => "GPU",
            Self::OverviewHistory => "Overview History",
            Self::GpuHistory => "GPU History",
            Self::ProcessHistory => "Process History",
            Self::Settings => "Settings",
        }
    }

    /// Control id of the tab's hit target.
    #[must_use]
    pub const fn control_id(self) -> &'static str {
        match self {
            Self::Overview => "tab.overview",
            Self::Gpu => "tab.gpu_detail",
            Self::OverviewHistory => "tab.history",
            Self::GpuHistory => "tab.gpu_history",
            Self::ProcessHistory => "tab.process_history",
            Self::Settings => "tab.settings",
        }
    }

    /// Inverse of [`Tab::control_id`].
    #[must_use]
    pub fn for_control(control_id: &str) -> Option<Self> {
        OFFERED_TABS
            .into_iter()
            .find(|tab| tab.control_id() == control_id)
    }

    /// The tab showing `view` on history `page`.
    #[must_use]
    pub const fn of(view: ViewKind, page: u8) -> Self {
        match view {
            ViewKind::Overview => Self::Overview,
            ViewKind::GpuDetail => Self::Gpu,
            ViewKind::History if page == OVERVIEW_HISTORY_PAGE => Self::OverviewHistory,
            ViewKind::History if page == GPU_HISTORY_PAGE => Self::GpuHistory,
            ViewKind::History => Self::ProcessHistory,
            ViewKind::Settings => Self::Settings,
        }
    }

    /// 1-based tab number.
    #[must_use]
    pub fn number(self) -> usize {
        OFFERED_TABS
            .iter()
            .position(|offered| *offered == self)
            .map_or(1, |index| index + 1)
    }
}

/// The tab after `tab`, wrapping.
#[must_use]
pub fn next_tab(tab: Tab) -> Tab {
    OFFERED_TABS[tab.number() % OFFERED_TABS.len()]
}

/// The tab before `tab`, wrapping.
#[must_use]
pub fn previous_tab(tab: Tab) -> Tab {
    OFFERED_TABS[(tab.number() + OFFERED_TABS.len() - 2) % OFFERED_TABS.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three history tabs are one view on pages of its module (D-75,
    /// D-148): the whole machine, one GPU, then the runs and an opened run.
    #[test]
    fn the_history_tabs_are_pages_of_one_view() {
        assert_eq!(Tab::of(ViewKind::History, 0), Tab::OverviewHistory);
        assert_eq!(Tab::of(ViewKind::History, 1), Tab::ProcessHistory);
        assert_eq!(Tab::of(ViewKind::History, 2), Tab::ProcessHistory);
        assert_eq!(
            Tab::of(ViewKind::History, GPU_HISTORY_PAGE),
            Tab::GpuHistory
        );
        assert!(is_chart_page(OVERVIEW_HISTORY_PAGE) && is_chart_page(GPU_HISTORY_PAGE));
        assert!(!is_chart_page(PROCESS_LIST_PAGE) && !is_chart_page(RUN_PAGE));
        assert_eq!(Tab::ProcessHistory.view(), ViewKind::History);
        assert_eq!(Tab::GpuHistory.view(), ViewKind::History);
        assert_eq!(next_tab(Tab::OverviewHistory), Tab::GpuHistory);
        assert_eq!(next_tab(Tab::GpuHistory), Tab::ProcessHistory);
        assert_eq!(previous_tab(Tab::Overview), Tab::Settings);
        assert_eq!(next_tab(Tab::Settings), Tab::Overview);
        assert_eq!((Tab::Overview.number(), Tab::Settings.number()), (1, 6));
        for tab in OFFERED_TABS {
            assert_eq!(Tab::for_control(tab.control_id()), Some(tab));
        }
    }
}
