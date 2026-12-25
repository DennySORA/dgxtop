//! Process-level probes shared by every scenario: the suite-wide serial
//! lock, private temporary directories, bounded polling, and `/proc`
//! counters for descriptor/thread leak checks.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Poll step of [`wait_until`].
const POLL_STEP: Duration = Duration::from_millis(5);

/// Serializes the scenarios: they count process-wide descriptors and
/// threads and spawn child processes, so two of them must never overlap.
pub fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Private (0700) directory under the system temp dir, removed on drop.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "dgxtop-faults-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("restrict temp dir");
        Self { path }
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.path).unwrap_or_default();
    }
}

/// Polls `condition` until it holds; panics with `what` after `timeout`.
pub fn wait_until(what: &str, timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "timed out after {timeout:?} waiting for {what}"
        );
        std::thread::sleep(POLL_STEP);
    }
}

/// Open descriptors of this test process.
pub fn open_descriptor_count() -> usize {
    std::fs::read_dir("/proc/self/fd")
        .expect("read /proc/self/fd")
        .count()
}

/// Thread-name prefixes of everything a rig starts: the Manager thread, the
/// runtime's pools/actors (`<pool>-<index>`) and the supervisor thread.
/// libtest's own threads are named after tests (`module::test`) and are
/// deliberately not counted: they come and go as tests are scheduled.
const RIG_THREAD_PREFIXES: [&str; 5] = [
    "fault-manager",
    "dgxtop-supervis",
    "state-",
    "collector-",
    "config-",
];

fn thread_names() -> Vec<String> {
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return Vec::new();
    };
    tasks
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("comm")).ok())
        .map(|comm| comm.trim_end().to_owned())
        .collect()
}

/// Threads started by a rig that are still alive.
pub fn rig_threads() -> Vec<String> {
    thread_names()
        .into_iter()
        .filter(|name| {
            RIG_THREAD_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

pub fn own_pid() -> i32 {
    i32::try_from(std::process::id()).expect("pid fits i32")
}

/// Parent of `pid`, or `None` once the process is gone (reaped).
pub fn parent_of(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.rfind(')')?;
    stat.get(close + 1..)?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// Whether `pid` is still an unreaped child (alive or zombie) of this test.
pub fn is_unreaped_child(pid: i32) -> bool {
    parent_of(pid) == Some(own_pid())
}

/// Waits (bounded) until `current()` is back at or below `baseline`; pipes
/// and threads of a stopped rig close asynchronously.
pub fn settles_to(baseline: usize, timeout: Duration, current: impl Fn() -> usize) -> usize {
    let deadline = Instant::now() + timeout;
    loop {
        let now = current();
        if now <= baseline || Instant::now() >= deadline {
            return now;
        }
        std::thread::sleep(POLL_STEP);
    }
}
