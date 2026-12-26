//! A frame in what its terminal can show (D-185).
//!
//! The interface is drawn for any color and every character. Where a
//! terminal has fewer, each cell becomes what says the same there: a color
//! the nearest one, a block the shade that fills as much, a line the letter
//! that looks like it. Where few colors are left, what differed by its
//! shade alone differs by its character. Nothing that draws knows of it.

mod colors;
mod glyphs;

use std::borrow::Cow;
use std::collections::HashMap;

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier};

use super::ability::{Ability, Colors, Glyphs};
use crate::color::Rgb;
use crate::scene::BAR_CELL;

/// Colors that are remembered; a light that glides has many.
const MOST_COLORS: usize = 4096;

#[derive(Debug)]
pub(crate) struct Fit {
    ability: Ability,
    /// What the nearest of 256 colors was: looking for it takes a while.
    nearest: HashMap<Rgb, u8>,
}

impl Fit {
    pub(crate) fn new(ability: Ability) -> Self {
        Self {
            ability,
            nearest: HashMap::new(),
        }
    }

    /// `cell` as the terminal can show it.
    pub(crate) fn cell<'a>(&mut self, cell: &'a Cell) -> Cow<'a, Cell> {
        let Ability { colors, glyphs, .. } = self.ability;
        if colors == Colors::Any && glyphs == Glyphs::All {
            return Cow::Borrowed(cell);
        }
        let mut fitted = cell.clone();
        let is_shaded = colors <= Colors::Sixteen || glyphs != Glyphs::All;
        let is_block = is_shaded && fill(&mut fitted, self.ability);
        if !is_block && let Some(symbol) = glyphs::plain(cell.symbol(), glyphs) {
            fitted.set_symbol(symbol);
        }
        match colors {
            Colors::Any => {}
            Colors::Palette => {
                fitted.fg = self.of_palette(fitted.fg);
                fitted.bg = self.of_palette(fitted.bg);
            }
            Colors::Sixteen => take_sixteen(&mut fitted, is_block),
            Colors::None => take_none(&mut fitted, is_block),
        }
        Cow::Owned(fitted)
    }

    fn of_palette(&mut self, color: Color) -> Color {
        let Color::Rgb(red, green, blue) = color else {
            return color;
        };
        if self.nearest.len() >= MOST_COLORS {
            self.nearest.clear();
        }
        let color = Rgb(red, green, blue);
        let nearest = self.nearest.entry(color);
        Color::Indexed(*nearest.or_insert_with(|| colors::of_palette(color)))
    }
}

/// Whether `color` stands out from the ground, or in a bar from its track.
fn is_lit(color: Color, is_bar: bool) -> bool {
    matches!(color, Color::Rgb(red, green, blue)
        if colors::is_lit(Rgb(red, green, blue), is_bar))
}

/// Turns a cell filled with one color or two into one that tells what is
/// filled by its character; whether it was such a cell.
fn fill(cell: &mut Cell, Ability { colors, glyphs, .. }: Ability) -> bool {
    let Some((front, rest)) = glyphs::block(cell.symbol()) else {
        return false;
    };
    let is_bar = cell.symbol() == BAR_CELL;
    let is_named = colors == Colors::Sixteen && colors::is_named(cell.fg.into());
    let is_front = is_named || is_lit(cell.fg, is_bar) || front == 8;
    let is_behind = is_lit(cell.bg, false);
    let alike = colors == Colors::None || hue(cell.fg) == hue(cell.bg);
    let (eighths, symbol) = match (is_front, is_behind) {
        // A bar is as high as its track, and only the track is shaded.
        (true, false) if is_bar && glyphs != Glyphs::All => (8, None),
        (true, false) => (front, None),
        (false, false) if is_bar => {
            cell.set_symbol(glyphs::track(glyphs));
            return true;
        }
        (false, false) => (0, Some(" ")),
        (false, true) => {
            std::mem::swap(&mut cell.fg, &mut cell.bg);
            (8 - front, Some(rest))
        }
        (true, true) if alike || glyphs != Glyphs::All => {
            if front < 4 {
                std::mem::swap(&mut cell.fg, &mut cell.bg);
            }
            cell.bg = Color::Reset;
            (8, Some("█"))
        }
        (true, true) => return true,
    };
    if glyphs == Glyphs::All {
        if let Some(symbol) = symbol {
            cell.set_symbol(symbol);
        }
    } else {
        cell.set_symbol(glyphs::filled(eighths, glyphs));
    }
    true
}

/// The hue `color` has among sixteen colors.
fn hue(color: Color) -> u8 {
    colors::of_sixteen(color.into()) % colors::FIRST_BRIGHT
}

/// Gives `cell` two of a console's sixteen colors. What is behind a text is
/// one of eight, and the text on it black or white.
fn take_sixteen(cell: &mut Cell, is_block: bool) {
    if is_lit(cell.bg, false) {
        let behind = colors::behind(cell.bg.into());
        cell.bg = Color::Indexed(behind);
        if !is_block {
            // Red, blue and magenta are dark. In bold black is a gray.
            if matches!(behind, 1 | 4 | 5) {
                cell.fg = Color::Indexed(colors::WHITE_OF_SIXTEEN);
            } else {
                cell.fg = Color::Indexed(colors::BLACK);
                cell.modifier.remove(Modifier::BOLD);
            }
            return;
        }
    } else {
        cell.bg = Color::Indexed(colors::BLACK);
    }
    if let Color::Rgb(red, green, blue) = cell.fg {
        let color = Rgb(red, green, blue);
        cell.fg = Color::Indexed(if is_block {
            colors::of_filling(color)
        } else {
            colors::of_sixteen(color)
        });
    }
}

/// Takes the colors of `cell`: what was behind a text to show that it is
/// chosen turns it over, and what was set back is dim.
fn take_none(cell: &mut Cell, is_block: bool) {
    let is_dim = matches!(cell.fg, Color::Rgb(red, green, blue)
        if colors::is_dim(Rgb(red, green, blue)));
    if is_lit(cell.bg, false) {
        cell.modifier.insert(Modifier::REVERSED);
    } else if is_dim && (!is_block || !is_lit(cell.fg, false)) {
        cell.modifier.insert(Modifier::DIM);
    }
    cell.fg = Color::Reset;
    cell.bg = Color::Reset;
}

#[cfg(test)]
mod tests;
