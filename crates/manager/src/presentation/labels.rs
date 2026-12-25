//! Text on its way to the terminal. What drivers, files and processes call
//! themselves is untrusted: every piece of it is cleaned and cut here.

use dgxtop_core::entity::SCOPE_SOC;
use dgxtop_core::identity::Scope;
use dgxtop_core::text::sanitize_display;
use dgxtop_core::view::ReaderStatus;

/// Longest name kept.
pub(crate) const MAX_LABEL_BYTES: usize = 128;
/// Longest sentence kept.
pub(crate) const MAX_NOTE_BYTES: usize = 256;

pub(crate) fn label_text(raw: &str) -> String {
    sanitize_display(raw, MAX_LABEL_BYTES)
}

pub(crate) fn note_text(raw: &str) -> String {
    sanitize_display(raw, MAX_NOTE_BYTES)
}

/// `package:0` in words: `package 0`.
pub(crate) fn scope_text(scope: &Scope) -> String {
    if scope.as_str() == SCOPE_SOC {
        "SoC".to_owned()
    } else {
        label_text(&scope.as_str().replace(':', " "))
    }
}

/// `nvml: hangs in the kernel (no answer for 2 s)`.
pub(crate) fn reader_text(name: &str, reader: &ReaderStatus) -> String {
    let state = reader.state.label();
    let text = reader.detail.as_ref().map_or_else(
        || format!("{name}: {state}"),
        |detail| format!("{name}: {state} ({detail})"),
    );
    note_text(&text)
}
