//! The panels of the views, a module each. A panel draws what the readings
//! hold; what is missing is said, never shown as 0.

pub(crate) mod cpu;
pub(crate) mod disk;
mod entries;
pub(crate) mod events;
pub(crate) mod figures;
pub(crate) mod folds;
pub(crate) mod gpu;
pub(crate) mod history;
pub(crate) mod memory;
pub(crate) mod network;
mod power;
mod pressure;
pub(crate) mod processes;
mod rates;
pub(crate) mod settings;
pub(crate) mod system;
mod timeline;

pub(crate) use self::rates::CHARTED_RATE_ROWS;

use dgxtop_core::view::ViewModel;

use crate::state::UiState;
use crate::theme::ThemePalette;

/// What a panel is drawn from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Show<'a> {
    pub model: &'a ViewModel,
    pub ui: &'a UiState,
    pub theme: &'static ThemePalette,
}
