//! Deterministic test doubles shared by every crate's unit tests
//! (`dgxtop-core` feature `testing`). Nothing here touches real drivers,
//! files or the network.

#![expect(
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test support: a fixture that cannot be built must fail its test at once, and any helper here may"
)]

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::clock::TimeProvider;
use crate::entity::Entity;
use crate::identity::{EntityId, Pid, ProcessKey, Scope, Series};
use crate::metric::{Metric, Scalar};
use crate::ports::{LogLevel, Logger};
use crate::process_table::{GpuUsageKind, ProcessGpuLink, ProcessRow, ProcessTable};
use crate::reading::{AdapterId, Answer, Missing, Quality, SampleKind};
use crate::snapshot::{Host, Snapshot, Value};

/// UTC on a whole minute (2026-09-21T14:14:00Z), in nanoseconds.
///
/// Boot 0 paired with it puts the history's minutes, which are cut on
/// whole UTC minutes (D-82), on whole minutes of the boot clock; tests
/// and the synthetic history preload count with that.
pub const UTC_ON_A_WHOLE_MINUTE_NS: i128 = 1_790_000_040_000_000_000;

/// `SplitMix64` step: a small generator whose numbers a test can repeat.
#[must_use]
pub const fn splitmix64(state: u64) -> u64 {
    let mut z = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Manually advanced clock. UTC can be stepped independently of boot time.
#[derive(Debug)]
pub struct FakeClock {
    boot_ns: AtomicU64,
    utc_ns: AtomicI64,
}

impl FakeClock {
    #[must_use]
    pub fn new(boot_ns: u64) -> Arc<Self> {
        Arc::new(Self {
            boot_ns: AtomicU64::new(boot_ns),
            utc_ns: AtomicI64::new(1_790_000_000_000_000_000),
        })
    }

    pub fn advance_ms(&self, milliseconds: u64) {
        self.advance_ns(milliseconds.saturating_mul(1_000_000));
    }

    pub fn advance_ns(&self, nanoseconds: u64) {
        self.boot_ns.fetch_add(nanoseconds, Ordering::SeqCst);
        let step = i64::try_from(nanoseconds).unwrap_or(i64::MAX);
        self.utc_ns.fetch_add(step, Ordering::SeqCst);
    }

    pub fn set_boot_ns(&self, boot_ns: u64) {
        self.boot_ns.store(boot_ns, Ordering::SeqCst);
    }

    /// Steps only the wall clock (e.g. -24 h); boot time is unaffected.
    pub fn step_utc_ns(&self, delta: i64) {
        self.utc_ns.fetch_add(delta, Ordering::SeqCst);
    }
}

impl TimeProvider for FakeClock {
    fn now_boot_ns(&self) -> u64 {
        self.boot_ns.load(Ordering::SeqCst)
    }

    fn now_utc_ns(&self) -> i128 {
        i128::from(self.utc_ns.load(Ordering::SeqCst))
    }
}

/// Logger capturing records for assertions.
#[derive(Debug, Default)]
pub struct MemoryLogger {
    records: Mutex<Vec<(LogLevel, &'static str, String)>>,
}

impl MemoryLogger {
    pub fn records(&self) -> Vec<(LogLevel, &'static str, String)> {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Logger for MemoryLogger {
    fn log(&self, level: LogLevel, target: &'static str, message: &str) {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((level, target, message.to_owned()));
    }
}

/// The host every fixture is of.
#[must_use]
pub fn host() -> Host {
    Host {
        id: "host-test".into(),
        boot: "boot-test".into(),
        pid_namespace: "pid:[4026531836]".into(),
        name: "test-node".to_owned(),
        kernel: Some("6.8.0-test".to_owned()),
        is_replay: false,
    }
}

/// A snapshot of [`host`] with nothing in it, read once a second.
#[must_use]
pub fn snapshot() -> Snapshot {
    Snapshot::empty(host(), 1_000)
}

/// Puts a part into the host of `snapshot`.
pub fn add(snapshot: &mut Snapshot, entity: Entity) {
    snapshot.entities.insert(entity.id.clone(), entity);
}

/// Gives a series of `snapshot` its latest value.
pub fn put(
    snapshot: &mut Snapshot,
    metric: Metric,
    entity: impl Into<EntityId>,
    scope: impl Into<Scope>,
    value: Value,
) {
    let series = Series::new(metric, entity, scope);
    let entry = snapshot
        .values
        .entry_or_insert_with(&series, || value.clone());
    *entry = value;
}

/// A level read at `read_ns` that never gets stale.
#[must_use]
pub fn measured(level: f64, read_ns: u64) -> Value {
    answered(Ok(Scalar::Real(level)), read_ns)
}

/// A whole number read at `read_ns` that never gets stale.
#[must_use]
pub fn counted(count: u64, read_ns: u64) -> Value {
    answered(Ok(Scalar::Whole(count)), read_ns)
}

/// No value since `read_ns`, and why.
#[must_use]
pub fn missing(why: Missing, read_ns: u64) -> Value {
    answered(Err(why), read_ns)
}

fn answered(answer: Answer, read_ns: u64) -> Value {
    Value {
        answer,
        source: "procfs:test:value".into(),
        adapter: AdapterId::Procfs,
        quality: Quality::Verified,
        kind: SampleKind::Measured,
        remark: None,
        read_ns,
        since_ns: read_ns,
        pieces: Vec::new(),
        stale_ns: u64::MAX,
        rank: 0,
        is_fallback: false,
        last_good: None,
    }
}

/// The key of process `pid` of [`host`], started at tick 7.
#[must_use]
pub fn test_process_key(pid: i64) -> ProcessKey {
    let host = host();
    ProcessKey {
        host_id: host.id,
        boot_id: host.boot,
        pid_namespace: host.pid_namespace,
        pid: Pid::new(pid).unwrap_or_else(|error| panic!("test pid: {error}")),
        start_time_ticks: 7,
    }
}

/// Process `pid` holding the bytes of `held` on each of its GPUs (`None`:
/// a GPU it uses without a known figure).
#[must_use]
pub fn gpu_process(pid: i64, name: &str, held: &[(&str, Option<u64>)]) -> ProcessRow {
    ProcessRow {
        key: test_process_key(pid),
        name: name.to_owned(),
        command: String::new(),
        uid: Some(1000),
        state: Some('R'),
        cpu_percent: None,
        rss_bytes: None,
        gpus: held
            .iter()
            .map(|(gpu, bytes)| ProcessGpuLink {
                gpu: (*gpu).into(),
                usage: GpuUsageKind::Compute,
                utilization_percent: None,
                encoder_percent: None,
                decoder_percent: None,
                memory_bytes: *bytes,
            })
            .collect(),
        descendants: None,
    }
}

/// The process table read at `read_ns`.
#[must_use]
pub fn process_table(read_ns: u64, rows: Vec<ProcessRow>) -> ProcessTable {
    ProcessTable {
        rows,
        read_ns,
        ..ProcessTable::default()
    }
}
