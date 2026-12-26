//! What the shell hears of dgxtop, where the screen is not the place for it.

use std::fmt::Display;
use std::io::{self, Write};
use std::process::ExitCode;

use dgxtop_core::text::sanitize_message;

/// Exit status when what the user asked for is not possible.
pub const INVALID: u8 = 2;
/// Exit status when something else went wrong.
const FAILED: u8 = 1;

/// Why dgxtop did not do what it was started for.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    status: u8,
    message: String,
}

impl Failure {
    /// Something the user can set right: an option, a path, a file.
    pub fn invalid(why: impl Display) -> Self {
        Self {
            status: INVALID,
            message: why.to_string(),
        }
    }

    /// It in words, for a place other than the shell.
    pub fn into_words(self) -> String {
        self.message
    }

    /// Tells it, and ends dgxtop with its status.
    pub fn tell(&self) -> ExitCode {
        warn(&self.message);
        ExitCode::from(self.status)
    }
}

/// Any error is a failure of dgxtop unless it is said to be the user's
/// ([`Failure::invalid`]).
impl<E: Display> From<E> for Failure {
    fn from(why: E) -> Self {
        Self {
            status: FAILED,
            message: why.to_string(),
        }
    }
}

/// Tells the user something on standard error.
pub fn warn(message: &str) {
    let message = sanitize_message(message);
    // Nobody is left to hear that nobody hears it.
    writeln!(io::stderr(), "dgxtop: {message}").unwrap_or_default();
}

/// Writes `text` to standard output. A reader that has gone makes it a
/// failure without a word: `dgxtop --version | head -0`.
pub fn print(text: &str) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let written = stdout.write_all(text.as_bytes());
    match written.and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(FAILED),
    }
}
