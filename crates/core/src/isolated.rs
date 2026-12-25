//! Work whose panic is its own end and nobody else's.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local! {
    static ISOLATED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the running code is [`isolated`]: its panic does not end the
/// program, so the panic hook leaves the terminal as it is.
#[must_use]
pub fn is_isolated() -> bool {
    ISOLATED.get()
}

/// Runs `work`; a panic ends it alone. What `work` was changing at that
/// moment is broken: the caller throws it away.
///
/// # Errors
///
/// Returns the message of the panic.
pub fn isolated<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    let outside = ISOLATED.replace(true);
    let result = catch_unwind(AssertUnwindSafe(work));
    ISOLATED.set(outside);
    result.map_err(|panic| {
        panic
            .downcast_ref::<&str>()
            .map(|message| (*message).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic without a message".to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_its_message_and_ends_the_isolation() {
        let nested = isolated(|| {
            assert_eq!(
                isolated(|| panic!("inner")),
                Err::<(), _>("inner".to_owned())
            );
            assert!(is_isolated());
            panic!("boom {}", 42)
        });
        assert_eq!(nested, Err::<(), _>("boom 42".to_owned()));
        assert!(!is_isolated());
        assert_eq!(isolated(|| 7), Ok(7));
    }
}
