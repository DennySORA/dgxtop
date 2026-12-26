//! What the terminal answers when it is asked what it can show (D-185).
//!
//! It writes two letters and tells where they end, goes to its last corner
//! and tells where that is, and names itself. Every terminal of the last
//! forty years answers the last question, so its answer ends the wait; one
//! that is silent is waited for once, while the first readings come anyway.

use std::io;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use dgxtop_core::ports::{InputGate, InputReadiness};

use super::ability::Answers;
use super::clock::LoopClock;
use super::output::Output;

/// The longest all answers are waited for.
const PATIENCE: Duration = Duration::from_secs(1);

/// A letter of two bytes and a line of three. A terminal that reads UTF-8
/// shows both in one column each. The bytes of others are letters, or
/// controls that do nothing.
const TEST: &str = "\x1b[H\u{e9}\u{2500}\x1b[6n";
/// The last corner, wherever it is, and the two ways to be asked for a name.
const CORNER_AND_NAME: &str = "\x1b[999;999H\x1b[6n\x1b[>c\x1b[c";
/// Takes a 24-bit color, asks for the color it draws with now, and gives it
/// back.
const COLOR: &str = "\x1b[48;2;1;2;3m\x1bP$qm\x1b\\\x1b[m\x1b[c";
const TRIED: [&str; 3] = ["1", "2", "3"];

/// What came from the terminal.
#[derive(Debug, Default)]
pub(super) struct Heard {
    pub answers: Answers,
    /// The keys that were pressed meanwhile.
    pub keys: Vec<Event>,
}

/// Asks the terminal; `is_color_open` says whether its colors have to be
/// tried once it has named itself.
///
/// # Errors
///
/// Returns the operating system's error when the terminal is gone.
pub(super) fn ask(
    output: &mut Output,
    input: &mut dyn InputGate,
    clock: &dyn LoopClock,
    is_color_open: impl FnOnce(&Answers) -> bool,
) -> io::Result<Heard> {
    let mut line = Line {
        output,
        input,
        clock,
        until: clock.now() + PATIENCE,
        bytes: Vec::new(),
    };
    let mut heard = Heard::default();
    let question = [TEST, CORNER_AND_NAME].concat();
    line.hear(&question, &mut heard)?;
    if is_color_open(&heard.answers) {
        line.hear(COLOR, &mut heard)?;
    }
    Ok(heard)
}

struct Line<'a> {
    output: &'a mut Output,
    input: &'a mut dyn InputGate,
    clock: &'a dyn LoopClock,
    until: Duration,
    /// Read, and not understood yet.
    bytes: Vec<u8>,
}

impl Line<'_> {
    /// Takes in what comes until the terminal has named itself or time is
    /// up.
    fn hear(&mut self, question: &str, heard: &mut Heard) -> io::Result<()> {
        self.output.bytes_mut().extend(question.as_bytes());
        if !self.output.drain(self.until, self.clock)? {
            return Ok(());
        }
        loop {
            let left = self.until.saturating_sub(self.clock.now());
            match self.input.wait(left)? {
                InputReadiness::Readable => {}
                InputReadiness::HungUp => return Ok(()),
                InputReadiness::Woken | InputReadiness::TimedOut if left.is_zero() => return Ok(()),
                InputReadiness::Woken | InputReadiness::TimedOut => continue,
            }
            let mut bytes = [0; 256];
            let taken = self.input.read(&mut bytes)?;
            if taken == 0 {
                return Ok(());
            }
            self.bytes.extend(bytes.iter().take(taken));
            if self.understand(heard) {
                return Ok(());
            }
        }
    }

    /// Takes what is whole out of the bytes; whether the last answer came.
    fn understand(&mut self, heard: &mut Heard) -> bool {
        let mut is_last = false;
        while let Some((word, length)) = next_word(&self.bytes) {
            is_last |= heard.take(&word);
            self.bytes.drain(..length);
        }
        is_last
    }
}

/// What a terminal sends as one.
#[derive(Debug, PartialEq, Eq)]
enum Word {
    /// `ESC [`, parameters and a letter.
    Control(String, char),
    /// `ESC P`, a text and its end.
    Text(String),
    Key(char),
    Other,
}

/// The first word of `bytes` and its length; nothing while its end is still
/// to come.
fn next_word(bytes: &[u8]) -> Option<(Word, usize)> {
    let text = |from: usize, to: usize| {
        let part = bytes.get(from..to).unwrap_or_default();
        String::from_utf8_lossy(part).into_owned()
    };
    match bytes {
        [] | [0x1b] => None,
        [0x1b, b'[', rest @ ..] => {
            let end = rest.iter().position(|it| (b'@'..=b'~').contains(it))?;
            let last = char::from(*rest.get(end)?);
            Some((Word::Control(text(2, 2 + end), last), end + 3))
        }
        [0x1b, b'P', rest @ ..] => {
            let end = rest.windows(2).position(|it| it == b"\x1b\\")?;
            Some((Word::Text(text(2, 2 + end)), end + 4))
        }
        [0x1b, _, ..] => Some((Word::Other, 2)),
        [key @ b' '..=b'~', ..] => Some((Word::Key(char::from(*key)), 1)),
        [_, ..] => Some((Word::Other, 1)),
    }
}

impl Heard {
    /// Whether this was the last answer.
    fn take(&mut self, word: &Word) -> bool {
        let answers = &mut self.answers;
        match word {
            Word::Control(place, 'R') => {
                let Some((row, column)) = place.split_once(';') else {
                    return false;
                };
                let (Ok(row), Ok(column)) = (row.parse::<u16>(), column.parse::<u16>()) else {
                    return false;
                };
                if answers.width.is_none() {
                    answers.width = Some(column.saturating_sub(1));
                } else {
                    answers.size = Some((column, row));
                }
            }
            Word::Control(name, 'c') => {
                answers.is_there = true;
                let Some(name) = name.strip_prefix('>') else {
                    return true;
                };
                answers.name = name.split(';').flat_map(str::parse).collect();
            }
            Word::Text(text) => {
                // `1$r` begins the answer to a question it understood.
                if let Some(color) = text.strip_prefix("1$r").and_then(|it| it.strip_suffix('m')) {
                    let numbers: Vec<&str> = color.split([';', ':']).collect();
                    answers.takes_any_color = Some(numbers.windows(3).any(|it| it == TRIED));
                }
            }
            Word::Key(key) => {
                let modifiers = if key.is_ascii_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                };
                let key = KeyEvent::new(KeyCode::Char(*key), modifiers);
                self.keys.push(Event::Key(key));
            }
            Word::Control(..) | Word::Other => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use dgxtop_core::ports::TerminalTransport;

    use super::*;

    /// A terminal that answers with these, one after the other, and is
    /// silent then; its time only passes while somebody waits.
    #[derive(Clone, Default)]
    struct Played {
        asked: Arc<Mutex<Vec<u8>>>,
        answers: Arc<Mutex<VecDeque<Vec<u8>>>>,
        now: Arc<Mutex<Duration>>,
    }

    impl TerminalTransport for Played {
        fn write_nonblocking(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.asked.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }

        fn wait_writable(&mut self, _timeout: Duration) -> io::Result<bool> {
            Ok(true)
        }

        fn restore(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl InputGate for Played {
        fn wait(&mut self, timeout: Duration) -> io::Result<InputReadiness> {
            if !self.answers.lock().unwrap().is_empty() {
                return Ok(InputReadiness::Readable);
            }
            *self.now.lock().unwrap() += timeout;
            Ok(InputReadiness::TimedOut)
        }

        fn wait_for_hang_up(&mut self, _timeout: Duration) -> io::Result<bool> {
            Ok(false)
        }

        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let answer = self.answers.lock().unwrap().pop_front().unwrap();
            bytes[..answer.len()].copy_from_slice(&answer);
            Ok(answer.len())
        }
    }

    impl LoopClock for Played {
        fn now(&self) -> Duration {
            *self.now.lock().unwrap()
        }
    }

    fn heard(answers: &[&str]) -> (Heard, String, Duration) {
        let played = Played::default();
        let bytes = answers.iter().map(|it| it.as_bytes().to_vec());
        played.answers.lock().unwrap().extend(bytes);
        let mut output = Output::new(Box::new(played.clone()));
        let heard = ask(&mut output, &mut played.clone(), &played, |it| it.is_there).unwrap();
        let asked = String::from_utf8(played.asked.lock().unwrap().clone()).unwrap();
        (heard, asked, played.now())
    }

    /// Answers come in pieces, and a key pressed meanwhile is not lost.
    #[test]
    fn a_terminal_tells_what_it_can_show() {
        let (heard, asked, waited) = heard(&[
            "\x1b[1;3R\x1b[5",
            "0;160R\x1b[>41;354;0cq",
            "\x1b[?64;1;22c",
            "\x1bP1$r0;48:2::1:2:3m\x1b",
            "\\\x1b[?64;1;22c",
        ]);
        let expected = Answers {
            is_there: true,
            width: Some(2),
            size: Some((160, 50)),
            name: vec![41, 354, 0],
            takes_any_color: Some(true),
        };
        assert_eq!(heard.answers, expected);
        let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(heard.keys, [Event::Key(q)]);
        assert!(asked.ends_with(COLOR));
        assert_eq!(waited, Duration::ZERO, "the last answer ends the wait");
    }

    #[test]
    fn a_color_that_became_another_is_told() {
        let told = |answer: &str| {
            let first = "\x1b[1;3R\x1b[24;80R\x1b[?6c";
            let (heard, ..) = heard(&[first, &format!("{answer}\x1b[?6c")]);
            heard.answers.takes_any_color
        };
        assert_eq!(told("\x1bP1$r0;48;5;16m\x1b\\"), Some(false));
        assert_eq!(told("\x1bP1$r48;2;1;2;3m\x1b\\"), Some(true));
        assert_eq!(
            told("\x1bP0$r\x1b\\"),
            None,
            "it does not know the question"
        );
        assert_eq!(told(""), None);
    }

    #[test]
    fn a_silent_terminal_is_waited_for_once() {
        let (heard, asked, waited) = heard(&[]);
        assert_eq!(heard.answers, Answers::default());
        assert!(!asked.contains(COLOR), "a silent one is not asked again");
        assert_eq!(waited, PATIENCE);
    }
}
