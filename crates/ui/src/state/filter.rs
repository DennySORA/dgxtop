//! What a list is filtered by: the text and the cursor in it. The list
//! narrows while it is typed.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dgxtop_core::commands::MAX_FILTER_BYTES;

/// The text and a cursor that stands between two of its characters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FilterText {
    text: String,
    cursor: usize,
}

impl FilterText {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Puts the cursor behind the last character.
    pub(crate) const fn go_to_end(&mut self) {
        self.cursor = self.text.len();
    }

    /// The text before the cursor and after it.
    pub(crate) fn halves(&self) -> (&str, &str) {
        self.text
            .split_at_checked(self.cursor)
            .unwrap_or((&self.text, ""))
    }

    /// Does what `key` means while typing; whether it means anything.
    /// Readline's keys stand in for the arrows, Home and End on a keyboard
    /// without them.
    pub(crate) fn key(&mut self, key: &KeyEvent) -> bool {
        let control = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match (key.code, control) {
            (KeyCode::Left, _) | (KeyCode::Char('b'), true) => self.cursor -= self.before(),
            (KeyCode::Right, _) | (KeyCode::Char('f'), true) => self.cursor += self.after(),
            (KeyCode::Home, _) | (KeyCode::Char('a'), true) => self.cursor = 0,
            (KeyCode::End, _) | (KeyCode::Char('e'), true) => self.cursor = self.text.len(),
            (KeyCode::Backspace, _) if self.before() > 0 => {
                self.cursor -= self.before();
                self.text.remove(self.cursor);
            }
            (KeyCode::Delete, _) if self.after() > 0 => {
                self.text.remove(self.cursor);
            }
            (KeyCode::Char(character), false) => self.insert(character),
            _ => return false,
        }
        true
    }

    /// Types `text`: what is not a character, or no longer fits, is left
    /// out.
    pub(crate) fn paste(&mut self, text: &str) {
        for character in text.chars() {
            self.insert(character);
        }
    }

    fn insert(&mut self, character: char) {
        let fits = self.text.len() + character.len_utf8() <= MAX_FILTER_BYTES;
        if fits && !character.is_control() {
            self.text.insert(self.cursor, character);
            self.cursor += character.len_utf8();
        }
    }

    /// Bytes of the character before the cursor.
    fn before(&self) -> usize {
        let last = self.halves().0.chars().next_back();
        last.map_or(0, char::len_utf8)
    }

    /// Bytes of the character after the cursor.
    fn after(&self) -> usize {
        let next = self.halves().1.chars().next();
        next.map_or(0, char::len_utf8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> FilterText {
        let mut filter = FilterText::default();
        filter.paste(text);
        filter
    }

    fn press(edit: &mut FilterText, codes: &[KeyCode]) {
        for code in codes {
            edit.key(&KeyEvent::from(*code));
        }
    }

    #[test]
    fn keys_edit_whole_characters() {
        let mut edit = typed("py");
        press(
            &mut edit,
            &[KeyCode::Char('溫'), KeyCode::Left, KeyCode::Char('x')],
        );
        assert_eq!(edit.halves(), ("pyx", "溫"));
        press(&mut edit, &[KeyCode::End, KeyCode::Backspace]);
        assert_eq!(edit.halves(), ("pyx", ""));
        press(&mut edit, &[KeyCode::Home, KeyCode::Delete, KeyCode::Right]);
        assert_eq!(edit.halves(), ("y", "x"));
        edit.key(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(!edit.key(&KeyEvent::from(KeyCode::Backspace)));
        press(&mut edit, &[KeyCode::Left]);
        assert_eq!(edit.halves(), ("", "yx"));
    }

    #[test]
    fn a_filter_ends_at_its_limit_and_takes_no_control_characters() {
        let mut edit = typed(&"溫".repeat(200));
        assert_eq!(edit.text().len(), MAX_FILTER_BYTES - 1);
        edit.paste("溫\u{1b}\nab");
        assert_eq!(edit.text().len(), MAX_FILTER_BYTES);
        assert_eq!(edit.halves().0.chars().next_back(), Some('a'));
    }
}
