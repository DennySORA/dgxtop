//! The program itself, as its user runs it: what it answers in the shell
//! ([`cli`]) and how it behaves on a terminal ([`pty`]).
//!
//! Every run has a home of its own and signals nothing but what it started.
//! The runs on a terminal take a few seconds and are asked for: `just e2e`.

// A test program: what goes wrong in its helpers fails the test, and the
// lints of `clippy.toml` allow that where it is a test's.
#![cfg(test)]

mod cli;
mod home;
mod pty;
mod terminal;
