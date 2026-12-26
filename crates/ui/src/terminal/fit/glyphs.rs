//! The characters of a cell in those a terminal has.

use unicode_width::UnicodeWidthStr;

use super::super::ability::Glyphs;

/// How much of its cell a block fills with its color, in eighths, and the
/// block that fills the rest of it.
pub(super) fn block(symbol: &str) -> Option<(u8, &'static str)> {
    Some(match symbol {
        "▁" => (1, "█"),
        "▂" => (2, "█"),
        "▃" => (3, "▀"),
        "▄" => (4, "▀"),
        "▅" => (5, "▀"),
        "▆" => (6, "▀"),
        "▇" => (7, " "),
        "█" => (8, " "),
        "▀" => (4, "▄"),
        "▌" => (4, "▐"),
        "▐" => (4, "▌"),
        "▖" => (2, "▜"),
        "▗" => (2, "▛"),
        "▘" => (2, "▟"),
        "▝" => (2, "▙"),
        "▙" => (6, "▝"),
        "▟" => (6, "▘"),
        "▛" => (6, "▗"),
        "▜" => (6, "▖"),
        "▚" => (4, "▞"),
        "▞" => (4, "▚"),
        _ => return None,
    })
}

/// What stands for the empty part of a bar where it must not look like the
/// full one.
pub(super) const fn track(glyphs: Glyphs) -> &'static str {
    match glyphs {
        Glyphs::All | Glyphs::Console => "░",
        Glyphs::Ascii => ".",
    }
}

/// What stands for a cell filled so far, in eighths.
pub(super) const fn filled(eighths: u8, glyphs: Glyphs) -> &'static str {
    let (block, letter) = match eighths {
        0 => (" ", " "),
        1..=2 => ("░", "."),
        3 => ("░", ":"),
        4..=5 => ("▒", ":"),
        6 => ("▒", "#"),
        _ => ("█", "#"),
    };
    match glyphs {
        Glyphs::All | Glyphs::Console => block,
        Glyphs::Ascii => letter,
    }
}

/// `symbol` in characters that the terminal has; `None` where it has it.
pub(super) fn plain(symbol: &str, glyphs: Glyphs) -> Option<&'static str> {
    if symbol.is_ascii() {
        return None;
    }
    let (console, ascii) = match symbol {
        "·" | "┈" => ("·", "-"),
        "─" => ("─", "-"),
        "│" | "┃" | "▏" => ("│", "|"),
        "├" => ("├", "+"),
        "┤" => ("┤", "+"),
        "┼" => ("┼", "+"),
        "╭" => ("┌", "+"),
        "╮" => ("┐", "+"),
        "╰" => ("└", "+"),
        "╯" => ("┘", "+"),
        "■" => ("■", "#"),
        "●" => ("•", "*"),
        "◆" => ("♦", "*"),
        "○" => ("o", "o"),
        "→" => ("→", ">"),
        "←" => ("←", "<"),
        "↑" => ("↑", "^"),
        "↓" => ("↓", "v"),
        "▶" => ("▶", ">"),
        "▸" => (">", ">"),
        "◂" => ("<", "<"),
        "▲" => ("▲", "^"),
        "▼" | "▾" => ("▼", "v"),
        "°" => ("°", " "),
        "±" => ("±", "+"),
        "≈" => ("≈", "~"),
        "≥" => ("≥", ">"),
        "×" | "✕" => ("x", "x"),
        "✓" => ("+", "+"),
        "⚡" => ("!", "!"),
        // The dash, and the third of the dots that turn (see below).
        "–" | "⠴" => ("-", "-"),
        "…" => ("~", "~"),
        "Δ" => ("d", "d"),
        "Σ" => ("S", "S"),
        // The dots that turn: the first of two cells turns on, the second
        // is not needed.
        "⢱" => ("|", "|"),
        "⡸" => ("/", "/"),
        "⠲" => ("\\", "\\"),
        "⠖" | "⠦" | "⢇" | "⡎" => (" ", " "),
        // A name in another script. A console gives a wide letter one of
        // its marks for what it does not know.
        _ if glyphs == Glyphs::Console && symbol.width() == 1 => return None,
        _ => ("?", "?"),
    };
    match glyphs {
        Glyphs::All => None,
        Glyphs::Console => (console != symbol).then_some(console),
        Glyphs::Ascii => Some(ascii),
    }
}
