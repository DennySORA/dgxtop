//! Text hygiene for anything that reaches a terminal, a log or a database.
//!
//! Driver labels, process names and error strings are untrusted: they may carry
//! ANSI/OSC escape sequences or unbounded length. Every displayed or persisted
//! string goes through [`sanitize_display`] so terminal injection is impossible
//! and byte budgets hold.

/// Maximum bytes of a sanitized process basename.
pub const MAX_BASENAME_BYTES: usize = 64;
/// Maximum bytes of a sanitized error/diagnostic message.
pub const MAX_MESSAGE_BYTES: usize = 1024;

/// Removes control characters (C0, DEL, C1) and escape sequences, then cuts the
/// result at a UTF-8 boundary so it never exceeds `max_bytes`.
///
/// Tabs and newlines become a single space because display rows are single line.
#[must_use]
pub fn sanitize_display(input: &str, max_bytes: usize) -> String {
    let mut output = String::with_capacity(input.len().min(max_bytes));
    let mut characters = input.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\u{1b}' {
            skip_escape_sequence(&mut characters);
            continue;
        }
        let replacement = match character {
            '\t' | '\n' | '\r' => Some(' '),
            c if c.is_control() => None,
            c if is_bidi_override(c) => None,
            c => Some(c),
        };
        let Some(kept) = replacement else {
            continue;
        };
        if output.len() + kept.len_utf8() > max_bytes {
            break;
        }
        output.push(kept);
    }
    output
}

/// Sanitizes a kernel command name (`comm`). Unlike a path it may contain
/// `/` (e.g. `kworker/0:1H`), so nothing is split; empty names become `?`.
#[must_use]
pub fn sanitize_command_name(comm: &str) -> String {
    let cleaned = sanitize_display(comm.trim(), MAX_BASENAME_BYTES);
    if cleaned.is_empty() {
        "?".to_owned()
    } else {
        cleaned
    }
}

/// Sanitizes a free-form message to the shared message limit.
#[must_use]
pub fn sanitize_message(message: &str) -> String {
    sanitize_display(message, MAX_MESSAGE_BYTES)
}

/// Truncates at a UTF-8 boundary without other rewriting (for already clean text).
#[must_use]
pub fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input.get(..end).unwrap_or(input)
}

/// What a filter keeps of a list of processes: those whose name or PID hold
/// it, in any case. A blank one keeps all.
#[derive(Debug, Clone)]
pub struct ProcessFilter(String);

impl ProcessFilter {
    #[must_use]
    pub fn new(text: &str) -> Self {
        Self(text.trim().to_lowercase())
    }

    #[must_use]
    pub fn keeps(&self, name: &str, pid: i32) -> bool {
        name.to_lowercase().contains(&self.0) || pid.to_string().contains(&self.0)
    }
}

const fn is_bidi_override(character: char) -> bool {
    matches!(
        character,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'
    )
}

/// Consumes the remainder of an escape sequence after ESC (CSI, OSC, DCS, or a
/// two-character escape). Unterminated sequences consume the rest of the input.
fn skip_escape_sequence(characters: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match characters.peek().copied() {
        Some('[') => {
            characters.next();
            // CSI: parameters/intermediates until a final byte in 0x40..=0x7e.
            for character in characters.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&character) {
                    break;
                }
            }
        }
        Some(']' | 'P' | 'X' | '^' | '_') => {
            characters.next();
            // OSC/DCS/SOS/PM/APC: until BEL or ST (ESC \).
            while let Some(character) = characters.next() {
                if character == '\u{7}' {
                    break;
                }
                if character == '\u{1b}' && characters.peek() == Some(&'\\') {
                    characters.next();
                    break;
                }
            }
        }
        Some(_) => {
            characters.next();
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_keeps_names_and_pids_that_hold_it() {
        let filter = ProcessFilter::new(" PY ");
        assert!(filter.keeps("Python-train", 7) && !filter.keeps("torchrun", 7));
        assert!(ProcessFilter::new("24").keeps("torchrun", 1249));
        assert!(ProcessFilter::new("  ").keeps("", 1));
    }

    #[test]
    fn strips_csi_and_osc_sequences() {
        let hostile =
            "ok\u{1b}[31mred\u{1b}[0m\u{1b}]0;title\u{7}end\u{1b}]8;;http://x\u{1b}\\link";
        assert_eq!(sanitize_display(hostile, 256), "okredendlink");
    }

    #[test]
    fn strips_c0_c1_and_bidi_controls() {
        let hostile = "a\u{0}b\u{7f}c\u{85}d\u{202e}e\tf\ng";
        assert_eq!(sanitize_display(hostile, 256), "abcde f g");
    }

    #[test]
    fn truncates_on_utf8_boundary() {
        let text = "溫度溫度";
        let cut = sanitize_display(text, 7);
        assert_eq!(cut, "溫度");
        assert!(cut.len() <= 7);
        assert_eq!(truncate_utf8("溫度", 4), "溫");
    }

    #[test]
    fn unterminated_escape_consumes_rest() {
        assert_eq!(sanitize_display("safe\u{1b}]0;never-ends", 64), "safe");
    }
}
