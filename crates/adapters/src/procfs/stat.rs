//! What the kernel says of one process in `/proc/<pid>/stat`.

use std::borrow::Cow;

use crate::files::Root;

/// A process at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stat {
    pub pid: i32,
    pub parent: i32,
    pub state: Option<char>,
    /// When it started, in clock ticks after the boot. No other process with
    /// its number has the same.
    pub start_ticks: u64,
    /// The CPU time it used.
    pub own_ticks: u64,
    /// The CPU time its children used that ended and that it waited for.
    pub reaped_ticks: u64,
    pub resident_pages: u64,
    pub nice: Option<i8>,
    pub threads: Option<u64>,
    /// What a zombie ended with; zero to a reader that may not trace it.
    pub exit_code: Option<u32>,
}

/// The fields behind the name, by their places there.
pub(super) mod field {
    pub(in crate::procfs) const STATE: usize = 0;
    pub(in crate::procfs) const PARENT: usize = 1;
    pub(in crate::procfs) const USER_TICKS: usize = 11;
    pub(in crate::procfs) const SYSTEM_TICKS: usize = 12;
    pub(in crate::procfs) const REAPED_USER_TICKS: usize = 13;
    pub(in crate::procfs) const REAPED_SYSTEM_TICKS: usize = 14;
    pub(in crate::procfs) const NICE: usize = 16;
    pub(in crate::procfs) const THREADS: usize = 17;
    pub(in crate::procfs) const START_TICKS: usize = 19;
    pub(in crate::procfs) const RESIDENT_PAGES: usize = 21;
    pub(in crate::procfs) const EXIT_CODE: usize = 49;
}

impl Stat {
    /// The process `pid` and its `comm`, which `buffer` holds; `None` when it
    /// ended or this user may not see it.
    pub(super) fn read<'buffer>(
        root: &Root,
        pid: i32,
        buffer: &'buffer mut Vec<u8>,
    ) -> Option<(Self, Cow<'buffer, str>)> {
        let text = root.bytes(&format!("/proc/{pid}/stat"), buffer).ok()?;
        parse(text).filter(|(stat, _)| stat.pid == pid)
    }
}

/// `comm` is what the process calls itself: it may hold brackets and spaces,
/// so it ends at the last bracket, and the kernel cuts it at 15 bytes, in the
/// middle of a character too.
fn parse(text: &[u8]) -> Option<(Stat, Cow<'_, str>)> {
    let open = text.iter().position(|byte| *byte == b'(')?;
    let close = text.iter().rposition(|byte| *byte == b')')?;
    let comm = String::from_utf8_lossy(text.get(open + 1..close)?);
    let pid = std::str::from_utf8(&text[..open]).ok()?.trim_ascii();
    let rest = std::str::from_utf8(&text[close + 1..]).ok()?;
    let mut fields = [""; field::EXIT_CODE + 1];
    for (field, word) in fields.iter_mut().zip(rest.split_ascii_whitespace()) {
        *field = word;
    }
    let number = |place: usize| fields[place].parse::<u64>().ok();
    let sum = |user, system| Some(number(user)?.saturating_add(number(system)?));
    let stat = Stat {
        pid: pid.parse().ok()?,
        parent: fields[field::PARENT].parse().ok()?,
        state: fields[field::STATE].chars().next(),
        start_ticks: number(field::START_TICKS)?,
        own_ticks: sum(field::USER_TICKS, field::SYSTEM_TICKS)?,
        reaped_ticks: sum(field::REAPED_USER_TICKS, field::REAPED_SYSTEM_TICKS)?,
        resident_pages: number(field::RESIDENT_PAGES)?,
        nice: fields[field::NICE].parse().ok(),
        threads: number(field::THREADS),
        exit_code: fields[field::EXIT_CODE].parse().ok(),
    };
    Some((stat, comm))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// What `/proc/<pid>/stat` says of a sleeping process with some fields
    /// set; the others are zero.
    pub(in crate::procfs) fn stat_line(
        pid: i32,
        comm: &str,
        parent: i32,
        fields: &[(usize, i64)],
    ) -> String {
        let mut words = vec!["0".to_owned(); field::EXIT_CODE + 1];
        words[field::STATE] = "S".to_owned();
        words[field::PARENT] = parent.to_string();
        for (field, value) in fields {
            words[*field] = value.to_string();
        }
        format!("{pid} ({comm}) {}\n", words.join(" "))
    }

    #[test]
    fn a_name_may_hold_brackets_spaces_and_half_a_character() {
        let line = stat_line(
            42,
            "?",
            7,
            &[
                (field::USER_TICKS, 500),
                (field::SYSTEM_TICKS, 60),
                (field::REAPED_USER_TICKS, 7),
                (field::REAPED_SYSTEM_TICKS, 8),
                (field::NICE, -5),
                (field::THREADS, 9),
                (field::START_TICKS, 1_234),
                (field::RESIDENT_PAGES, 256),
                (field::EXIT_CODE, 9),
            ],
        );
        let (before, after) = line.split_once('?').unwrap();
        let expected = Stat {
            pid: 42,
            parent: 7,
            state: Some('S'),
            start_ticks: 1_234,
            own_ticks: 560,
            reaped_ticks: 15,
            resident_pages: 256,
            nice: Some(-5),
            threads: Some(9),
            exit_code: Some(9),
        };
        // The kernel cuts a name at 15 bytes, here inside its sixth
        // character.
        let cut = "訓練程序五六".as_bytes().split_at(15 + 1).0;
        let names: [(&[u8], &str); 4] = [
            (b"python", "python"),
            (b"tmux: (1) 2) S 3", "tmux: (1) 2) S 3"),
            (b"", ""),
            (cut, "訓練程序五\u{fffd}"),
        ];
        for (name, shown) in names {
            let text = [before.as_bytes(), name, after.as_bytes()].concat();
            assert_eq!(parse(&text), Some((expected, shown.into())));
        }
    }

    #[test]
    fn what_is_no_process_is_none() {
        let short = "42 (a) S 1 42 42 0 -1 4194304";
        for text in ["", "42", ")(", "42 (a", "x (a) S 1", short] {
            assert_eq!(parse(text.as_bytes()), None, "{text}");
        }
        // An older kernel tells no exit code.
        let line = stat_line(42, "a", 1, &[]);
        let without_code = line.trim_end().rsplit_once(' ').unwrap().0;
        let (stat, _) = parse(without_code.as_bytes()).unwrap();
        assert_eq!(stat.exit_code, None);
    }
}
