//! The words of a message, each that says something in a color of its own
//! (D-188): what failed in red, what is a warning in amber, each part of the
//! machine in the color it has everywhere, a figure bright. What only a
//! program reads, as an address, steps back.

use std::ops::Range;

use dgxtop_core::event::FAILURES;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::format::{clean, wrap_words};
use crate::theme::{Subject, ThemePalette};

/// What a word says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Failure,
    Caution,
    Of(Subject),
    /// A GPU by its number.
    Gpu(u32),
    /// A function, or a file with its line.
    Place,
    Figure,
    /// An address, a process number, an arrow between two words.
    Faint,
}

/// Failures the kernel's own words for them leave out. Here and below in
/// small letters; a word that ends with `*` stands for all that begin so.
const FAILED: [&str; 14] = [
    "crash*",
    "panic*",
    "segfault*",
    "divide error",
    "general protection*",
    "core dumped",
    "power loss",
    "no shutdown",
    "without shutting down",
    "died",
    "lost",
    "oops",
    "bug",
    "i/o error*",
];
const CAUTIONS: [&str; 24] = [
    "warning*",
    "stuck",
    "standstill",
    "hang*",
    "hung",
    "froze*",
    "stall*",
    "soft lockup*",
    "lockup*",
    "restart*",
    "reset*",
    "killed",
    "disconnect*",
    "throttl*",
    "slowed",
    "blocked",
    "unsafe",
    "close to or above",
    "retry*",
    "dropped",
    "disabled",
    "incompatible",
    "unconfirmed",
    "unknown",
];
/// The parts of the machine, what is longer before what it begins with.
const PARTS: [(&str, Subject); 57] = [
    ("nvidia-smi", Subject::Software),
    ("nvidia's driver", Subject::Driver),
    ("nvidia*", Subject::Driver),
    ("nvrm", Subject::Driver),
    ("xid", Subject::Driver),
    ("driver*", Subject::Driver),
    ("power supply", Subject::Power),
    ("wall power", Subject::Power),
    ("power-cap", Subject::Power),
    ("power cap*", Subject::Power),
    ("power limit*", Subject::Power),
    ("power", Subject::Power),
    ("voltage*", Subject::Power),
    ("rails", Subject::Power),
    ("mainboard*", Subject::Board),
    ("bios", Subject::Board),
    ("firmware", Subject::Board),
    ("acpi*", Subject::Board),
    ("pci*", Subject::Board),
    ("usb", Subject::Board),
    ("cpu", Subject::Cpu),
    ("cpus", Subject::Cpu),
    ("soc", Subject::Cpu),
    ("gpu", Subject::Gpu),
    ("gpus", Subject::Gpu),
    ("cuda", Subject::Gpu),
    ("memory", Subject::Memory),
    ("ram", Subject::Memory),
    ("dimm*", Subject::Memory),
    ("swap", Subject::Memory),
    ("oom", Subject::Memory),
    ("drive", Subject::Drive),
    ("drives", Subject::Drive),
    ("disk*", Subject::Drive),
    ("nvme*", Subject::Drive),
    ("scsi*", Subject::Drive),
    ("filesystem*", Subject::Drive),
    ("ext4*", Subject::Drive),
    ("btrfs*", Subject::Drive),
    ("xfs*", Subject::Drive),
    ("cooling", Subject::Cooling),
    ("temperature*", Subject::Cooling),
    ("fan", Subject::Cooling),
    ("fans", Subject::Cooling),
    ("network*", Subject::Network),
    ("ethernet", Subject::Network),
    ("wi-fi", Subject::Network),
    ("wifi", Subject::Network),
    ("tcp", Subject::Network),
    ("the kernel", Subject::Kernel),
    ("kernel", Subject::Kernel),
    ("watchdog", Subject::Kernel),
    ("traps", Subject::Kernel),
    ("software", Subject::Software),
    ("programs", Subject::Software),
    ("program", Subject::Software),
    ("service*", Subject::Software),
];
/// What a unit of systemd ends with.
const UNITS_OF_SYSTEMD: [&str; 7] = [
    ".service", ".socket", ".timer", ".scope", ".slice", ".mount", ".target",
];
/// The source files that a kernel's line names.
const SOURCES: [&str; 4] = [".c:", ".h:", ".rs:", ".py:"];
/// What may follow a figure after a blank.
const UNITS: [&str; 28] = [
    "W", "V", "A", "s", "ms", "µs", "min", "h", "day", "days", "times", "%", "°C", "rpm", "B",
    "KiB", "MiB", "GiB", "TiB", "B/s", "KiB/s", "MiB/s", "GiB/s", "GB", "MHz", "GHz", "Hz",
    "readings",
];
/// So many digits of an address and more are no figure.
const LEAST_ADDRESS: usize = 8;

/// A message with the places of its words that say something.
#[derive(Debug, Clone)]
pub(super) struct Told {
    text: String,
    /// In order, none over another.
    marks: Vec<(Range<usize>, Style)>,
    base: Style,
}

impl Told {
    /// `text`, its plain words in the style `base`.
    pub(super) fn new(text: &str, base: Style, theme: &ThemePalette) -> Self {
        let text = clean(text);
        let marks = marks(&text).into_iter();
        let marks = marks.map(|(place, tone)| (place, tone.style(theme)));
        Self {
            marks: marks.collect(),
            text,
            base,
        }
    }

    /// `text` in this one style: names, of which none says that something
    /// is wrong.
    pub(super) fn plain(text: &str, base: Style) -> Self {
        Self {
            text: clean(text),
            marks: Vec::new(),
            base,
        }
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// All of it in one line.
    pub(super) fn line(&self) -> Vec<Span<'static>> {
        self.cut(0..self.text.len())
    }

    /// Its words in lines of at most `width` columns.
    pub(super) fn lines(&self, width: usize) -> Vec<Vec<Span<'static>>> {
        let mut at = 0;
        let lines = wrap_words(&self.text, width).into_iter();
        let lines = lines.map(|line| {
            // Only the blanks where a line breaks are left out of it.
            let rest = self.text.get(at..).unwrap_or_default();
            let start = at + rest.find(line.as_str()).unwrap_or(0);
            at = start + line.len();
            self.cut(start..at)
        });
        lines.collect()
    }

    fn cut(&self, place: Range<usize>) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        let mut at = place.start;
        let mut add = |part: Range<usize>, style| {
            if let Some(text) = self.text.get(part).filter(|text| !text.is_empty()) {
                spans.push(Span::styled(text.to_owned(), style));
            }
        };
        let marks = self.marks.iter();
        for (mark, style) in
            marks.filter(|(mark, _)| mark.end > place.start && mark.start < place.end)
        {
            let (start, end) = (mark.start.max(place.start), mark.end.min(place.end));
            add(at..start, self.base);
            add(start..end, *style);
            at = end;
        }
        add(at..place.end, self.base);
        spans
    }
}

impl Tone {
    fn style(self, theme: &ThemePalette) -> Style {
        match self {
            Self::Failure => Style::new().fg(theme.danger),
            Self::Caution => Style::new().fg(theme.warning),
            Self::Of(subject) => theme.subject_style(subject),
            Self::Gpu(number) => Style::new().fg(theme.gpu_color(number)),
            Self::Place => Style::new().fg(theme.secondary),
            Self::Figure => theme.text_style().add_modifier(Modifier::BOLD),
            Self::Faint => theme.muted_style(),
        }
    }
}

/// What each word of `text` says, where it says something.
fn marks(text: &str) -> Vec<(Range<usize>, Tone)> {
    let small = text.to_ascii_lowercase();
    let mut marks = Vec::new();
    let mut at = 0;
    while let (Some(rest), Some(small)) = (text.get(at..), small.get(at..)) {
        let Some(first) = rest.chars().next() else {
            break;
        };
        let found = said(rest, small, at == 0);
        if let Some((length, tone)) = found {
            marks.push((at..at + length, tone));
            at += length;
        } else if is_of_a_word(first) {
            at += word(rest).len();
        } else {
            at += first.len_utf8();
        }
    }
    marks
}

/// How much of what `rest` begins with says something, and what. `small` is
/// the same in small letters, `leads` where the message begins with it.
fn said(rest: &str, small: &str, leads: bool) -> Option<(usize, Tone)> {
    let first = rest.chars().next()?;
    if matches!(first, '→' | '·' | '|') {
        return Some((first.len_utf8(), Tone::Faint));
    }
    gpu(rest, small)
        .or_else(|| code(rest))
        .or_else(|| phrase(small).filter(|_| is_of_a_word(first)))
        .or_else(|| figure(rest))
        .or_else(|| program(rest, leads))
}

const fn is_of_a_word(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_' || !character.is_ascii()
}

/// The letters and digits that `text` begins with.
fn word(text: &str) -> &str {
    let end = text.find(|character| !is_of_a_word(character));
    end.and_then(|end| text.get(..end)).unwrap_or(text)
}

/// What `text` begins with up to a blank, a bracket or a comma.
fn token(text: &str) -> &str {
    let end = text.find(|character: char| {
        character.is_whitespace() || matches!(character, '(' | ')' | '[' | ']' | ',' | ';' | '=')
    });
    let token = end.and_then(|end| text.get(..end)).unwrap_or(text);
    token.trim_end_matches(['.', ':', '\'', '"'])
}

fn digits(text: &str) -> &str {
    let end = text.find(|character: char| !character.is_ascii_digit());
    end.and_then(|end| text.get(..end)).unwrap_or(text)
}

/// `gpu 0`, `gpu1` and `gpu 0 · rtx 5080` with the name of its model, but not
/// the figure of `gpu 64 °c`.
fn gpu(rest: &str, small: &str) -> Option<(usize, Tone)> {
    let after = small.strip_prefix("gpu")?;
    let number = digits(after.trim_start_matches([' ', '#']));
    let color = Tone::Gpu(number.parse().ok()?);
    let end = small.len() - after.trim_start_matches([' ', '#']).len() + number.len();
    let next = rest.get(end..).unwrap_or_default();
    if next.starts_with(['.', '%', '°']) || unit(next) > 0 {
        return None;
    }
    let named = [" · ", " "].into_iter().find_map(|before| {
        let name = model(small.get(end..)?.strip_prefix(before)?)?;
        Some(before.len() + name)
    });
    Some((end + named.unwrap_or(0), color))
}

/// The length of the name of a GPU's model that `small` begins with:
/// `rtx 5080`, `gb10`.
fn model(small: &str) -> Option<usize> {
    let series = ["rtx ", "gtx "]
        .into_iter()
        .find(|name| small.starts_with(name));
    let Some(series) = series else {
        return small.starts_with("gb10").then(|| word(small).len());
    };
    let number = word(small.get(series.len()..)?).len();
    (number > 0).then_some(series.len() + number)
}

/// A word that only stands in the source of a program: `btreeUnlink`,
/// `nv_ok`, `vaspace.c:4088`, or the address `0x1df`.
fn code(rest: &str) -> Option<(usize, Tone)> {
    let word = word(rest);
    if word.is_empty() {
        return None;
    }
    let is_address = word
        .strip_prefix("0x")
        .is_some_and(|digits| !digits.is_empty())
        || word.len() >= LEAST_ADDRESS
            && word.chars().all(|digit| digit.is_ascii_hexdigit())
            && word.chars().any(|digit| digit.is_ascii_digit())
            && word.chars().any(|digit| digit.is_ascii_alphabetic());
    if is_address {
        return Some((word.len(), Tone::Faint));
    }
    let token = token(rest);
    if SOURCES.iter().any(|source| token.contains(source)) {
        return Some((token.len(), Tone::Place));
    }
    let is_loud = word.chars().all(|letter| !letter.is_ascii_lowercase());
    if is_loud && word.contains('_') && ["ERR", "FAIL"].iter().any(|said| word.contains(said)) {
        return Some((word.len(), Tone::Failure));
    }
    let mut letters = word.chars().zip(word.chars().skip(1));
    let is_joined = word.starts_with(|first: char| first.is_ascii_lowercase() || first == '_')
        && letters.any(|(one, next)| one.is_ascii_lowercase() && next.is_ascii_uppercase());
    (is_joined || word.contains('_')).then_some((word.len(), Tone::Place))
}

/// A failure, a warning or a part of the machine.
fn phrase(small: &str) -> Option<(usize, Tone)> {
    let find = |words: &[&str], tone| {
        let mut lengths = words.iter().filter_map(|word| begins(small, word));
        lengths.next().map(|length| (length, tone))
    };
    let mut parts = PARTS.iter();
    find(&FAILED, Tone::Failure)
        .or_else(|| find(&CAUTIONS, Tone::Caution))
        .or_else(|| {
            let mut failures = FAILURES.iter().filter(|stem| small.starts_with(**stem));
            let length = failures.next()?.len();
            let rest = small.get(length..).map_or(0, |rest| word(rest).len());
            Some((length + rest, Tone::Failure))
        })
        .or_else(|| {
            parts.find_map(|(words, subject)| Some((begins(small, words)?, Tone::Of(*subject))))
        })
}

/// The length of what `small` begins with if that is `wanted`, whole or, with
/// a `*` at its end, as the beginning of a word.
fn begins(small: &str, wanted: &str) -> Option<usize> {
    let stem = wanted.strip_suffix('*');
    let rest = small.strip_prefix(stem.unwrap_or(wanted))?;
    let more = word(rest).len();
    (more == 0 || stem.is_some()).then(|| small.len() - rest.len() + more)
}

/// `524 W`, `26s`, `100 %`, `2026-12-29`, `#11246`.
fn figure(rest: &str) -> Option<(usize, Tone)> {
    let digits = rest.trim_start_matches(['#', '+', '-']);
    let sign = rest.len() - digits.len();
    // The end of a range of addresses is one too.
    let is_address = digits.starts_with("0x");
    if sign > 1 || is_address || !digits.starts_with(|first: char| first.is_ascii_digit()) {
        return None;
    }
    let mut end = 0;
    let mut characters = digits.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let next = characters
            .peek()
            .is_some_and(|(_, next)| next.is_ascii_digit());
        // A point or a dash is of the figure only between two digits.
        let joins = matches!(character, '.' | ',' | ':' | '-' | '–' | '/') && next;
        if !(character.is_ascii_alphanumeric() || matches!(character, '%' | '°') || joins) {
            break;
        }
        end = at + character.len_utf8();
    }
    let unit = digits.get(end..).map_or(0, unit);
    Some((sign + end + unit, Tone::Figure))
}

/// The length of the unit after a blank that `rest` begins with, 0 without
/// one.
fn unit(rest: &str) -> usize {
    let ends = |after: &str| !after.starts_with(is_of_a_word);
    let is_next = |name: &&&str| {
        let after = rest
            .strip_prefix(' ')
            .and_then(|rest| rest.strip_prefix(**name));
        after.is_some_and(ends)
    };
    UNITS.iter().find(is_next).map_or(0, |name| name.len() + 1)
}

/// `blender[1230025]`, `xdg-desktop-portal.service`, and who wrote a line:
/// `dbus-daemon:` at its front.
fn program(rest: &str, leads: bool) -> Option<(usize, Tone)> {
    if !rest.starts_with(|first: char| first.is_ascii_alphanumeric()) {
        return None;
    }
    let token = token(rest);
    let after = rest.get(token.len()..).unwrap_or_default();
    let is_of_systemd = UNITS_OF_SYSTEMD.iter().any(|unit| token.ends_with(unit));
    let has_number = |after: &str| {
        let number = digits(after);
        !number.is_empty()
            && after
                .get(number.len()..)
                .is_some_and(|rest| rest.starts_with(']'))
    };
    if is_of_systemd
        || after.strip_prefix('[').is_some_and(has_number)
        || leads && after.starts_with(": ")
    {
        return Some((token.len(), Tone::Of(Subject::Software)));
    }
    // `[blender:1230025]`
    let (name, number) = token.split_once(':')?;
    let is_a_process = !number.is_empty() && digits(number) == number && after.starts_with(']');
    is_a_process.then_some((name.len(), Tone::Of(Subject::Software)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of `text` that have a tone, with it.
    fn told(text: &str) -> Vec<(&str, Tone)> {
        let marks = marks(text).into_iter();
        marks
            .map(|(place, tone)| (text.get(place).unwrap(), tone))
            .collect()
    }

    const DRIVER: Tone = Tone::Of(Subject::Driver);
    const POWER: Tone = Tone::Of(Subject::Power);
    const SOFTWARE: Tone = Tone::Of(Subject::Software);

    #[test]
    fn what_failed_and_where_is_marked_in_a_line_of_the_kernel() {
        assert_eq!(
            told("NVRM: nvCheckFailedNoLog: Check failed: status != NV_OK @ gpu_vaspace.c:4088"),
            [
                ("NVRM", DRIVER),
                ("nvCheckFailedNoLog", Tone::Place),
                ("failed", Tone::Failure),
                ("NV_OK", Tone::Place),
                ("gpu_vaspace.c:4088", Tone::Place),
            ]
        );
        assert_eq!(
            told("watchdog: BUG: soft lockup - CPU#15 stuck for 26s! [blender:1230025]"),
            [
                ("watchdog", Tone::Of(Subject::Kernel)),
                ("BUG", Tone::Failure),
                ("soft lockup", Tone::Caution),
                ("CPU", Tone::Of(Subject::Cpu)),
                ("#15", Tone::Figure),
                ("stuck", Tone::Caution),
                ("26s", Tone::Figure),
                ("blender", SOFTWARE),
                ("1230025", Tone::Figure),
            ]
        );
        assert_eq!(
            told("failed: hostbyte=DID_ERROR at btreeUnlink+0x1df/0x360 [nvidia]"),
            [
                ("failed", Tone::Failure),
                ("DID_ERROR", Tone::Failure),
                ("btreeUnlink", Tone::Place),
                ("0x1df", Tone::Faint),
                ("0x360", Tone::Faint),
                ("nvidia", DRIVER),
            ]
        );
    }

    #[test]
    fn a_figure_is_marked_with_its_unit() {
        assert_eq!(
            told("CPU and GPUs drew 524 W, +264.5 W within 0.1 s at 75 °C on 2026-12-29."),
            [
                ("CPU", Tone::Of(Subject::Cpu)),
                ("GPUs", Tone::Of(Subject::Gpu)),
                ("524 W", Tone::Figure),
                ("+264.5 W", Tone::Figure),
                ("0.1 s", Tone::Figure),
                ("75 °C", Tone::Figure),
                ("2026-12-29", Tone::Figure),
            ]
        );
        // What only looks like a unit is the next word.
        assert_eq!(told("8 stops"), [("8", Tone::Figure)]);
        assert_eq!(told("ip:7f7451ce4d96"), [("7f7451ce4d96", Tone::Faint)]);
        assert_eq!(
            told("range 0xDEAED30000-0xDEAF9EFFFF!"),
            [("0xDEAED30000", Tone::Faint), ("0xDEAF9EFFFF", Tone::Faint)]
        );
    }

    /// A GPU keeps its color with the name of its model, and what begins
    /// like the name of a part is not that part.
    #[test]
    fn parts_of_the_machine_are_told_from_words_like_them() {
        assert_eq!(
            told("GPU 1 RTX 3060 fell"),
            [("GPU 1 RTX 3060", Tone::Gpu(1))]
        );
        assert_eq!(
            told("GPU 0 · RTX 5080"),
            [("GPU 0 · RTX 5080", Tone::Gpu(0))]
        );
        assert_eq!(told("GPU1 nv"), [("GPU1", Tone::Gpu(1))]);
        assert_eq!(
            told("GPU 0 · GB10 95 W"),
            [("GPU 0 · GB10", Tone::Gpu(0)), ("95 W", Tone::Figure)]
        );
        assert_eq!(
            told("GPU 64 °C"),
            [("GPU", Tone::Of(Subject::Gpu)), ("64 °C", Tone::Figure)]
        );
        assert_eq!(told("the power supply"), [("power supply", POWER)]);
        assert_eq!(told("a ramp, powerful fancies"), []);
        assert_eq!(told("the driver"), [("driver", DRIVER)]);
        assert_eq!(told("drives"), [("drives", Tone::Of(Subject::Drive))]);
    }

    #[test]
    fn a_program_is_known_by_its_place_its_number_or_its_unit() {
        assert_eq!(told("dbus-daemon: hello"), [("dbus-daemon", SOFTWARE)]);
        assert_eq!(told("well, dbus-daemon: hello"), []);
        assert_eq!(
            told("python[77] x"),
            [("python", SOFTWARE), ("77", Tone::Figure)]
        );
        assert_eq!(
            told("Started xdg-desktop-portal.service."),
            [("xdg-desktop-portal.service", SOFTWARE)]
        );
    }

    /// No word is lost, however the lines break, and a mark goes on in the
    /// next line.
    #[test]
    fn the_words_keep_their_colors_across_lines() {
        let theme = ThemePalette::dark();
        let text = "全系統 the power supply  failed · twice";
        let told = Told::new(text, theme.text_style(), theme);
        let joined = |spans: Vec<Span<'static>>| -> String {
            spans.iter().map(|span| span.content.as_ref()).collect()
        };
        assert_eq!(joined(told.line()), text);
        let lines = told.lines(16);
        let power = theme.subject_style(Subject::Power);
        let of_power = |line: &Vec<Span<'_>>| {
            line.iter()
                .any(|span| span.style == power && !span.content.trim().is_empty())
        };
        assert!(of_power(&lines[0]) && of_power(&lines[1]), "{lines:?}");
        let lines: Vec<String> = lines.into_iter().map(joined).collect();
        assert_eq!(lines, wrap_words(text, 16));
        assert_eq!(Told::new("", theme.text_style(), theme).line(), []);
    }
}
