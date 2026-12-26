//! What the terminal can show (D-185): how many colors, and which characters.
//!
//! The variables of the environment say little of it. `sudo` and `ssh` drop
//! `COLORTERM`, `LANG` tells what the programs of a machine write and not
//! what the terminal at the other end reads, and a serial line says `vt220`
//! whoever sits there. So the terminal itself is asked first
//! ([`super::probe`]), and they fill in what it does not answer.

/// How many colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Colors {
    /// None at all: what differs says so by its character.
    None,
    /// The eight of a console, each also bright.
    Sixteen,
    /// The 256 of the xterm palette.
    Palette,
    /// Any, in 24 bits.
    Any,
}

/// Which characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Glyphs {
    /// Every one that dgxtop draws with.
    All,
    /// What the fonts of a text console have: 256 characters in the
    /// kernel's own, few more in those of the distributions.
    Console,
    /// Those on a keyboard: the terminal reads another encoding, or gives
    /// lines and blocks two columns.
    Ascii,
}

/// What the terminal answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Answers {
    /// It answered anything.
    pub is_there: bool,
    /// The columns that the two letters of the test took.
    pub width: Option<u16>,
    /// Its columns and rows.
    pub size: Option<(u16, u16)>,
    /// How it names itself: a kind and a version.
    pub name: Vec<u16>,
    /// Whether it took a 24-bit color as it was.
    pub takes_any_color: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ability {
    pub colors: Colors,
    pub glyphs: Glyphs,
    /// A copied text can reach the clipboard.
    pub has_clipboard: bool,
}

/// How GNU screen, tmux, mosh and the Terminal of macOS name themselves.
const SCREEN: u16 = 83;
const TMUX: u16 = 84;
const MOSH: [u16; 2] = [1, 10];
const MACOS: [u16; 2] = [1, 95];
/// Terminals from before there were more than 16 colors.
const OLD: [&str; 9] = [
    "vt1", "vt2", "vt3", "vt4", "vt5", "ansi", "cons25", "cygwin", "sun",
];

impl Ability {
    /// Everything: what the interface is drawn for.
    #[cfg(test)]
    pub(crate) const FULL: Self = Self {
        colors: Colors::Any,
        glyphs: Glyphs::All,
        has_clipboard: true,
    };

    /// What follows from the variables of the environment and from what the
    /// terminal answered.
    pub(super) fn of(variable: impl Fn(&str) -> Option<String>, answers: &Answers) -> Self {
        let variable = |name: &str| variable(name).unwrap_or_default();
        let term = variable("TERM");
        let is_console = term.starts_with("linux");
        let is_utf8 = answers
            .width
            .map_or_else(|| is_utf8(&variable), |columns| columns == 2);
        Self {
            colors: colors(&variable, &term, answers),
            glyphs: match (is_utf8, is_console) {
                (false, _) => Glyphs::Ascii,
                (true, true) => Glyphs::Console,
                (true, false) => Glyphs::All,
            },
            has_clipboard: !is_console && !is_old(&term),
        }
    }

    /// Whether shades of light are lost on it.
    pub(crate) const fn is_plain(self) -> bool {
        !matches!(self.colors, Colors::Any)
    }
}

/// Whether the terminal has to be asked if it takes 24-bit colors.
pub(super) fn is_color_open(variable: impl Fn(&str) -> Option<String>, answers: &Answers) -> bool {
    let sure = Answers {
        takes_any_color: Some(true),
        ..answers.clone()
    };
    let unsure = Answers {
        takes_any_color: Some(false),
        ..answers.clone()
    };
    answers.is_there && Ability::of(&variable, &sure) != Ability::of(&variable, &unsure)
}

/// Whether the programs here write UTF-8.
pub(crate) fn is_utf8(variable: &impl Fn(&str) -> String) -> bool {
    let names = ["LC_ALL", "LC_CTYPE", "LANG"];
    let locale = names.map(variable).into_iter().find(|it| !it.is_empty());
    let locale = locale.unwrap_or_default().to_lowercase();
    locale.contains("utf-8") || locale.contains("utf8")
}

fn is_old(term: &str) -> bool {
    OLD.iter().any(|old| term.starts_with(old))
}

fn colors(variable: &impl Fn(&str) -> String, term: &str, answers: &Answers) -> Colors {
    let is_set = |name: &str| !variable(name).is_empty();
    // <https://no-color.org>, and terminals known to have none.
    if is_set("NO_COLOR") || term.ends_with("-mono") || term.ends_with("-m") {
        return Colors::None;
    }
    if term.starts_with("linux") {
        return Colors::Sixteen;
    }
    let kind = answers.name.first().copied();
    // `COLORTERM` in GNU screen is that of the terminal it was started in.
    let says_screen = term.starts_with("screen") && !is_set("TMUX") && kind != Some(TMUX);
    if kind == Some(SCREEN) || is_set("STY") || says_screen {
        return Colors::Palette;
    }
    let says_any = matches!(variable("COLORTERM").as_str(), "truecolor" | "24bit");
    if says_any || answers.takes_any_color == Some(true) {
        return Colors::Any;
    }
    // An old one takes the numbers of a richer color for a blinking text.
    if is_old(term) {
        return Colors::Sixteen;
    }
    let is_limited = [MOSH, MACOS].iter().any(|it| answers.name.starts_with(it));
    if is_limited || answers.takes_any_color == Some(false) {
        return Colors::Palette;
    }
    if answers.is_there {
        return Colors::Any;
    }
    if term.contains("256color") {
        Colors::Palette
    } else {
        Colors::Sixteen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ability(variables: &[(&str, &str)], answers: &Answers) -> (Colors, Glyphs) {
        let variable = |name: &str| {
            let found = variables.iter().find(|(it, _)| *it == name);
            found.map(|(_, value)| (*value).to_owned())
        };
        let ability = Ability::of(variable, answers);
        (ability.colors, ability.glyphs)
    }

    fn answered(width: u16, name: &[u16], takes_any_color: Option<bool>) -> Answers {
        Answers {
            is_there: true,
            width: Some(width),
            size: Some((80, 24)),
            name: name.to_vec(),
            takes_any_color,
        }
    }

    /// What a terminal answers counts for more than what the variables say
    /// of it.
    #[test]
    fn each_terminal_gets_what_it_can_show() {
        let modern = answered(2, &[41, 354, 0], None);
        for (what, variables, answers, expected) in [
            (
                "a window, through sudo",
                vec![("TERM", "xterm-256color")],
                modern.clone(),
                (Colors::Any, Glyphs::All),
            ),
            (
                "the same on a machine without a locale",
                vec![("TERM", "xterm-256color"), ("LANG", "C")],
                modern.clone(),
                (Colors::Any, Glyphs::All),
            ),
            (
                "tmux that calls itself screen",
                vec![("TERM", "screen-256color")],
                answered(2, &[84, 0, 0], None),
                (Colors::Any, Glyphs::All),
            ),
            (
                "GNU screen in a window with all colors",
                vec![("TERM", "screen"), ("COLORTERM", "truecolor")],
                answered(2, &[83, 50000, 0], None),
                (Colors::Palette, Glyphs::All),
            ),
            (
                "the Terminal of macOS over ssh",
                vec![("TERM", "xterm-256color")],
                answered(2, &[1, 95, 0], None),
                (Colors::Palette, Glyphs::All),
            ),
            (
                "one that turned the color into another",
                vec![("TERM", "xterm")],
                answered(2, &[41, 300, 0], Some(false)),
                (Colors::Palette, Glyphs::All),
            ),
            (
                "the machine's own console",
                vec![("TERM", "linux"), ("LANG", "en_US.UTF-8")],
                answered(2, &[], None),
                (Colors::Sixteen, Glyphs::Console),
            ),
            (
                "a serial line with a window at its other end",
                vec![("TERM", "vt220")],
                answered(2, &[65, 7600, 1], Some(true)),
                (Colors::Any, Glyphs::All),
            ),
            (
                "a serial line with an old terminal",
                vec![("TERM", "vt220"), ("LANG", "en_US.UTF-8")],
                answered(5, &[1, 10, 0], None),
                (Colors::Sixteen, Glyphs::Ascii),
            ),
            (
                "one that gives lines and blocks two columns",
                vec![("TERM", "xterm-256color")],
                answered(4, &[41, 354, 0], None),
                (Colors::Any, Glyphs::Ascii),
            ),
            (
                "one that answers nothing",
                vec![("TERM", "xterm-256color"), ("LANG", "C.UTF-8")],
                Answers::default(),
                (Colors::Palette, Glyphs::All),
            ),
            (
                "an old one that answers nothing",
                vec![("TERM", "vt100"), ("LANG", "C")],
                Answers::default(),
                (Colors::Sixteen, Glyphs::Ascii),
            ),
            (
                "somebody who wants no colors",
                vec![("TERM", "xterm-256color"), ("NO_COLOR", "1")],
                modern,
                (Colors::None, Glyphs::All),
            ),
        ] {
            assert_eq!(ability(&variables, &answers), expected, "{what}");
        }
    }

    #[test]
    fn a_color_is_only_tried_where_that_decides_anything() {
        let answers = answered(2, &[41, 354, 0], None);
        let open = |variables: &[(&str, &str)], answers: &Answers| {
            let variable = |name: &str| {
                let found = variables.iter().find(|(it, _)| *it == name);
                found.map(|(_, value)| (*value).to_owned())
            };
            is_color_open(variable, answers)
        };
        assert!(open(&[("TERM", "xterm-256color")], &answers));
        assert!(!open(&[("COLORTERM", "truecolor")], &answers));
        assert!(!open(&[("TERM", "linux")], &answers));
        assert!(!open(&[("TERM", "xterm")], &Answers::default()));
    }
}
