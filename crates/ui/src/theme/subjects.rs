//! What the System page speaks of (D-188), each in one color wherever it is
//! named: in a title, before a chart, as a suspect and in the words of the
//! kernel, so what belongs together is seen without reading.

use dgxtop_core::event::clues::Part;
use ratatui::style::{Color, Modifier, Style};

use super::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Subject {
    Cpu,
    /// One whose number is not told; the others have their own (D-123).
    Gpu,
    /// What NVIDIA wrote, as its mark `◆` is.
    Driver,
    Memory,
    Drive,
    Network,
    Power,
    Cooling,
    /// The mainboard and what is on it.
    Board,
    Kernel,
    /// Programs and services.
    Software,
}

/// How the names of parts begin, in small letters.
const NAMES: [(&str, Subject); 22] = [
    ("cpu", Subject::Cpu),
    ("soc", Subject::Cpu),
    ("gpu", Subject::Gpu),
    ("ram", Subject::Memory),
    ("dimm", Subject::Memory),
    ("memory", Subject::Memory),
    ("nvme", Subject::Drive),
    ("ssd", Subject::Drive),
    ("sd", Subject::Drive),
    ("md", Subject::Drive),
    ("dm-", Subject::Drive),
    ("mmcblk", Subject::Drive),
    ("wi-fi", Subject::Network),
    ("wl", Subject::Network),
    ("en", Subject::Network),
    ("eth", Subject::Network),
    ("ib", Subject::Network),
    ("network", Subject::Network),
    ("fan", Subject::Cooling),
    ("pump", Subject::Cooling),
    ("+", Subject::Power),
    ("-", Subject::Power),
];

impl Subject {
    /// What a part called `name` is: the board's where nothing else says so.
    pub(crate) fn of_part(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let found = NAMES.iter().find(|(begins, _)| name.starts_with(begins));
        found.map_or(Self::Board, |(_, subject)| *subject)
    }

    pub(crate) const fn of_suspect(part: Part) -> Self {
        match part {
            Part::PowerSupply | Part::WallPower => Self::Power,
            Part::Mainboard => Self::Board,
            Part::Cpu => Self::Cpu,
            Part::Memory => Self::Memory,
            Part::Gpu => Self::Gpu,
            Part::Drive => Self::Drive,
            Part::Cooling => Self::Cooling,
            Part::Software => Self::Software,
        }
    }

    /// The title color of its resource where that has one (D-74), else a hue
    /// between those; none is a level color, which say how much.
    const fn color(self) -> Color {
        match self {
            Self::Cpu => Color::Rgb(0x7a, 0xa2, 0xf7),
            Self::Gpu => Color::Rgb(0xe0, 0xaf, 0x68),
            Self::Driver => Color::Rgb(0xcc, 0x8e, 0xf0),
            Self::Memory => Color::Rgb(0x9e, 0xce, 0x6a),
            Self::Drive => Color::Rgb(0xbb, 0x9a, 0xf7),
            Self::Network => Color::Rgb(0x7d, 0xcf, 0xff),
            Self::Power => Color::Rgb(0x73, 0xda, 0xca),
            Self::Cooling => Color::Rgb(0xb4, 0xf9, 0xf8),
            Self::Board => Color::Rgb(0xc0, 0xca, 0xf5),
            Self::Kernel => Color::Rgb(0xe8, 0x8c, 0xc3),
            Self::Software => Color::Rgb(0xff, 0x9e, 0x64),
        }
    }
}

impl ThemePalette {
    #[expect(
        clippy::unused_self,
        reason = "every color is asked of the theme, so no caller knows which ones the themes share"
    )]
    pub(crate) const fn subject_color(&self, subject: Subject) -> Color {
        subject.color()
    }

    pub(crate) const fn subject_style(&self, subject: Subject) -> Style {
        Style::new().fg(self.subject_color(subject))
    }

    /// The style of a title that names `subject`.
    pub(crate) const fn subject_title(&self, subject: Subject) -> Style {
        self.subject_style(subject).add_modifier(Modifier::BOLD)
    }

    /// The color a part of the machine called `name` has: a GPU's own.
    pub(crate) fn part_color(&self, name: &str) -> Color {
        let own = self.gpu_label_color(name);
        own.unwrap_or_else(|| self.subject_color(Subject::of_part(name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_known_by_how_its_name_begins() {
        for (name, subject) in [
            ("CPU 0p", Subject::Cpu),
            ("SoC", Subject::Cpu),
            ("RAM module 1", Subject::Memory),
            ("nvme0n1", Subject::Drive),
            ("Wi-Fi", Subject::Network),
            ("eno2", Subject::Network),
            ("fan 3", Subject::Cooling),
            ("+3.3 V standby", Subject::Power),
            ("chipset", Subject::Board),
            ("", Subject::Board),
        ] {
            assert_eq!(Subject::of_part(name), subject, "{name}");
        }
    }

    /// A GPU has the color of its number, on whatever page it is named.
    #[test]
    fn a_gpu_keeps_its_own_color() {
        let theme = ThemePalette::dark();
        assert_eq!(theme.part_color("GPU 1 · RTX 3060"), theme.gpu_color(1));
        let nameless = theme.subject_color(Subject::Gpu);
        assert_eq!(theme.part_color("GPU-aaaa1111"), nameless);
    }

    /// Two subjects that stand beside each other are told apart by color.
    #[test]
    fn no_two_subjects_share_a_color() {
        let subjects = [
            Subject::Cpu,
            Subject::Gpu,
            Subject::Driver,
            Subject::Memory,
            Subject::Drive,
            Subject::Network,
            Subject::Power,
            Subject::Cooling,
            Subject::Board,
            Subject::Kernel,
            Subject::Software,
        ];
        for (at, subject) in subjects.iter().enumerate() {
            let same = subjects.iter().filter(|it| it.color() == subject.color());
            assert_eq!(same.count(), 1, "{at}: {subject:?}");
        }
    }
}
