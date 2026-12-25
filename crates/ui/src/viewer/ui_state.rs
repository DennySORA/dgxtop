//! The controller's state handed to the Viewer for one frame: what must be
//! drawn beside the projection (mode, filter buffer, notices, a question).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dgxtop_core::action::Signal;
use dgxtop_core::identity::{EntityId, ModuleId, ProcessKey};
use dgxtop_core::view::BannerLevel;

/// Transient controller notice (busy queue, rejected command, results).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub level: BannerLevel,
    pub text: String,
}

/// Input mode as the Viewer needs to show it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ModeView {
    #[default]
    Normal,
    Filter {
        buffer: String,
        /// Byte offset of the cursor inside `buffer` (always a char boundary).
        cursor: usize,
    },
    /// A question over the view: y/Enter does it, n/Esc leaves it.
    Question(Question),
}

/// What is asked before something that cannot be undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Send `signal` to `target`, `name` as the process table shows it.
    Signal {
        target: ProcessKey,
        name: String,
        signal: Signal,
    },
    /// Delete `runs` ended runs from the Process History (D-108), `every`
    /// one the filter keeps (D-128); `running` ones stay.
    DeleteRuns {
        runs: usize,
        running: usize,
        every: bool,
    },
}

/// Everything controller-side that a frame shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UiState {
    pub mode: ModeView,
    pub notices: Vec<Notice>,
    /// Collapsible modules the user expanded (presentation only; nothing is
    /// sent to the Manager).
    pub expanded: BTreeSet<ModuleId>,
    /// How far the user scrolled each module's scrollable part (D-70).
    pub scroll: BTreeMap<ModuleId, u16>,
    /// Each module's inner tab (D-72), 0 when absent.
    pub tabs: BTreeMap<ModuleId, u8>,
    /// How far the user scrolled each module's page down (D-107).
    pub offsets: BTreeMap<ModuleId, u16>,
    /// The runs the user marked in the Process History (D-108).
    pub marked: Arc<BTreeSet<ProcessKey>>,
    /// The entity the user picked in each module (D-107).
    pub picks: BTreeMap<ModuleId, EntityId>,
    /// The panels folded away (D-114).
    pub folded: Arc<BTreeSet<String>>,
    /// The live view covers the Overview.
    pub live: bool,
    /// The banners the user hid with `Esc` (D-147).
    pub hidden_banners: Arc<super::HiddenBanners>,
}

impl UiState {
    #[must_use]
    pub const fn is_confirming(&self) -> bool {
        matches!(self.mode, ModeView::Question(_))
    }
}
