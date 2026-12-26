//! The keys a view names where they act (D-70): `j/k select · s sort`, each
//! key bright and its action beside it. A key that is pressed lights up, and
//! a click on its name presses it.

use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::color::Rgb;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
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
        let style = Style::new().fg(theme.accent).add_modifier(Modifier::BOLD);
        pen.names(names, style, None);
        if !action.is_empty() {
            pen.write(" ", theme.label_style());
            pen.action(names, action);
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

    /// The names in `names`, `h/l/←/→`: each is a button and lights up on
    /// its own, or with all of `cap`.
    fn names(&mut self, names: &str, style: Style, cap: Option<Rect>) {
        let light = Rgb::from(self.theme.accent);
        let between = style.patch(self.theme.muted_style());
        for (index, name) in split(names).into_iter().enumerate() {
            if index > 0 {
                self.write("/", between);
            }
            let area = self.write(name, style);
            if let Some(key) = key_named(name) {
                self.canvas.key(cap.unwrap_or(area), key, light);
                self.canvas.hit(area, Hit::Key(key));
            }
        }
    }

    /// What the keys do; where one key does it, this is its button too.
    fn action(&mut self, names: &str, action: &str) {
        let area = self.write(action, self.theme.label_style());
        if let [name] = split(names)[..]
            && let Some(key) = key_named(name)
        {
            self.canvas.hit(area, Hit::Key(key));
        }
    }
}

/// The columns [`Caps`] take for these keys and what they do, a blank on
/// each side.
pub(crate) fn caps_width(caps: &[(&str, &str)]) -> u16 {
    let widths = caps
        .iter()
        .map(|(keys, action)| saturate_u16(display_width(keys) + display_width(action)) + 3);
    let widths = widths.map(|width| width + GAP).sum::<u16>();
    if widths == 0 { 0 } else { widths - GAP + 2 }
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
        self.cap_of(keys, action, "");
    }

    /// [`cap`](Self::cap) with the `figure` it changes after the action.
    pub(crate) fn cap_of(&mut self, keys: &str, action: &str, figure: &str) {
        let cap = Rect::new(
            self.pen.x,
            self.pen.y,
            saturate_u16(display_width(keys)) + 2,
            1,
        );
        let words = display_width(action) + display_width(figure);
        let width = (cap.width + 1).saturating_add(saturate_u16(words));
        if self.pen.x.saturating_add(width) > self.right {
            return;
        }
        let theme = self.pen.theme;
        let style = Style::new()
            .fg(theme.accent)
            .bg(theme.raised.into())
            .add_modifier(Modifier::BOLD);
        self.pen.write(" ", style);
        self.pen.names(keys, style, Some(cap));
        self.pen.write(" ", style);
        self.pen.write(" ", theme.label_style());
        self.pen.action(keys, action);
        self.pen.write(figure, theme.text_style());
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
fn split(names: &str) -> Vec<&str> {
    if names == "/" {
        vec![names]
    } else {
        names.split('/').collect()
    }
}

/// The key a name on the screen stands for; none for `1–7`.
fn key_named(name: &str) -> Option<KeyCode> {
    Some(match name {
        "Space" => KeyCode::Char(' '),
        "Enter" => KeyCode::Enter,
        "Esc" => KeyCode::Esc,
        "Tab" => KeyCode::Tab,
        "↑" => KeyCode::Up,
        "↓" => KeyCode::Down,
        "←" => KeyCode::Left,
        "→" => KeyCode::Right,
        "PgUp" | "^U" => KeyCode::PageUp,
        "PgDn" | "^D" => KeyCode::PageDown,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "Del" => KeyCode::Delete,
        "F9" => KeyCode::F(9),
        _ => {
            let mut characters = name.chars();
            let only = characters.next().filter(|_| characters.next().is_none());
            return only.map(KeyCode::Char);
        }
    })
}
