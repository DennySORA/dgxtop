//! The tabs of the interface, in the order of their digits (D-36, D-91),
//! and the names of the Overview's panels.
//!
//! The three history tabs are one view on pages of its own: the whole
//! machine, one GPU (D-148), and the GPU processes with the run opened from
//! their list (D-75). Work on a process (select, sort, filter, end) is on the
//! Overview's table.

use crossterm::event::KeyCode;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::config::OverviewPanel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Tab {
    Overview,
    Gpu,
    OverviewHistory,
    GpuHistory,
    ProcessHistory,
    Settings,
}

/// What the history view shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum HistoryPage {
    /// The charts of the whole machine.
    #[default]
    Machine,
    /// The charts of one GPU.
    Gpu,
    /// The list of GPU process runs.
    Runs,
    /// The run opened from it.
    Run,
}

impl HistoryPage {
    /// Whether it charts the history's series rather than runs.
    pub(crate) const fn is_charts(self) -> bool {
        matches!(self, Self::Machine | Self::Gpu)
    }
}

/// What a panel of the Overview is called.
pub(crate) const fn panel_title(panel: OverviewPanel) -> &'static str {
    match panel {
        OverviewPanel::Cpu => "CPU",
        OverviewPanel::Gpu => "GPUs",
        OverviewPanel::Memory => "Memory",
        OverviewPanel::Disk => "Disk I/O",
        OverviewPanel::Network => "Network",
        OverviewPanel::Processes => "GPU Processes",
    }
}

impl Tab {
    pub(crate) const ALL: [Self; 6] = [
        Self::Overview,
        Self::Gpu,
        Self::OverviewHistory,
        Self::GpuHistory,
        Self::ProcessHistory,
        Self::Settings,
    ];

    pub(crate) const fn view(self) -> ViewKind {
        match self {
            Self::Overview => ViewKind::Overview,
            Self::Gpu => ViewKind::GpuDetail,
            Self::OverviewHistory | Self::GpuHistory | Self::ProcessHistory => ViewKind::History,
            Self::Settings => ViewKind::Settings,
        }
    }

    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Gpu => "GPU",
            Self::OverviewHistory => "Overview History",
            Self::GpuHistory => "GPU History",
            Self::ProcessHistory => "Process History",
            Self::Settings => "Settings",
        }
    }

    /// The page the history view shows on this tab, coming from `page`: the
    /// Process History keeps an open run open.
    pub(crate) const fn history_page(self, page: HistoryPage) -> HistoryPage {
        match self {
            Self::OverviewHistory => HistoryPage::Machine,
            Self::GpuHistory => HistoryPage::Gpu,
            Self::ProcessHistory if page.is_charts() => HistoryPage::Runs,
            _ => page,
        }
    }

    /// The tab that shows `view`, the history view on `page`.
    pub(crate) const fn of(view: ViewKind, page: HistoryPage) -> Self {
        match (view, page) {
            (ViewKind::Overview, _) => Self::Overview,
            (ViewKind::GpuDetail, _) => Self::Gpu,
            (ViewKind::History, HistoryPage::Machine) => Self::OverviewHistory,
            (ViewKind::History, HistoryPage::Gpu) => Self::GpuHistory,
            (ViewKind::History, HistoryPage::Runs | HistoryPage::Run) => Self::ProcessHistory,
            (ViewKind::Settings, _) => Self::Settings,
        }
    }

    fn index(self) -> usize {
        let found = Self::ALL.iter().position(|tab| *tab == self);
        found.unwrap_or(0)
    }

    /// Its place in the header, from 1.
    pub(crate) fn number(self) -> usize {
        self.index() + 1
    }

    /// The digit that shows it.
    pub(crate) fn key(self) -> KeyCode {
        let digit = u32::try_from(self.number()).unwrap_or(0);
        KeyCode::Char(char::from_digit(digit, 10).unwrap_or('1'))
    }

    /// The tab `key` shows.
    pub(crate) fn of_key(key: KeyCode) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.key() == key)
    }

    /// The tab beside it, the last beside the first.
    pub(crate) fn beside(self, forward: bool) -> Self {
        let step = if forward { 1 } else { Self::ALL.len() - 1 };
        Self::ALL[(self.index() + step) % Self::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three history tabs are pages of one view (D-75, D-148).
    #[test]
    fn a_tab_is_a_view_and_its_page() {
        for tab in Tab::ALL {
            let page = tab.history_page(HistoryPage::Machine);
            assert_eq!(Tab::of(tab.view(), page), tab);
            assert_eq!(tab.beside(true).beside(false), tab);
        }
        let open = Tab::ProcessHistory.history_page(HistoryPage::Run);
        assert_eq!(open, HistoryPage::Run, "an open run stays open");
        assert_eq!(Tab::Overview.beside(false), Tab::Settings);
        assert_eq!(Tab::Settings.key(), KeyCode::Char('6'));
        assert_eq!(Tab::of_key(KeyCode::Char('2')), Some(Tab::Gpu));
        assert_eq!(Tab::of_key(KeyCode::Char('7')), None);
    }
}
