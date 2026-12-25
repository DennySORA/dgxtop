//! Bytes on their way to a terminal that may not read.
//!
//! A frame is handed over whole and written as far as the terminal takes it;
//! the next one is only made once the last has left. So frames never mix, an
//! escape sequence is never cut, and keys keep working while the terminal
//! stands still.

use std::io;
use std::time::Duration;

use dgxtop_core::ports::TerminalTransport;

use super::clock::LoopClock;

/// Room kept between two frames.
const KEPT_CAPACITY: usize = 64 * 1024;
/// The longest wait for the terminal in one piece at the end.
const DRAIN_SLICE: Duration = Duration::from_millis(10);

pub(super) struct Output {
    transport: Box<dyn TerminalTransport>,
    bytes: Vec<u8>,
    sent: usize,
}

impl Output {
    pub(super) const fn new(transport: Box<dyn TerminalTransport>) -> Self {
        Self {
            transport,
            bytes: Vec::new(),
            sent: 0,
        }
    }

    /// Where the bytes of the next frame go.
    pub(super) const fn bytes_mut(&mut self) -> &mut Vec<u8> {
        &mut self.bytes
    }

    pub(super) const fn is_pending(&self) -> bool {
        self.sent < self.bytes.len()
    }

    /// Writes what the terminal takes now; whether everything has left.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the terminal is gone.
    pub(super) fn flush(&mut self) -> io::Result<bool> {
        while let Some(rest) = self.bytes.get(self.sent..).filter(|rest| !rest.is_empty()) {
            match self.transport.write_nonblocking(rest) {
                Ok(0) => return Ok(false),
                Ok(taken) => self.sent += taken,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        self.bytes.clear();
        self.bytes.shrink_to(KEPT_CAPACITY);
        self.sent = 0;
        Ok(true)
    }

    /// Writes everything until `deadline`; whether it all left in time.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error when the terminal is gone.
    pub(super) fn drain(&mut self, deadline: Duration, clock: &dyn LoopClock) -> io::Result<bool> {
        loop {
            if self.flush()? {
                return Ok(true);
            }
            let left = deadline.saturating_sub(clock.now());
            if left.is_zero() {
                return Ok(false);
            }
            self.transport.wait_writable(left.min(DRAIN_SLICE))?;
        }
    }

    /// Gives the terminal back as it was.
    pub(super) fn restore(&mut self) {
        // Nothing is left to do about a terminal that is gone.
        self.transport.restore().unwrap_or_default();
    }
}
