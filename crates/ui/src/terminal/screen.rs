//! From a frame to the fewest bytes that show it.
//!
//! The screen remembers what the terminal shows and sends only the cells
//! and attributes that differ, between the marks of a synchronized update,
//! so a terminal that knows them shows the whole frame at once. A frame that
//! changed nothing sends nothing. What it remembers is what the terminal can
//! show of the frame ([`super::fit`]): a shade that is lost on it is no
//! change.

use std::borrow::Cow;

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use super::ability::Ability;
use super::fit::Fit;
use crate::stage::Frame;

/// Begin and end of a synchronized update; other terminals ignore the mode.
const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

/// The first of the eight bright colors, and of those of the palette that are
/// not the sixteen of a console.
const BRIGHT: u8 = 8;
const PALETTE: u8 = 16;

/// The attributes the terminal draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pen {
    fg: Color,
    bg: Color,
    modifier: Modifier,
}

impl Pen {
    const PLAIN: Self = Self {
        fg: Color::Reset,
        bg: Color::Reset,
        modifier: Modifier::empty(),
    };
}

/// What the terminal shows.
#[derive(Debug)]
pub(super) struct Screen {
    shown: Buffer,
    /// Whether the terminal really shows it: not after it was resized or
    /// something else may have written on it.
    known: bool,
    fit: Fit,
}

impl Screen {
    /// Of a terminal that can show so much.
    pub(super) fn new(ability: Ability) -> Self {
        Self {
            shown: Buffer::empty(Rect::ZERO),
            known: false,
            fit: Fit::new(ability),
        }
    }

    /// The next frame is sent whole.
    pub(super) const fn forget(&mut self) {
        self.known = false;
    }

    /// Appends to `out` what turns the screen into `frame`, the frame after
    /// the one it was given last.
    pub(super) fn update(&mut self, frame: &Frame, out: &mut Vec<u8>) {
        let start = out.len();
        let resized = self.shown.area != frame.area();
        let whole = resized || !self.known;
        if resized {
            self.shown = Buffer::empty(frame.area());
        }
        self.known = true;
        let mut encoder = Encoder {
            out,
            pen: Pen::PLAIN,
            at: None,
            start,
        };
        if resized {
            encoder.put(b"\x1b[m\x1b[2J");
        }
        let width = usize::from(frame.area().width).max(1);
        let rows = self.shown.content.chunks_mut(width).zip(frame.rows());
        for (y, (shown, (next, changed))) in (0_u16..).zip(rows) {
            if whole || changed {
                let next = next.iter().map(|cell| self.fit.cell(cell));
                update_row(y, shown, next, whole, &mut encoder);
            }
        }
        encoder.finish();
    }
}

/// Sends the cells of row `y` that differ from what is `shown`, all of them
/// when `whole`, and notes that they are shown now.
fn update_row<'a>(
    y: u16,
    shown: &mut [Cell],
    next: impl Iterator<Item = Cow<'a, Cell>>,
    whole: bool,
    encoder: &mut Encoder<'_>,
) {
    // Cells before this one lie under a wide character or were wiped by the
    // one they held.
    let mut covered = 0;
    let mut wiped = 0;
    for (index, (old, new)) in shown.iter_mut().zip(next).enumerate() {
        let new = new.as_ref();
        if index < covered {
            old.clone_from(new);
            continue;
        }
        let same = !whole && index >= wiped && same_cell(old, new);
        let columns = columns(new.symbol());
        covered = index + columns;
        if same {
            continue;
        }
        wiped = wiped.max(index + self::columns(old.symbol()).max(columns));
        if let Ok(x) = u16::try_from(index) {
            encoder.cell(x, y, new);
        }
        old.clone_from(new);
    }
}

/// Whether both cells look alike.
fn same_cell(left: &Cell, right: &Cell) -> bool {
    left.fg == right.fg
        && left.bg == right.bg
        && left.modifier == right.modifier
        && left.symbol() == right.symbol()
}

/// The columns `symbol` takes, at least one.
fn columns(symbol: &str) -> usize {
    if symbol.len() == 1 {
        1
    } else {
        symbol.width().max(1)
    }
}

/// Writes cells with as few cursor moves and attributes as it can.
struct Encoder<'a> {
    out: &'a mut Vec<u8>,
    pen: Pen,
    /// Where the next symbol would land, while that is certain.
    at: Option<(u16, u16)>,
    /// The bytes before the frame.
    start: usize,
}

impl Encoder<'_> {
    fn put(&mut self, bytes: &[u8]) {
        if self.out.len() == self.start {
            self.out.extend_from_slice(BEGIN);
        }
        self.out.extend_from_slice(bytes);
    }

    fn cell(&mut self, x: u16, y: u16, cell: &Cell) {
        self.move_to(x, y);
        self.take_pen(Pen {
            fg: cell.fg,
            bg: cell.bg,
            modifier: cell.modifier,
        });
        let symbol = cell.symbol();
        self.put(symbol.as_bytes());
        self.at = certain_columns(symbol).map(|columns| (x.saturating_add(columns), y));
    }

    fn move_to(&mut self, x: u16, y: u16) {
        match self.at {
            Some((at, row)) if row == y && at == x => return,
            Some((at, row)) if row == y && at < x => {
                self.put(b"\x1b[");
                if x - at > 1 {
                    self.number(x - at);
                }
                self.put(b"C");
            }
            _ => {
                self.put(b"\x1b[");
                self.number(y.saturating_add(1));
                self.put(b";");
                self.number(x.saturating_add(1));
                self.put(b"H");
            }
        }
        self.at = Some((x, y));
    }

    /// Sends only the attributes that differ from the present ones.
    fn take_pen(&mut self, wanted: Pen) {
        let mut from = self.pen;
        if wanted == from {
            return;
        }
        self.pen = wanted;
        self.put(b"\x1b[");
        if wanted != Pen::PLAIN {
            // To a console a bright color is a dim one in bold, so it only
            // ends with everything else.
            if matches!(from.fg, Color::Indexed(BRIGHT..PALETTE)) {
                self.code(0);
                from = Pen::PLAIN;
            }
            self.modifiers(from.modifier, wanted.modifier);
            if from.fg != wanted.fg {
                self.color(wanted.fg, 30);
            }
            if from.bg != wanted.bg {
                self.color(wanted.bg, 40);
            }
        }
        self.put(b"m");
    }

    fn modifiers(&mut self, from: Modifier, to: Modifier) {
        let weight = Modifier::BOLD | Modifier::DIM;
        let lost = from - to;
        let mut gained = to - from;
        if lost.intersects(weight) {
            // One code ends both, so a weight that stays is set again.
            self.code(22);
            gained |= to & weight;
        }
        for (modifier, on, off) in [
            (Modifier::BOLD, 1, None),
            (Modifier::DIM, 2, None),
            (Modifier::UNDERLINED, 4, Some(24)),
            (Modifier::REVERSED, 7, Some(27)),
        ] {
            if gained.contains(modifier) {
                self.code(on);
            } else if let Some(off) = off
                && lost.contains(modifier)
            {
                self.code(off);
            }
        }
    }

    /// Adds one parameter to the sequence that was begun.
    fn code(&mut self, code: u8) {
        if self.out.last() != Some(&b'[') {
            self.out.push(b';');
        }
        self.number(u16::from(code));
    }

    /// `base` is 30 for text and 40 for the background. A color without a
    /// number stands for the terminal's own.
    fn color(&mut self, color: Color, base: u8) {
        match color {
            Color::Rgb(red, green, blue) => {
                for code in [base + 8, 2, red, green, blue] {
                    self.code(code);
                }
            }
            Color::Indexed(number @ 0..BRIGHT) => self.code(base + number),
            Color::Indexed(number @ BRIGHT..PALETTE) => self.code(base + 60 + number - BRIGHT),
            Color::Indexed(number) => {
                for code in [base + 8, 5, number] {
                    self.code(code);
                }
            }
            _ => self.code(base + 9),
        }
    }

    /// Appends the decimal digits of `value`.
    fn number(&mut self, value: u16) {
        let mut left = value;
        let mut digits = [0; 5];
        let mut count = 0;
        for digit in digits.iter_mut().rev() {
            // The rest of a division by ten is one digit.
            *digit = b'0' + u8::try_from(left % 10).unwrap_or(0);
            left /= 10;
            count += 1;
            if left == 0 {
                break;
            }
        }
        self.out
            .extend_from_slice(digits.get(digits.len() - count..).unwrap_or_default());
    }

    /// Ends the frame, if it holds anything, with a plain pen.
    fn finish(mut self) {
        if self.out.len() == self.start {
            return;
        }
        self.take_pen(Pen::PLAIN);
        self.put(END);
    }
}

/// Columns the cursor moves by after `symbol`, where every terminal agrees.
/// Emoji and other symbols of disputed width give `None`, and the next cell
/// is addressed from scratch, so a disagreement never shifts a row.
fn certain_columns(symbol: &str) -> Option<u16> {
    let mut characters = symbol.chars();
    let first = characters.next()?;
    if characters.next().is_some() {
        return None;
    }
    match first {
        ' '..='~' | '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}' => Some(1),
        '\u{3000}'..='\u{303e}'
        | '\u{3041}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{ff01}'..='\u{ff60}' => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::ability::{Colors, Glyphs};
    use super::*;
    use ratatui::style::Style;

    fn frame(rows: &[&str]) -> Buffer {
        Buffer::with_lines(rows.iter().copied())
    }

    fn sent(screen: &mut Screen, frame: &Buffer) -> String {
        let mut out = Vec::new();
        screen.update(&Frame::of(frame), &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn only_what_changed_is_sent_in_one_synchronized_write() {
        let mut screen = Screen::new(Ability::FULL);
        let first = sent(&mut screen, &frame(&["abc", "def"]));
        assert_eq!(
            first,
            "\u{1b}[?2026h\u{1b}[m\u{1b}[2J\u{1b}[1;1Habc\u{1b}[2;1Hdef\u{1b}[?2026l"
        );
        assert_eq!(sent(&mut screen, &frame(&["abc", "def"])), "");
        assert_eq!(
            sent(&mut screen, &frame(&["aXc", "def"])),
            "\u{1b}[?2026h\u{1b}[1;2HX\u{1b}[?2026l"
        );
        screen.forget();
        assert_eq!(
            sent(&mut screen, &frame(&["aXc", "def"])),
            "\u{1b}[?2026h\u{1b}[1;1HaXc\u{1b}[2;1Hdef\u{1b}[?2026l"
        );
    }

    #[test]
    fn attributes_are_sent_once_and_never_left_behind() {
        let mut screen = Screen::new(Ability::FULL);
        sent(&mut screen, &frame(&["     "]));
        let mut next = frame(&["ab cd"]);
        let red = Style::new().fg(Color::Rgb(200, 0, 1));
        next.set_style(Rect::new(0, 0, 2, 1), red.add_modifier(Modifier::BOLD));
        next.set_style(Rect::new(3, 0, 2, 1), red);
        assert_eq!(
            sent(&mut screen, &next),
            "\u{1b}[?2026h\u{1b}[1;1H\u{1b}[1;38;2;200;0;1mab\u{1b}[C\u{1b}[22mcd\u{1b}[m\u{1b}[?2026l"
        );
    }

    /// On a console a bright color is a bold one, and what comes after it
    /// must not stay bold.
    #[test]
    fn a_console_gets_its_own_colors() {
        let mut screen = Screen::new(Ability {
            colors: Colors::Sixteen,
            glyphs: Glyphs::Console,
            has_clipboard: false,
        });
        let mut next = frame(&["▆▆x "]);
        next.set_style(Rect::new(0, 0, 1, 1), Color::Rgb(90, 200, 120));
        next.set_style(Rect::new(1, 0, 1, 1), Color::Rgb(37, 43, 64));
        next.set_style(Rect::new(2, 0, 2, 1), Color::Rgb(158, 167, 194));
        assert_eq!(
            sent(&mut screen, &next),
            "\u{1b}[?2026h\u{1b}[m\u{1b}[2J\u{1b}[1;1H\u{1b}[92;40m█\u{1b}[0;90;40m░\
             \u{1b}[0;37;40mx \u{1b}[m\u{1b}[?2026l"
        );
        // A shade that is lost on it changes nothing.
        next.set_style(Rect::new(0, 0, 1, 1), Color::Rgb(94, 204, 124));
        assert_eq!(sent(&mut screen, &next), "");
    }

    /// A wide character covers the cell after it; once it goes, that cell is
    /// sent again although it did not change.
    #[test]
    fn wide_characters_leave_no_halves() {
        let mut screen = Screen::new(Ability::FULL);
        sent(&mut screen, &frame(&["電 x"]));
        assert_eq!(
            sent(&mut screen, &frame(&["a  x"])),
            "\u{1b}[?2026h\u{1b}[1;1Ha \u{1b}[?2026l"
        );
        assert_eq!(
            sent(&mut screen, &frame(&["電 x"])),
            "\u{1b}[?2026h\u{1b}[1;1H電\u{1b}[?2026l"
        );
    }
}
