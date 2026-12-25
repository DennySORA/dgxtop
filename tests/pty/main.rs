//! PTY suite: runs the real `dgxtop` binary inside a pseudo terminal against
//! the shipped replay fixture (simulated data, isolated temporary HOME/XDG
//! directories) and checks keyboard handling, terminal restoration,
//! non-blocking output under a stalled reader, and what becomes of its
//! child processes. Only processes the suite started are ever signalled.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::pty::{OpenptyResult, Winsize, openpty};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

const BINARY: &str = env!("CARGO_BIN_EXE_dgxtop");

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../adapters/fixtures/replay/demo.json")
}

/// Temporary HOME/XDG tree so the binary never touches the real user files.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or_default(|elapsed| elapsed.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "dgxtop-pty-{label}-{}-{unique}",
            std::process::id()
        ));
        for sub in ["home", "config", "state"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        Self { root }
    }

    fn apply(&self, command: &mut Command) {
        command
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8");
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).unwrap_or_default();
    }
}

/// A child process attached to the slave side of a PTY.
struct PtySession {
    child: Child,
    master: std::fs::File,
    output: Vec<u8>,
    sandbox: Sandbox,
}

impl PtySession {
    fn spawn(label: &str, columns: u16, rows: u16, arguments: &[&str]) -> Self {
        Self::spawn_in(Sandbox::new(label), (columns, rows), arguments)
    }

    fn spawn_in(sandbox: Sandbox, (columns, rows): (u16, u16), arguments: &[&str]) -> Self {
        let size = Winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let OpenptyResult { master, slave } = openpty(Some(&size), None).unwrap();
        // openpty(3) descriptors are inherited across exec: a child holding a
        // copy of the master would keep the terminal from ever hanging up.
        for descriptor in [&master, &slave] {
            fcntl(descriptor, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).unwrap();
        }
        let flags = OFlag::from_bits_truncate(fcntl(&master, FcntlArg::F_GETFL).unwrap());
        fcntl(&master, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)).unwrap();
        // `setsid --ctty` makes the child a session leader with the PTY as
        // its controlling terminal and then becomes the binary itself: the
        // child leads no process group, so it does not fork and `child` is
        // dgxtop's own process.
        let mut command = Command::new("setsid");
        command.arg("--ctty").arg(BINARY).args(arguments);
        sandbox.apply(&mut command);
        command
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        let child = command.spawn().unwrap();
        Self {
            child,
            master: std::fs::File::from(master),
            output: Vec::new(),
            sandbox,
        }
    }

    /// Reads everything currently available (non-blocking).
    fn drain(&mut self) {
        let mut buffer = vec![0u8; 65536];
        loop {
            match self.master.read(&mut buffer) {
                Ok(0) => return,
                Ok(read) => self.output.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return,
                // EIO once the child closed the slave.
                Err(_) => return,
            }
        }
    }

    fn text(&self) -> String {
        strip_escapes(&String::from_utf8_lossy(&self.output))
    }

    fn wait_for_text(&mut self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            self.drain();
            if self.text().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
        self.master.flush().unwrap();
    }

    fn resize(&self, columns: u16, rows: u16) {
        let size = rustix::termios::Winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        rustix::termios::tcsetwinsize(&self.master, size).unwrap();
    }

    fn signal(&self, signal: Signal) {
        kill(pid_of(self.child.id()), signal).unwrap();
    }

    /// The process dgxtop reads the file systems in, other than `known`.
    fn filesystem_child(&mut self, known: Option<Pid>) -> Pid {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let found = children_of(self.child.id())
                .into_iter()
                .find(|(pid, command)| command.contains("filesystem") && Some(*pid) != known);
            if let Some((pid, _)) = found {
                return pid;
            }
            assert!(Instant::now() < deadline, "no such process");
            self.drain();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits for exit while draining output; `None` on timeout.
    fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                self.drain();
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            // Only our own disposable child is ever signalled.
            self.child.kill().unwrap_or_default();
            self.child.wait().unwrap_or_default();
        }
    }
}

fn pid_of(id: u32) -> Pid {
    Pid::from_raw(i32::try_from(id).unwrap())
}

/// The running child processes of `parent` with their command lines.
fn children_of(parent: u32) -> Vec<(Pid, String)> {
    let mut children = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(id) = entry.file_name().to_str().and_then(|id| id.parse().ok()) else {
            continue;
        };
        let read = |file: &str| std::fs::read_to_string(entry.path().join(file));
        // "pid (name) state parent …"
        if let Ok(stat) = read("stat")
            && let Some((_, rest)) = stat.rsplit_once(") ")
            && !rest.starts_with('Z')
            && rest.split(' ').nth(1) == Some(&parent.to_string())
        {
            children.push((pid_of(id), read("cmdline").unwrap_or_default()));
        }
    }
    children
}

/// Waits until a process is gone.
fn ends(pid: Pid) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while kill(pid, None).is_ok() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Removes CSI/OSC escape sequences so assertions see plain text.
fn strip_escapes(input: &str) -> String {
    dgxtop_core::text::sanitize_display(input, usize::MAX)
}

fn replay_args(fixture: &Path) -> Vec<String> {
    vec!["--replay".to_owned(), fixture.display().to_string()]
}

fn spawn_replay(label: &str, columns: u16, rows: u16) -> PtySession {
    let arguments = replay_args(&fixture());
    let borrowed: Vec<&str> = arguments.iter().map(String::as_str).collect();
    PtySession::spawn(label, columns, rows, &borrowed)
}

const STARTUP: Duration = Duration::from_secs(10);

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn live_mode_without_gpu_starts_and_quits() {
    // The real adapters (procfs, hwmon, thermal, powercap, network,
    // filesystem); NVML is not started (AT01, AT12: no GPU never
    // blocks startup and is explained instead of shown as zero).
    let mut session = PtySession::spawn("live", 160, 50, &["--no-gpu"]);
    assert!(
        session.wait_for_text("Overview", STARTUP),
        "no overview: {}",
        session.text()
    );
    assert!(
        session.wait_for_text("CPU", STARTUP),
        "no CPU panel: {}",
        session.text()
    );
    assert!(
        session.wait_for_text("GPU monitoring disabled", STARTUP),
        "GPU state not explained: {}",
        session.text()
    );
    assert!(
        !session.text().to_lowercase().contains("replay"),
        "live data must not be labeled replay"
    );
    session.send(b"q");
    let status = session
        .wait_exit(Duration::from_secs(5))
        .expect("q did not exit within 5 s");
    assert!(status.success(), "exit status {status:?}");
    assert!(String::from_utf8_lossy(&session.output).contains("\u{1b}[?1049l"));
}

/// What is changed right before the quit is what the next start finds, and
/// the file an earlier dgxtop left stays beside it. A run that changes
/// nothing leaves the file as it is.
#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn a_changed_setting_is_saved_beside_the_earlier_file() {
    const EARLIER: &str = r#"{"schema_version": 2, "revision": 41,
        "sampling": {"interval_ms": 2000, "stale_factor": 3}, "viewer": {"theme": "amber"}}"#;
    let mut sandbox = Sandbox::new("settings");
    let folder = sandbox.root.join("config/dgxtop/v2");
    let file = folder.join("config.json");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&file, EARLIER).unwrap();
    for keys in [b"q".as_slice(), b"+q"] {
        assert_eq!(std::fs::read_to_string(&file).unwrap(), EARLIER);
        let mut session = PtySession::spawn_in(sandbox, (160, 50), &["--no-gpu"]);
        assert!(session.wait_for_text("Overview", STARTUP));
        session.send(keys);
        let status = session.wait_exit(Duration::from_secs(5));
        assert!(status.expect("q did not end it").success());
        sandbox = std::mem::replace(&mut session.sandbox, Sandbox::new("settings-done"));
    }
    let saved = std::fs::read_to_string(&file).unwrap();
    for expected in [
        "\"interval_ms\": 1000",
        "\"theme\": \"amber\"",
        "\"gpu_enabled\": true",
    ] {
        assert!(saved.contains(expected), "{expected} is not in {saved}");
    }
    assert!(!saved.contains("revision"), "{saved}");
    let kept = std::fs::read_to_string(folder.join("config.json.before-3")).unwrap();
    assert_eq!(kept, EARLIER);
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn a_broken_child_is_replaced_and_a_frozen_one_holds_neither_screen_nor_exit() {
    let mut session = PtySession::spawn("frozen", 160, 50, &["--no-gpu"]);
    assert!(session.wait_for_text("Overview", STARTUP));
    let first = session.filesystem_child(None);
    kill(first, Signal::SIGKILL).unwrap();
    let second = session.filesystem_child(Some(first));

    // It hangs as in a dead network mount: it does not even see its pipe.
    kill(second, Signal::SIGSTOP).unwrap();
    for view in [b"3", b"1"] {
        let seen = session.output.len();
        session.send(view);
        std::thread::sleep(Duration::from_millis(1_200));
        session.drain();
        assert!(session.output.len() > seen, "the screen stands still");
    }
    session.send(b"q");
    let status = session.wait_exit(Duration::from_secs(1));
    assert!(status.expect("a frozen child holds the exit").success());
    assert!(ends(second), "it outlives dgxtop");
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn a_hung_child_does_not_outlive_a_killed_dgxtop() {
    let mut session = PtySession::spawn("orphan", 160, 50, &["--no-gpu"]);
    assert!(session.wait_for_text("Overview", STARTUP));
    let child = session.filesystem_child(None);
    kill(child, Signal::SIGSTOP).unwrap();
    session.signal(Signal::SIGKILL);
    assert!(session.wait_exit(Duration::from_secs(5)).is_some());
    assert!(ends(child));
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn sigterm_ends_it_like_q() {
    let mut session = spawn_replay("sigterm", 160, 50);
    assert!(session.wait_for_text("Overview", STARTUP));
    session.signal(Signal::SIGTERM);
    let status = session.wait_exit(Duration::from_secs(5));
    assert!(status.expect("SIGTERM did not end it").success());
    assert!(String::from_utf8_lossy(&session.output).contains("\u{1b}[?1049l"));
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn replay_starts_shows_simulated_label_and_quits_with_q() {
    let mut session = spawn_replay("quit", 160, 50);
    assert!(
        session.wait_for_text("Overview", STARTUP),
        "no overview: {}",
        session.text()
    );
    assert!(
        session.wait_for_text("REPLAY", STARTUP),
        "replay namespace not labeled: {}",
        session.text()
    );
    session.send(b"q");
    let status = session
        .wait_exit(Duration::from_secs(5))
        .expect("q did not exit within 5 s");
    assert!(status.success(), "exit status {status:?}");
    // Alternate screen left: the terminal was restored.
    assert!(String::from_utf8_lossy(&session.output).contains("\u{1b}[?1049l"));
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn ctrl_c_quits_even_in_filter_mode_where_q_is_text() {
    let mut session = spawn_replay("filter", 160, 50);
    assert!(session.wait_for_text("Overview", STARTUP));
    session.send(b"3");
    session.send(b"/");
    session.send(b"q");
    assert!(
        session.wait_exit(Duration::from_millis(800)).is_none(),
        "q in filter mode must be text"
    );
    session.send(b"\x03");
    let status = session
        .wait_exit(Duration::from_secs(5))
        .expect("Ctrl-C did not exit");
    assert!(status.success());
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn tiny_terminal_shows_size_notice_and_still_quits() {
    let mut session = spawn_replay("tiny", 30, 8);
    assert!(
        session.wait_for_text("too small", STARTUP),
        "{}",
        session.text()
    );
    session.send(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).is_some());
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn resize_churn_keeps_running_and_quits() {
    let mut session = spawn_replay("resize", 160, 50);
    assert!(session.wait_for_text("Overview", STARTUP));
    for (columns, rows) in [(100, 30), (80, 24), (40, 10), (20, 5), (160, 50), (120, 40)] {
        session.resize(columns, rows);
        std::thread::sleep(Duration::from_millis(150));
        session.drain();
    }
    assert!(
        session.child.try_wait().unwrap().is_none(),
        "crashed during resize churn"
    );
    session.send(b"q");
    assert!(session.wait_exit(Duration::from_secs(5)).is_some());
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn stalled_reader_for_thirty_seconds_does_not_block_quit() {
    let mut session = spawn_replay("stall", 160, 50);
    assert!(session.wait_for_text("Overview", STARTUP));
    // Stop reading the PTY for 30 s: the kernel buffer fills and the
    // application's writes would block if they were not non-blocking.
    std::thread::sleep(Duration::from_secs(30));
    assert!(
        session.child.try_wait().unwrap().is_none(),
        "exited while the reader was stalled"
    );
    session.send(b"q");
    let started = Instant::now();
    let status = session
        .wait_exit(Duration::from_secs(5))
        .expect("q not handled after a 30 s stall");
    assert!(status.success());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
#[ignore = "end-to-end PTY run (opt-in): cargo test --test pty -- --ignored"]
fn hangup_of_the_terminal_ends_the_process() {
    let mut session = spawn_replay("hangup", 120, 40);
    assert!(session.wait_for_text("Overview", STARTUP));
    // Replace the master with /dev/null so the PTY master closes (EIO on the slave side).
    let null = std::fs::File::open("/dev/null").unwrap();
    drop(std::mem::replace(&mut session.master, null));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut exited = false;
    while Instant::now() < deadline {
        if session.child.try_wait().unwrap().is_some() {
            exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(exited, "process kept running after the terminal hung up");
}
