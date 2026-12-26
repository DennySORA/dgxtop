//! The terminal's modes: raw input, the alternate screen, the mouse and
//! focus reports, and all of them back on every way out, a panic included.

use std::io::Write;
use std::sync::Arc;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture,
};
use crossterm::queue;
use crossterm::style::{Attribute, ResetColor, SetAttribute};
use crossterm::terminal::{Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use dgxtop_core::event::timeline::Timeline;
use dgxtop_core::ports::{InputGate, SessionPort, TerminalTransport};

use super::clock::SystemClock;
use super::error::TuiError;
use super::input::GatedInput;
use super::pace::is_remote;
use super::runner::{TuiExit, TuiLoop};

/// Fallback size when the terminal size cannot be read.
const FALLBACK_SIZE: (u16, u16) = (80, 24);

/// Bytes that switch to the interface's screen.
pub(super) fn enter_sequence() -> Vec<u8> {
    let mut bytes = Vec::new();
    // Writing into a Vec cannot fail.
    queue!(
        bytes,
        EnterAlternateScreen,
        Hide,
        Clear(ClearType::All),
        EnableMouseCapture,
        EnableFocusChange
    )
    .unwrap_or_default();
    bytes
}

/// Bytes that undo [`enter_sequence`].
pub(super) fn restore_sequence() -> Vec<u8> {
    let mut bytes = Vec::new();
    queue!(
        bytes,
        DisableFocusChange,
        DisableMouseCapture,
        ResetColor,
        SetAttribute(Attribute::Reset),
        Show,
        LeaveAlternateScreen
    )
    .unwrap_or_default();
    bytes
}

/// Disables raw mode when dropped, on every exit path.
struct RawModeGuard;

impl RawModeGuard {
    fn enable() -> Result<Self, TuiError> {
        crossterm::terminal::enable_raw_mode().map_err(TuiError::Setup)?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        crossterm::terminal::disable_raw_mode().unwrap_or_default();
    }
}

/// Runs the interface on the calling thread until it ends, and restores the
/// terminal. The caller also installs [`install_panic_hook`].
///
/// # Errors
///
/// Returns a `TuiError` when reading the terminal fails or it cannot be set
/// up.
pub fn run_tui(
    session: Box<dyn SessionPort>,
    transport: Box<dyn TerminalTransport>,
    input_gate: Box<dyn InputGate>,
    timeline: Option<Arc<dyn Timeline>>,
) -> Result<TuiExit, TuiError> {
    // Asked once: a resize event carries the later sizes, and crossterm's
    // fallback may start `tput`, which has no place in a frame.
    let size = crossterm::terminal::size().unwrap_or(FALLBACK_SIZE);
    let raw_mode = RawModeGuard::enable()?;
    let mut tui = TuiLoop::new(
        session,
        transport,
        Box::new(GatedInput::crossterm(input_gate)),
        Box::new(SystemClock::new()),
        is_remote(),
        size,
    );
    tui.set_timeline(timeline);
    let result = tui.run();
    drop(tui);
    drop(raw_mode);
    result
}

/// Best-effort terminal restore for panic hooks and fatal paths: leaves the
/// alternate screen, shows the cursor, disables mouse capture and raw mode.
///
/// If the terminal accepts no bytes the sequence may not become visible.
pub fn restore_terminal() {
    crossterm::terminal::disable_raw_mode().unwrap_or_default();
    let mut stdout = std::io::stdout();
    stdout.write_all(&restore_sequence()).unwrap_or_default();
    stdout.flush().unwrap_or_default();
}

/// Installs a panic hook that restores the terminal before the previous
/// hook prints. A panic that ends only its own work, as a panel's does, is
/// left to whoever started that work.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if dgxtop_core::isolated::is_isolated() {
            return;
        }
        restore_terminal();
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every mode that is turned on is turned off again.
    #[test]
    fn enter_and_restore_sequences_are_symmetric() {
        let enter = String::from_utf8(enter_sequence()).unwrap();
        let restore = String::from_utf8(restore_sequence()).unwrap();
        for mode in ["?1049", "?1000", "?1004"] {
            assert!(enter.contains(&format!("\u{1b}[{mode}h")), "{enter:?}");
            assert!(restore.contains(&format!("\u{1b}[{mode}l")), "{restore:?}");
        }
        assert!(enter.contains("\u{1b}[?25l"), "hides the cursor: {enter:?}");
        assert!(restore.contains("\u{1b}[?25h"), "shows it: {restore:?}");
    }
}
