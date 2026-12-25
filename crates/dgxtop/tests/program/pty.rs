//! dgxtop on a terminal: it shows the machine, takes keys, and gives the
//! terminal back whatever happens around it.

use std::fs;
use std::time::Duration;

use nix::sys::signal::Signal;

use crate::home::{DEMO, Home};
use crate::terminal::{Terminal, is_gone, send};

const REPLAY: [&str; 2] = ["--replay", DEMO];

#[test]
#[ignore = "on a terminal: just e2e"]
fn this_host_is_shown_and_the_terminal_given_back() {
    let home = Home::new("host");
    let mut terminal = Terminal::start(&home, &["--no-gpu"]);
    terminal.shows("the GPUs are not read: turned off in the Settings");
    terminal.shows("CPU");
    assert!(!terminal.text().contains("REPLAY"));
    terminal.press(b"q");
    terminal.ends_well();
}

/// What is changed right before the quit is what the next start finds, and
/// what an earlier dgxtop left stays beside it. Without a change the file
/// stays as it is.
#[test]
#[ignore = "on a terminal: just e2e"]
fn a_changed_setting_is_saved_beside_the_earlier_file() {
    const EARLIER: &str = r#"{"schema_version": 2, "revision": 41,
        "sampling": {"interval_ms": 2000, "stale_factor": 3}, "viewer": {"theme": "amber"}}"#;
    let home = Home::new("saved");
    let settings = home.settings();
    home.configure(EARLIER);
    for keys in ["q", "+q"] {
        assert_eq!(fs::read_to_string(&settings).unwrap(), EARLIER);
        let mut terminal = Terminal::start(&home, &["--no-gpu"]);
        terminal.shows("CPU");
        terminal.press(keys.as_bytes());
        terminal.ends_well();
    }
    let saved = fs::read_to_string(&settings).unwrap();
    for value in [
        r#""interval_ms": 1000"#,
        r#""theme": "amber""#,
        r#""gpu_enabled": true"#,
    ] {
        assert!(saved.contains(value), "no {value} in {saved}");
    }
    assert!(!saved.contains("revision"), "{saved}");
    let earlier = settings.with_file_name("config.json.before-3");
    assert_eq!(fs::read_to_string(earlier).unwrap(), EARLIER);
}

#[test]
#[ignore = "on a terminal: just e2e"]
fn a_broken_reader_is_replaced_and_a_frozen_one_holds_nothing_up() {
    let home = Home::new("frozen");
    let mut terminal = Terminal::start(&home, &["--no-gpu"]);
    terminal.shows("CPU");
    let first = terminal.reader(None);
    send(Signal::SIGKILL, first);
    let second = terminal.reader(Some(first));
    // As on a dead network mount: it does not even see its pipe.
    send(Signal::SIGSTOP, second);
    for _ in 0..2 {
        assert!(terminal.is_alive(Duration::from_millis(1_300)));
    }
    terminal.press(b"q");
    terminal.ends_well();
    is_gone(second);
}

#[test]
#[ignore = "on a terminal: just e2e"]
fn a_signal_ends_it_like_q() {
    let home = Home::new("signal");
    let mut terminal = Terminal::start(&home, &REPLAY);
    terminal.shows("REPLAY");
    send(Signal::SIGTERM, terminal.pid());
    terminal.ends_well();
}

#[test]
#[ignore = "on a terminal: just e2e"]
fn a_terminal_that_goes_away_ends_it() {
    let home = Home::new("gone");
    let mut terminal = Terminal::start(&home, &REPLAY);
    terminal.shows("REPLAY");
    terminal.hang_up();
    terminal.end(false);
}

/// As in a stopped tmux pane: the kernel's buffer is full and stays so.
#[test]
#[ignore = "on a terminal: just e2e"]
fn a_terminal_that_is_not_read_holds_nothing_up() {
    let mut arguments = REPLAY.to_vec();
    arguments.extend(["--interval", "0.1"]);
    let home = Home::new("unread");
    let mut terminal = Terminal::start(&home, &arguments);
    terminal.shows("REPLAY");
    terminal.stop_reading();
    terminal.press(b"q");
    assert!(terminal.end(false).success());
    terminal.is_as_before();
}

#[test]
#[ignore = "on a terminal: just e2e"]
fn a_new_size_is_drawn_anew() {
    let home = Home::new("size");
    let mut terminal = Terminal::start(&home, &REPLAY);
    terminal.shows("Overview");
    terminal.resize(30, 8);
    terminal.shows("too small");
    for (columns, rows) in [(100, 30), (20, 5), (80, 24), (120, 40)] {
        terminal.resize(columns, rows);
    }
    terminal.shows("Overview");
    assert!(!terminal.text().contains("too small"));
    terminal.press(b"\x03");
    terminal.ends_well();
}
