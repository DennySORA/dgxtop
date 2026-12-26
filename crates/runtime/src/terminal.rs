//! The terminal: output that never blocks and the wait for input.
//!
//! A terminal that stops reading, such as a stopped tmux pane, must not
//! stop the screen's thread with it, so a write returns at once and says
//! how much was taken. `O_NONBLOCK` belongs to everyone who has the
//! terminal open, the shell too: it is put back when dgxtop leaves.
//!
//! Of a terminal that hangs up every read ends at once, and the input
//! library repeats such reads forever. So the wait for input is done here
//! with `poll`, which tells a hang-up apart.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dgxtop_core::ports::{InputGate, InputReadiness, TerminalTransport, Wake};
use nix::errno::Errno;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::eventfd::{EfdFlags, EventFd};
use nix::sys::stat::Mode;

/// The other side is gone: a terminal that hung up, a closed pipe.
const GONE: PollFlags = PollFlags::POLLHUP
    .union(PollFlags::POLLERR)
    .union(PollFlags::POLLNVAL);

/// What is so of each of `watched` within `timeout`; nothing when it passes
/// or a signal comes in between.
fn wait_for<const N: usize>(
    watched: [(BorrowedFd<'_>, PollFlags); N],
    timeout: Duration,
) -> io::Result<[PollFlags; N]> {
    // Rounded up: the last part of a millisecond must not become a loop
    // that never waits.
    let ms = u16::try_from(timeout.as_micros().div_ceil(1_000)).unwrap_or(u16::MAX);
    let mut watched = watched.map(|(fd, events)| PollFd::new(fd, events));
    match poll(&mut watched, PollTimeout::from(ms)) {
        Ok(_) | Err(Errno::EINTR) => {}
        Err(errno) => return Err(errno.into()),
    }
    Ok(watched.map(|fd| fd.revents().unwrap_or(PollFlags::empty())))
}

/// Writes to a terminal without ever waiting for it.
#[derive(Debug)]
pub struct NonBlockingTerminal {
    terminal: OwnedFd,
    /// As they were before.
    flags: OFlag,
}

impl NonBlockingTerminal {
    /// Of a terminal that is open, such as the standard output.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    pub fn from_borrowed(terminal: impl AsFd) -> io::Result<Self> {
        let terminal = terminal.as_fd().try_clone_to_owned()?;
        let flags = OFlag::from_bits_retain(fcntl(&terminal, FcntlArg::F_GETFL)?);
        let this = Self { terminal, flags };
        this.set_flags(flags | OFlag::O_NONBLOCK)?;
        Ok(this)
    }

    fn set_flags(&self, flags: OFlag) -> io::Result<()> {
        fcntl(&self.terminal, FcntlArg::F_SETFL(flags))?;
        Ok(())
    }
}

impl TerminalTransport for NonBlockingTerminal {
    fn write_nonblocking(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match nix::unistd::write(&self.terminal, bytes) {
            Err(Errno::EAGAIN | Errno::EINTR) => Ok(0),
            taken => Ok(taken?),
        }
    }

    fn wait_writable(&mut self, timeout: Duration) -> io::Result<bool> {
        let [now] = wait_for([(self.terminal.as_fd(), PollFlags::POLLOUT)], timeout)?;
        // What nobody reads any more counts as writable too.
        if now.intersects(GONE) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(now.contains(PollFlags::POLLOUT))
    }

    fn restore(&mut self) -> io::Result<()> {
        self.set_flags(self.flags)
    }
}

impl Drop for NonBlockingTerminal {
    fn drop(&mut self) {
        self.restore().unwrap_or_default();
    }
}

/// Ends the wait of the [`TtyInputGate`] it is of.
#[derive(Debug)]
struct GateWake(EventFd);

impl Wake for GateWake {
    fn wake(&self) {
        // It is full only when nobody has looked for a very long time, and
        // then it wakes already.
        self.0.write(1).unwrap_or_default();
    }
}

/// Waits for the terminal's input; the input library reads it.
#[derive(Debug)]
pub struct TtyInputGate {
    terminal: OwnedFd,
    wake: Arc<GateWake>,
}

impl TtyInputGate {
    /// Of the terminal the input library reads: the standard input, or the
    /// terminal dgxtop was started from when that is no terminal.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    pub fn controlling_terminal() -> io::Result<Self> {
        let stdin = io::stdin();
        if nix::unistd::isatty(&stdin).unwrap_or(false) {
            return Self::from_borrowed(&stdin);
        }
        let flags = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOCTTY;
        Self::over(nix::fcntl::open("/dev/tty", flags, Mode::empty())?)
    }

    /// Of anything open that can be read.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the call fails.
    pub fn from_borrowed(terminal: impl AsFd) -> io::Result<Self> {
        Self::over(terminal.as_fd().try_clone_to_owned()?)
    }

    fn over(terminal: OwnedFd) -> io::Result<Self> {
        let flags = EfdFlags::EFD_CLOEXEC | EfdFlags::EFD_NONBLOCK;
        let wake = Arc::new(GateWake(EventFd::from_flags(flags)?));
        Ok(Self { terminal, wake })
    }

    /// Ends the waits from another thread.
    #[must_use]
    pub fn waker(&self) -> Arc<dyn Wake> {
        Arc::clone(&self.wake) as Arc<dyn Wake>
    }

    /// What is so of the terminal, and whether somebody woke the gate.
    fn look(&self, wanted: PollFlags, timeout: Duration) -> io::Result<(PollFlags, bool)> {
        let wake = &self.wake.0;
        let watched = [
            (self.terminal.as_fd(), wanted),
            (wake.as_fd(), PollFlags::POLLIN),
        ];
        let [terminal, woken] = wait_for(watched, timeout)?;
        let is_woken = woken.contains(PollFlags::POLLIN);
        if is_woken {
            // However often it was woken, that was one.
            wake.read().unwrap_or_default();
        }
        Ok((terminal, is_woken))
    }
}

impl InputGate for TtyInputGate {
    fn wait(&mut self, timeout: Duration) -> io::Result<InputReadiness> {
        let (terminal, is_woken) = self.look(PollFlags::POLLIN, timeout)?;
        // What hung up can be read as well, to its end.
        Ok(if terminal.intersects(GONE) {
            InputReadiness::HungUp
        } else if terminal.contains(PollFlags::POLLIN) {
            InputReadiness::Readable
        } else if is_woken {
            InputReadiness::Woken
        } else {
            InputReadiness::TimedOut
        })
    }

    fn wait_for_hang_up(&mut self, timeout: Duration) -> io::Result<bool> {
        // A hang-up is told also to who asks for nothing.
        let (terminal, _) = self.look(PollFlags::empty(), timeout)?;
        Ok(terminal.intersects(GONE))
    }

    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match nix::unistd::read(&self.terminal, bytes) {
            Err(Errno::EAGAIN | Errno::EINTR) => Ok(0),
            taken => Ok(taken?),
        }
    }
}

/// Whether `terminal` is a serial line, where every byte takes its time.
#[must_use]
pub fn is_serial(terminal: impl AsFd) -> bool {
    nix::unistd::ttyname(terminal).is_ok_and(|name| is_serial_name(&name))
}

/// `/dev/ttyS0`, `/dev/ttyUSB0`, `/dev/hvc0`; `/dev/tty1` is the screen of
/// the machine and `/dev/pts/1` a window somewhere.
fn is_serial_name(name: &Path) -> bool {
    let name = name.strip_prefix("/dev").unwrap_or(name).to_string_lossy();
    let after = name.strip_prefix("tty").map(|rest| rest.chars().next());
    name.starts_with("hvc") || after.flatten().is_some_and(|it| it.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use nix::pty::openpty;
    use nix::sys::termios::{SetArg, cfmakeraw, tcgetattr, tcsetattr};
    use nix::unistd::{pipe2, read, write};

    use super::*;

    const SHORT: Duration = Duration::from_millis(30);
    const LONG: Duration = Duration::from_secs(5);

    fn pipe() -> (OwnedFd, OwnedFd) {
        pipe2(OFlag::O_CLOEXEC).unwrap()
    }

    fn is_nonblocking(fd: &OwnedFd) -> bool {
        let flags = OFlag::from_bits_retain(fcntl(fd, FcntlArg::F_GETFL).unwrap());
        flags.contains(OFlag::O_NONBLOCK)
    }

    /// How long `act` took, with what it answered.
    fn timed<T>(act: impl FnOnce() -> T) -> (T, Duration) {
        let begun = Instant::now();
        let answer = act();
        (answer, begun.elapsed())
    }

    #[test]
    fn a_terminal_that_does_not_read_takes_nothing_and_blocks_nobody() {
        let (reader, writer) = pipe();
        let mut terminal = NonBlockingTerminal::from_borrowed(&writer).unwrap();
        while terminal.write_nonblocking(&[b'x'; 8192]).unwrap() > 0 {}
        let (is_writable, waited) = timed(|| terminal.wait_writable(SHORT).unwrap());
        assert!(!is_writable);
        assert!(waited >= SHORT && waited < LONG, "{waited:?}");
        // It reads again.
        read(&reader, &mut vec![0; 1 << 20]).unwrap();
        assert!(terminal.wait_writable(LONG).unwrap());
        assert_eq!(terminal.write_nonblocking(b"more").unwrap(), 4);
        // It is gone.
        drop(reader);
        let refused = terminal.write_nonblocking(b"x").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::BrokenPipe);
        assert!(terminal.wait_writable(LONG).is_err());
    }

    #[test]
    fn the_shell_gets_its_terminal_back_as_it_was() {
        let (_reader, writer) = pipe();
        let mut terminal = NonBlockingTerminal::from_borrowed(&writer).unwrap();
        assert!(is_nonblocking(&writer));
        terminal.restore().unwrap();
        assert!(!is_nonblocking(&writer));
        drop(NonBlockingTerminal::from_borrowed(&writer).unwrap());
        assert!(!is_nonblocking(&writer), "also when dgxtop panics");
    }

    #[test]
    fn a_wait_shorter_than_a_millisecond_waits() {
        let (reader, _writer) = pipe();
        let mut gate = TtyInputGate::from_borrowed(&reader).unwrap();
        let (now, waited) = timed(|| gate.wait(Duration::from_micros(300)).unwrap());
        assert_eq!(now, InputReadiness::TimedOut);
        assert!(waited >= Duration::from_micros(300), "{waited:?}");
    }

    #[test]
    fn input_ends_the_wait_and_stays_to_be_read() {
        let (reader, writer) = pipe();
        let mut gate = TtyInputGate::from_borrowed(&reader).unwrap();
        write(&writer, b"q").unwrap();
        assert_eq!(gate.wait(LONG).unwrap(), InputReadiness::Readable);
        // Who waits for a hang-up is not disturbed by it.
        let (is_gone, waited) = timed(|| gate.wait_for_hang_up(SHORT).unwrap());
        assert!(!is_gone && waited >= SHORT, "{waited:?}");
        let mut key = [0; 4];
        assert_eq!((gate.read(&mut key).unwrap(), key[0]), (1, b'q'));
    }

    #[test]
    fn a_serial_line_is_told_from_a_window() {
        for (name, is_so) in [
            ("/dev/ttyS0", true),
            ("/dev/ttyUSB1", true),
            ("/dev/ttyAMA0", true),
            ("/dev/hvc0", true),
            ("/dev/tty1", false),
            ("/dev/tty", false),
            ("/dev/pts/3", false),
        ] {
            assert_eq!(is_serial_name(Path::new(name)), is_so, "{name}");
        }
        let pty = openpty(None, None).unwrap();
        assert!(!is_serial(&pty.slave));
    }

    #[test]
    fn a_wake_ends_one_wait_and_input_comes_first() {
        let (reader, writer) = pipe();
        let mut gate = TtyInputGate::from_borrowed(&reader).unwrap();
        let waker = gate.waker();
        std::thread::scope(|scope| {
            scope.spawn(|| waker.wake());
            assert_eq!(gate.wait(LONG).unwrap(), InputReadiness::Woken);
        });
        waker.wake();
        waker.wake();
        assert_eq!(gate.wait(LONG).unwrap(), InputReadiness::Woken);
        assert_eq!(gate.wait(SHORT).unwrap(), InputReadiness::TimedOut);
        waker.wake();
        write(&writer, b"q").unwrap();
        assert_eq!(gate.wait(LONG).unwrap(), InputReadiness::Readable);
        // Input that stays unread does not keep a wake waiting.
        waker.wake();
        let (is_gone, waited) = timed(|| gate.wait_for_hang_up(LONG).unwrap());
        assert!(!is_gone && waited < LONG, "{waited:?}");
    }

    #[test]
    fn a_terminal_that_hangs_up_says_so_even_with_input_left() {
        let pty = openpty(None, None).unwrap();
        // As on the screen, where a key counts without a line's end.
        let mut mode = tcgetattr(&pty.slave).unwrap();
        cfmakeraw(&mut mode);
        tcsetattr(&pty.slave, SetArg::TCSANOW, &mode).unwrap();
        let mut gate = TtyInputGate::from_borrowed(&pty.slave).unwrap();
        assert_eq!(gate.wait(SHORT).unwrap(), InputReadiness::TimedOut);
        write(&pty.master, b"k").unwrap();
        assert_eq!(gate.wait(LONG).unwrap(), InputReadiness::Readable);
        drop(pty.master);
        assert_eq!(gate.wait(LONG).unwrap(), InputReadiness::HungUp);
        let (is_gone, waited) = timed(|| gate.wait_for_hang_up(LONG).unwrap());
        assert!(is_gone && waited < LONG, "{waited:?}");
    }
}
