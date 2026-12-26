use dgxtop_core::view::MemoryHolder;

use super::*;
use crate::theme::ThemePalette;

const LEVEL: Rgb = Rgb(90, 200, 120);

fn fit(colors: Colors, glyphs: Glyphs) -> Fit {
    Fit::new(Ability {
        colors,
        glyphs,
        has_clipboard: true,
    })
}

fn cell(symbol: &'static str, fg: impl Into<Color>, bg: impl Into<Color>) -> Cell {
    let mut cell = Cell::new(symbol);
    cell.set_fg(fg.into()).set_bg(bg.into());
    cell
}

/// The symbol and both colors of what `it` becomes.
fn fitted(fit: &mut Fit, it: &Cell) -> (String, Color, Color) {
    let it = fit.cell(it);
    (it.symbol().to_owned(), it.fg, it.bg)
}

#[test]
fn a_terminal_that_can_show_everything_gets_it_as_it_is() {
    let whole = cell("▟", LEVEL, Rgb(1, 2, 3));
    let mut fit = fit(Colors::Any, Glyphs::All);
    assert!(matches!(fit.cell(&whole), Cow::Borrowed(_)));
}

/// What is filled of a bar can be told from the rest of it without a color.
#[test]
fn a_bar_reads_the_same_wherever_it_is_shown() {
    let theme = ThemePalette::dark();
    let bar = [
        cell(BAR_CELL, LEVEL, theme.surface),
        cell(BAR_CELL, theme.track, theme.surface),
    ];
    for (colors, glyphs, expected) in [
        (Colors::Sixteen, Glyphs::Console, "█░"),
        (Colors::Sixteen, Glyphs::Ascii, "#."),
        (Colors::None, Glyphs::Ascii, "#."),
        (Colors::None, Glyphs::All, "▆░"),
        (Colors::Any, Glyphs::Ascii, "#."),
    ] {
        let mut fit = fit(colors, glyphs);
        let shown = bar.each_ref().map(|it| fitted(&mut fit, it).0).concat();
        assert_eq!(shown, expected, "{colors:?} {glyphs:?}");
    }
    let mut console = fit(Colors::Sixteen, Glyphs::Console);
    let (_, ink, ground) = fitted(&mut console, &bar[0]);
    assert_eq!((ink, ground), (Color::Indexed(10), Color::Indexed(0)));
}

/// Whoever holds the RAM has a color of its own among sixteen as well.
#[test]
fn the_holders_of_the_ram_are_told_from_each_other() {
    let theme = ThemePalette::dark();
    let mut console = fit(Colors::Sixteen, Glyphs::Console);
    let inks = [
        MemoryHolder::Kernel,
        MemoryHolder::Devices,
        MemoryHolder::Programs,
        MemoryHolder::Shared,
        MemoryHolder::Cache,
    ]
    .map(|holder| {
        let bar = cell(BAR_CELL, theme.memory_holder_color(holder), theme.surface);
        let (symbol, ink, _) = fitted(&mut console, &bar);
        assert_eq!(symbol, "█", "{holder:?}");
        ink
    });
    assert_eq!(inks, [13, 11, 12, 14, 7].map(Color::Indexed));
}

/// The top of a column, a cell of two parts, and one whose lower half alone
/// is dark.
#[test]
fn a_column_keeps_its_height() {
    let surface = ThemePalette::dark().surface;
    let blue = Rgb(30, 107, 152);
    let mut console = fit(Colors::Sixteen, Glyphs::Console);
    let mut any = fit(Colors::Sixteen, Glyphs::All);
    for (it, on_console, on_any) in [
        (cell("▂", LEVEL, surface), "░", "▂"),
        (cell("▅", LEVEL, surface), "▒", "▅"),
        (cell("▇", LEVEL, surface), "█", "▇"),
        (cell("▃", LEVEL, blue), "█", "▃"),
        (cell("▄", LEVEL.mix(surface, 0.5), LEVEL), "█", "█"),
        (cell("▀", surface, LEVEL), "▒", "▄"),
        (cell("▀", surface, surface), " ", " "),
    ] {
        assert_eq!(fitted(&mut console, &it).0, on_console, "{it:?}");
        assert_eq!(fitted(&mut any, &it).0, on_any, "{it:?}");
    }
}

/// The chosen row stands out, and its text can be read on it.
#[test]
fn what_is_chosen_stays_marked() {
    let theme = ThemePalette::dark();
    let light = theme.surface.mix(theme.primary.into(), 0.34);
    let row = cell("a", theme.text, light);
    let mut console = fit(Colors::Sixteen, Glyphs::Console);
    let (_, ink, behind) = fitted(&mut console, &row);
    assert_eq!((ink, behind), (Color::Indexed(15), Color::Indexed(4)));
    let mut plain = fit(Colors::None, Glyphs::Ascii);
    let shown = plain.cell(&row).into_owned();
    assert!(shown.modifier.contains(Modifier::REVERSED));
    assert_eq!((shown.fg, shown.bg), (Color::Reset, Color::Reset));
    let other = cell("a", theme.text_muted, theme.surface);
    assert_eq!(plain.cell(&other).modifier, Modifier::DIM);
}

/// Every character has a column of its own before and after.
#[test]
fn letters_a_terminal_lacks_become_ones_it_has() {
    let shown = |glyphs: Glyphs, text: &'static [&'static str]| {
        let mut fit = fit(Colors::Any, glyphs);
        let cells = text.iter().map(|it| cell(it, LEVEL, Rgb(1, 2, 3)));
        let shown = cells.map(|it| fitted(&mut fit, &it).0);
        shown.collect::<String>()
    };
    let text = &["╭", "─", "4", "5", "°", "é", "電", "✓", "…", "⢱"];
    assert_eq!(shown(Glyphs::Ascii, text), "+-45 ??+~|");
    assert_eq!(shown(Glyphs::Console, text), "┌─45°é?+~|");
}
