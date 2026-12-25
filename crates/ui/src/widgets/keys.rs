//! The keys a view names where they act (D-70): `j/k select · s sort`, each
//! key bright and its action beside it. A key that is pressed lights up.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::color::Rgb;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;

/// Between two items of `key action`.
const BETWEEN: &str = " · ";
/// Blanks between two caps.
const GAP: u16 = 3;

/// The columns [`draw_keys`] takes for `keys`, a blank on each side.
pub(crate) fn keys_width(keys: &str) -> u16 {
    if keys.is_empty() {
        0
    } else {
        saturate_u16(display_width(keys)) + 2
    }
}

/// Writes `keys`, `key action` items joined by ` · `, from column `x` of row
/// `y` on, one blank before them.
pub(crate) fn draw_keys(
    canvas: &mut Canvas<'_>,
    (x, y): (u16, u16),
    keys: &str,
    theme: &ThemePalette,
) {
    let mut pen = Pen {
        canvas,
        x: x.saturating_add(1),
        y,
        theme,
    };
    for (index, item) in keys.split(BETWEEN).enumerate() {
        if index > 0 {
            pen.write(BETWEEN, theme.muted_style());
        }
        let (names, action) = item.split_once(' ').unwrap_or((item, ""));
        pen.keys(names);
        if !action.is_empty() {
            pen.write(" ", theme.label_style());
            pen.write(action, theme.label_style());
        }
    }
}

struct Pen<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    x: u16,
    y: u16,
    theme: &'a ThemePalette,
}

impl Pen<'_, '_> {
    fn write(&mut self, text: &str, style: Style) -> Rect {
        let width = saturate_u16(display_width(text));
        let area = Rect::new(self.x, self.y, width, 1).intersection(self.canvas.area());
        self.canvas
            .buffer_mut()
            .set_stringn(self.x, self.y, text, usize::from(area.width), style);
        self.x = self.x.saturating_add(width);
        area
    }

    /// Names of keys that do the same, each lit on its own.
    fn keys(&mut self, keys: &str) {
        let style = Style::new()
            .fg(self.theme.accent)
            .add_modifier(Modifier::BOLD);
        for (index, name) in names(keys).into_iter().enumerate() {
            if index > 0 {
                self.write("/", self.theme.muted_style());
            }
            let area = self.write(name, style);
            self.canvas.key(area, name, Rgb::from(self.theme.accent));
        }
    }
}

/// Key caps along a row: each key on a cap of its own, what it does after
/// it.
pub(crate) struct Caps<'a, 'b> {
    pen: Pen<'a, 'b>,
    right: u16,
}

impl<'a, 'b> Caps<'a, 'b> {
    /// Caps from the left end of the row `area` on.
    pub(crate) const fn new(
        canvas: &'a mut Canvas<'b>,
        area: Rect,
        theme: &'a ThemePalette,
    ) -> Self {
        Self {
            pen: Pen {
                canvas,
                x: area.x + 1,
                y: area.y,
                theme,
            },
            right: area.x + area.width,
        }
    }

    /// The next key and what it does, if there is room for both.
    pub(crate) fn cap(&mut self, keys: &str, action: &str) {
        let width = saturate_u16(display_width(keys) + display_width(action)) + 3;
        if self.pen.x.saturating_add(width) > self.right {
            return;
        }
        let theme = self.pen.theme;
        let style = Style::new()
            .fg(theme.accent)
            .bg(theme.raised.into())
            .add_modifier(Modifier::BOLD);
        let cap = self.pen.write(&format!(" {keys} "), style);
        for name in names(keys) {
            self.pen.canvas.key(cap, name, Rgb::from(theme.accent));
        }
        self.pen.write(&format!(" {action}"), theme.label_style());
        self.gap();
    }

    /// Text right after the last action.
    pub(crate) fn text(&mut self, text: &str, style: Style) {
        self.pen.x = self.pen.x.saturating_sub(GAP);
        self.pen.write(text, style);
        self.gap();
    }

    /// The blanks between two caps.
    pub(crate) const fn gap(&mut self) {
        self.pen.x = self.pen.x.saturating_add(GAP);
    }
}

/// The names in `h/l/←/→`, or a slash that is the key itself.
fn names(keys: &str) -> Vec<&str> {
    if keys == "/" {
        vec![keys]
    } else {
        keys.split('/').collect()
    }
}

/// The name a key has on the screen; none for one that is named nowhere.
pub(crate) fn key_name(key: &KeyEvent) -> Option<String> {
    let name = match key.code {
        KeyCode::Char(' ') => "Space",
        KeyCode::Char(character) => return Some(character.to_string()),
        KeyCode::F(number) => return Some(format!("F{number}")),
        KeyCode::Enter => "Enter",
        KeyCode::Esc => "Esc",
        KeyCode::Tab | KeyCode::BackTab => "Tab",
        KeyCode::Up => "↑",
        KeyCode::Down => "↓",
        KeyCode::Left => "←",
        KeyCode::Right => "→",
        KeyCode::PageUp => "PgUp",
        KeyCode::PageDown => "PgDn",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::Delete => "Del",
        _ => return None,
    };
    Some(name.to_owned())
}
