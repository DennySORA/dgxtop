//! The tabs of the interface, in the order of their digits (D-36, D-91),
//! the live view over them, and the names of the Overview's panels.
//!
//! The history tabs are drawn from the same readings: the whole machine, one
//! GPU (D-148), and the GPU processes with the run opened from their list
//! (D-75). Work on a process (select, sort, filter, end) is on the
//! Overview's table.

use crossterm::event::KeyCode;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::config::OverviewPanel;

use crate::num::beside;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum Tab {
    #[default]
    Overview,
    Gpu,
    OverviewHistory,
    GpuHistory,
    System,
    ProcessHistory,
    Settings,
}

/// What the owner looks at: a tab, or the live view that covers it (D-161).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Look {
    pub tab: Tab,
    pub live: bool,
}

impl Look {
    /// The first tab drawn from the readings of `view`.
    pub(crate) fn at(view: ViewKind) -> Self {
        let tab = Tab::ALL.into_iter().find(|tab| tab.view() == view);
        Self {
            tab: tab.unwrap_or_default(),
            live: false,
        }
    }

    /// The readings it is drawn from: the live view has the Overview's.
    pub(crate) const fn view(self) -> ViewKind {
        if self.live {
            ViewKind::Overview
        } else {
            self.tab.view()
        }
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
    pub(crate) const ALL: [Self; 7] = [
        Self::Overview,
        Self::Gpu,
        Self::OverviewHistory,
        Self::GpuHistory,
        Self::System,
        Self::ProcessHistory,
        Self::Settings,
    ];

    const fn view(self) -> ViewKind {
        match self {
            Self::Overview => ViewKind::Overview,
            Self::Gpu => ViewKind::GpuDetail,
            Self::OverviewHistory | Self::GpuHistory | Self::ProcessHistory => ViewKind::History,
            Self::System => ViewKind::System,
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
            Self::System => "System",
            Self::Settings => "Settings",
        }
    }

    /// Its name where the row has no room for every title.
    pub(crate) const fn short(self) -> &'static str {
        match self {
            Self::OverviewHistory => "Over Hist",
            Self::GpuHistory => "GPU Hist",
            Self::ProcessHistory => "Proc Hist",
            Self::Overview | Self::Gpu | Self::System | Self::Settings => self.title(),
        }
    }

    /// Its name in the narrowest rows.
    pub(crate) const fn letters(self) -> &'static str {
        match self {
            Self::Overview => "Ovr",
            Self::Gpu => "GPU",
            Self::OverviewHistory => "OvH",
            Self::GpuHistory => "GpH",
            Self::System => "Sys",
            Self::ProcessHistory => "PrH",
            Self::Settings => "Set",
        }
    }

    /// Its place in the header, from 1.
    pub(crate) const fn number(self) -> usize {
        self as usize + 1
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
    pub(crate) const fn beside(self, forward: bool) -> Self {
        Self::ALL[beside(self as usize, Self::ALL.len(), forward)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_stand_in_a_ring_under_their_digits() {
        for tab in Tab::ALL {
            assert_eq!(tab.beside(true).beside(false), tab);
            assert_eq!(Tab::of_key(tab.key()), Some(tab));
        }
        assert_eq!(Tab::Overview.beside(false), Tab::Settings);
        assert_eq!(Tab::Settings.key(), KeyCode::Char('7'));
        assert_eq!(Tab::of_key(KeyCode::Char('8')), None);
    }
}
