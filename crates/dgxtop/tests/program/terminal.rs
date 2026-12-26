//! A terminal with dgxtop on it, and what is on its screen.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::pty::{Winsize, openpty};
use nix::sys::signal::{Signal, kill};
use nix::sys::termios::{LocalFlags, tcgetattr};
use nix::unistd::Pid;

use crate::home::{Home, PROGRAM};

/// Nothing here takes longer unless it is broken.
const PATIENCE: Duration = Duration::from_secs(10);
const LOOK: Duration = Duration::from_millis(10);

/// Waits until `find` has something.
#[track_caller]
pub fn wait_for<T>(what: &str, mut find: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = find() {
            return found;
        }
        assert!(Instant::now() < until, "{what}: not within {PATIENCE:?}");
        std::thread::sleep(LOOK);
    }
}

pub struct Terminal<'home> {
    /// It keeps its files there until it has ended.
    _home: &'home Home,
    dgxtop: Child,
    /// The side of the user: keys go in, the screen comes out.
    user: File,
    /// The side of the program, which the shell shares with it.
    program: OwnedFd,
    screen: Screen,
}

impl<'home> Terminal<'home> {
    /// Starts dgxtop on a terminal of its own.
    pub fn start(home: &'home Home, arguments: &[&str]) -> Self {
        let screen = Screen::new(160, 50);
        let size = Winsize {
            ws_col: 160,
            ws_row: 50,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pty = openpty(Some(&size), None).unwrap();
        // A dgxtop that holds the user's side as well never sees it close.
        for side in [&pty.master, &pty.slave] {
            fcntl(side, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).unwrap();
        }
        fcntl(&pty.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
        let output = || Stdio::from(pty.slave.try_clone().unwrap());
        // It makes the terminal dgxtop's own and becomes dgxtop itself.
        let dgxtop = home
            .command("setsid")
            .args(["--ctty", PROGRAM])
            .args(arguments)
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8")
            .stdin(output())
            .stdout(output())
            .stderr(output())
            .spawn()
            .unwrap();
        Self {
            _home: home,
            dgxtop,
            user: File::from(pty.master),
            program: pty.slave,
            screen,
        }
    }

    pub fn pid(&self) -> Pid {
        pid(self.dgxtop.id())
    }

    pub fn press(&mut self, keys: &[u8]) {
        self.user.write_all(keys).unwrap();
    }

    pub fn resize(&mut self, columns: usize, rows: usize) {
        self.screen.resize(columns, rows);
        let size = ["rows", &rows.to_string(), "cols", &columns.to_string()];
        let mut stty = Command::new("stty");
        stty.args(size).stdin(self.user.try_clone().unwrap());
        assert!(stty.status().unwrap().success());
    }

    /// The user's terminal closes, as when a connection breaks.
    pub fn hang_up(&mut self) {
        self.user = File::open("/dev/null").unwrap();
    }

    /// Takes in what dgxtop has sent; how many bytes.
    fn look(&mut self) -> usize {
        let mut bytes = vec![0; 1 << 16];
        let mut taken = 0;
        loop {
            match self.user.read(&mut bytes) {
                Ok(0) => return taken,
                Ok(count) => {
                    taken += count;
                    self.screen.take(&bytes[..count]);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return taken,
            }
        }
    }

    /// Waits until `words` stand on the screen.
    #[track_caller]
    pub fn shows(&mut self, words: &str) {
        let until = Instant::now() + PATIENCE;
        while !self.text().contains(words) {
            let text = self.text();
            assert!(Instant::now() < until, "no {words:?} on\n{text}");
            std::thread::sleep(LOOK);
        }
    }

    pub fn text(&mut self) -> String {
        self.look();
        self.screen.text()
    }

    /// Whether something moves on the screen within the time.
    pub fn is_alive(&mut self, within: Duration) -> bool {
        self.look();
        std::thread::sleep(within);
        self.look() > 0
    }

    /// Reads nothing until the terminal takes nothing more.
    pub fn stop_reading(&self) {
        wait_for("a full terminal", || {
            let mut program = [PollFd::new(self.program.as_fd(), PollFlags::POLLOUT)];
            let is_full = poll(&mut program, PollTimeout::ZERO).unwrap() == 0;
            is_full.then_some(())
        });
    }

    /// Waits for the end of dgxtop, reading what it still sends if `reads`.
    #[track_caller]
    pub fn end(&mut self, reads: bool) -> ExitStatus {
        wait_for("the end", || {
            if reads {
                self.look();
            }
            self.dgxtop.try_wait().unwrap()
        })
    }

    /// It ends well, and the shell finds its terminal as it left it.
    #[track_caller]
    pub fn ends_well(&mut self) {
        let begun = Instant::now();
        assert!(self.end(true).success(), "{}", self.text());
        let took = begun.elapsed();
        assert!(took < Duration::from_secs(3), "{took:?}");
        self.look();
        assert!(!self.screen.is_alternate, "the shell's screen is back");
        self.is_as_before();
    }

    #[track_caller]
    pub fn is_as_before(&self) {
        let mode = tcgetattr(&self.program).unwrap().local_flags;
        assert!(mode.contains(LocalFlags::ICANON | LocalFlags::ECHO));
        let flags = fcntl(&self.program, FcntlArg::F_GETFL).unwrap();
        assert!(!OFlag::from_bits_retain(flags).contains(OFlag::O_NONBLOCK));
    }

    /// The process in which it reads the file systems, not the one `known`.
    pub fn reader(&self, known: Option<Pid>) -> Pid {
        wait_for("a process for the file systems", || {
            let threads = fs::read_dir(format!("/proc/{}/task", self.pid())).unwrap();
            let children = threads
                .flatten()
                .filter_map(|thread| fs::read_to_string(thread.path().join("children")).ok());
            let children: String = children.collect();
            let mut children = children.split_whitespace().map(|id| id.parse().unwrap());
            children.find_map(|id: u32| {
                let command = fs::read_to_string(format!("/proc/{id}/cmdline")).ok()?;
                let found = Some(pid(id)).filter(|found| Some(*found) != known);
                found.filter(|_| command.contains("filesystem"))
            })
        })
    }
}

impl Drop for Terminal<'_> {
    fn drop(&mut self) {
        self.dgxtop.kill().unwrap_or_default();
        self.dgxtop.wait().map_or_default(drop);
    }
}

fn pid(id: u32) -> Pid {
    Pid::from_raw(id.cast_signed())
}

/// Only what a test started is ever sent a signal.
pub fn send(signal: Signal, process: Pid) {
    kill(process, signal).unwrap();
}

/// Waits until `process` is gone.
#[track_caller]
pub fn is_gone(process: Pid) {
    wait_for("the end of a process", || {
        kill(process, None).is_err().then_some(())
    });
}

/// What stands on the screen. It obeys what dgxtop uses of a terminal: text,
/// moves of the cursor, a cleared screen and the alternate one. Colors are
/// not kept.
struct Screen {
    rows: Vec<Vec<char>>,
    row: usize,
    column: usize,
    is_alternate: bool,
    /// Of a sequence or a letter whose rest is still to come.
    begun: Vec<u8>,
}

impl Screen {
    fn new(columns: usize, rows: usize) -> Self {
        Self {
            rows: vec![vec![' '; columns]; rows],
            row: 0,
            column: 0,
            is_alternate: false,
            begun: Vec::new(),
        }
    }

    /// Empties it at a new size. The rest of a letter that has begun is still
    /// on its way.
    fn resize(&mut self, columns: usize, rows: usize) {
        self.rows = vec![vec![' '; columns]; rows];
    }

    fn text(&self) -> String {
        let rows = self.rows.iter().map(|row| row.iter().collect::<String>());
        rows.collect::<Vec<_>>().join("\n")
    }

    fn take(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.begun.push(*byte);
            match self.begun.as_slice() {
                [0x1b] | [0x1b, b'['] => {}
                [0x1b, b'[', .., last] if !(b'@'..=b'~').contains(last) => {}
                [0x1b, b'[', parameters @ .., action] => {
                    let parameters = String::from_utf8(parameters.to_vec()).unwrap();
                    self.obey(&parameters, *action);
                    self.begun.clear();
                }
                letter => {
                    if let Ok(letter) = std::str::from_utf8(letter) {
                        let letter = letter.chars().next().unwrap();
                        self.put(letter);
                        self.begun.clear();
                    }
                }
            }
        }
    }

    fn put(&mut self, letter: char) {
        let place = self.rows.get_mut(self.row);
        if let Some(place) = place.and_then(|row| row.get_mut(self.column)) {
            *place = letter;
        }
        self.column += 1;
    }

    fn obey(&mut self, parameters: &str, action: u8) {
        let number = |index| {
            let number = parameters.split(';').nth(index);
            number
                .and_then(|number| number.parse::<usize>().ok())
                .unwrap_or(1)
        };
        match (parameters, action) {
            (_, b'H') => (self.row, self.column) = (number(0) - 1, number(1) - 1),
            (_, b'C') => self.column += number(0),
            ("2", b'J') => self.rows.iter_mut().for_each(|row| row.fill(' ')),
            ("?1049", _) => self.is_alternate = action == b'h',
            _ => {}
        }
    }
}
