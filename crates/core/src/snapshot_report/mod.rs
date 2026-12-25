//! The one-shot snapshot (`--snapshot-json`, D-140): what the monitor knows
//! at one moment, as one JSON document for scripts.
//!
//! It holds the latest value of every series under the name the panels find
//! it by (metric, entity, scope), in the metric's unit and with what the
//! panels tell beside it, the entities those series belong to, and the GPU
//! processes.
//!
//! The document is built from the [`Snapshot`] alone, so it never differs
//! from what a panel would draw of the same moment. A series without a
//! value keeps its row and says why (`reasons`): a missing reading is never
//! 0. Command lines are left out: they may hold secrets, and a snapshot is
//! made to be piped and pasted. What names the host, its hardware and its
//! users stays unless the document is asked for without it
//! ([`SnapshotReport::redacted`], D-145).

mod redact;

pub use redact::REDACTED;

use std::collections::BTreeMap;

use serde::Serialize;

use crate::VERSION;
use crate::clock::ns_to_ms;
use crate::entity::{Entity, EntityKind};
use crate::metric::{Scalar, Unit};
use crate::process_table::{GpuUsageKind, ProcessGpuLink, ProcessRow, ProcessTable};
use crate::reading::{AdapterId, Quality, SampleKind};
use crate::snapshot::{Entry, Snapshot};
use crate::text::{MAX_BASENAME_BYTES, sanitize_display};
use crate::users::UserNames;
use crate::view::{ReaderState, ReaderStatus};

/// Format tag of the document; a change that breaks a reader renames it.
pub const SNAPSHOT_FORMAT: &str = "dgxtop-snapshot/1";

/// What the document tells beside the snapshot.
#[derive(Debug, Clone, Copy)]
pub struct ReportContext<'a> {
    /// The moment of the document on the boot clock: ages and staleness
    /// are told against it.
    pub now_boot_ns: u64,
    /// The same moment in milliseconds since the Unix epoch.
    pub now_unix_ms: u64,
    /// The login names of the host's users (D-138).
    pub users: &'a UserNames,
    /// The readers at that moment.
    pub readers: &'a [ReaderStatus],
}

/// Whether a document tells of this host or of a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Namespace {
    Live,
    Replay,
}

/// The document.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnapshotReport {
    pub format: &'static str,
    pub dgxtop_version: &'static str,
    pub host: ReportHost,
    /// `replay` for simulated data, which never is a host's reading.
    pub namespace: Namespace,
    pub taken_unix_ms: u64,
    pub uptime_ms: u64,
    pub interval_ms: u32,
    pub snapshot_revision: u64,
    /// The readers of the host's interfaces: one that is not `healthy`
    /// delivered nothing, or not everything, of what it reads.
    pub adapters: Vec<ReportAdapter>,
    pub entities: Vec<ReportEntity>,
    pub metrics: Vec<ReportMetric>,
    /// The processes that use a GPU, as the process table lists them.
    pub processes: Vec<ReportProcess>,
    /// The process table's bound may have dropped a GPU process or one of
    /// its GPUs.
    pub processes_truncated: bool,
    /// What names the host, its hardware and its users was taken out
    /// (`--redact`, D-145).
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportHost {
    /// The host's identity as dgxtop keys its data: a hash, not a name.
    pub id: Option<String>,
    pub name: String,
    pub kernel: Option<String>,
}

/// One adapter and how it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportAdapter {
    pub id: AdapterId,
    pub state: ReaderState,
    /// Why it is not healthy, where that is known.
    pub detail: Option<String>,
}

/// One thing metrics are read of: the host, a GPU, a disk, an interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportEntity {
    pub id: String,
    pub kind: EntityKind,
    pub name: String,
    pub parent: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

/// Whether a series has a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeriesState {
    /// From the best source of the series.
    Selected,
    /// From the next one, while the best gives nothing.
    Degraded,
    Unavailable,
}

/// How far a value can be trusted, `unknown` while there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportQuality {
    Verified,
    Usable,
    Unknown,
}

impl From<Quality> for ReportQuality {
    fn from(quality: Quality) -> Self {
        match quality {
            Quality::Verified => Self::Verified,
            Quality::Usable => Self::Usable,
        }
    }
}

/// The latest value of one series.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportMetric {
    pub metric: &'static str,
    pub entity: String,
    pub scope: String,
    pub label: &'static str,
    /// `None` while there is no value; `reasons` then says why.
    pub value: Option<Scalar>,
    pub unit: Unit,
    pub state: SeriesState,
    pub quality: ReportQuality,
    pub kind: SampleKind,
    /// The value is older than its source's period allows: it is the last
    /// one read, not the current one.
    pub stale: bool,
    /// Time since the value was read.
    pub age_ms: u64,
    pub source: Option<String>,
    pub reasons: Vec<&'static str>,
}

/// One process that uses a GPU.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportProcess {
    pub pid: i32,
    /// With the PID, the process itself: a PID alone may be reused.
    pub start_time_ticks: u64,
    pub name: String,
    pub uid: Option<u32>,
    /// The login name of `uid` where the host's passwd file lists it.
    pub user: Option<String>,
    pub state: Option<char>,
    /// Of one core, so several busy threads read above 100.
    pub cpu_percent: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub gpus: Vec<ReportProcessGpu>,
}

/// What a process uses of one GPU.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportProcessGpu {
    pub gpu: String,
    pub usage: GpuUsageKind,
    pub utilization_percent: Option<f64>,
    pub encoder_percent: Option<f64>,
    pub decoder_percent: Option<f64>,
    pub memory_bytes: Option<u64>,
}

impl SnapshotReport {
    /// The document of `snapshot`.
    #[must_use]
    pub fn of(snapshot: &Snapshot, context: &ReportContext<'_>) -> Self {
        let host = &snapshot.host;
        Self {
            format: SNAPSHOT_FORMAT,
            dgxtop_version: VERSION,
            host: ReportHost {
                id: Some(host.id.to_string()),
                name: host.name.clone(),
                kernel: host.kernel.clone(),
            },
            namespace: if host.is_replay {
                Namespace::Replay
            } else {
                Namespace::Live
            },
            taken_unix_ms: context.now_unix_ms,
            uptime_ms: ns_to_ms(context.now_boot_ns),
            interval_ms: snapshot.interval_ms,
            snapshot_revision: snapshot.revision,
            adapters: context.readers.iter().map(report_adapter).collect(),
            entities: snapshot.entities.values().map(report_entity).collect(),
            metrics: metrics_of(snapshot, context.now_boot_ns),
            processes: gpu_processes(&snapshot.processes, context.users),
            processes_truncated: snapshot.processes.gpu_rows_incomplete(),
            redacted: false,
        }
    }
}

fn report_adapter(reader: &ReaderStatus) -> ReportAdapter {
    ReportAdapter {
        id: reader.adapter,
        state: reader.state,
        detail: reader.detail.clone(),
    }
}

fn report_entity(entity: &Entity) -> ReportEntity {
    ReportEntity {
        id: entity.id.to_string(),
        kind: entity.kind,
        name: entity.name.clone(),
        parent: entity.parent.as_ref().map(ToString::to_string),
        attributes: entity.attributes.clone(),
    }
}

/// Every series, by entity, metric and scope.
fn metrics_of(snapshot: &Snapshot, now_boot_ns: u64) -> Vec<ReportMetric> {
    let mut metrics: Vec<ReportMetric> = snapshot
        .values
        .iter()
        .map(|entry| report_metric(entry, now_boot_ns))
        .collect();
    metrics.sort_by(|left, right| {
        (&left.entity, left.metric, &left.scope).cmp(&(&right.entity, right.metric, &right.scope))
    });
    metrics
}

fn report_metric(entry: &Entry, now_boot_ns: u64) -> ReportMetric {
    let (metric, value) = (entry.series.metric, &entry.value);
    let state = match value.answer {
        Err(_) => SeriesState::Unavailable,
        Ok(_) if value.is_fallback => SeriesState::Degraded,
        Ok(_) => SeriesState::Selected,
    };
    ReportMetric {
        metric: metric.id(),
        entity: entry.series.entity.to_string(),
        scope: entry.series.scope.to_string(),
        label: metric.label(),
        value: value.answer.ok(),
        unit: metric.unit(),
        state,
        quality: value
            .answer
            .map_or(ReportQuality::Unknown, |_| value.quality.into()),
        kind: value.kind,
        stale: value.is_stale(now_boot_ns),
        age_ms: ns_to_ms(now_boot_ns.saturating_sub(value.read_ns)),
        source: value.answer.ok().map(|_| value.source.to_string()),
        reasons: match value.answer {
            Err(missing) => missing.codes(),
            Ok(_) => value.remark.iter().map(|remark| remark.code()).collect(),
        },
    }
}

/// The table's processes that use a GPU, in the table's order.
fn gpu_processes(table: &ProcessTable, users: &UserNames) -> Vec<ReportProcess> {
    table
        .rows
        .iter()
        .filter(|row| !row.gpus.is_empty())
        .map(|row| report_process(row, users))
        .collect()
}

fn report_process(row: &ProcessRow, users: &UserNames) -> ReportProcess {
    ReportProcess {
        pid: row.key.pid.get(),
        start_time_ticks: row.key.start_time_ticks,
        name: sanitize_display(&row.name, MAX_BASENAME_BYTES),
        uid: row.uid,
        user: row
            .uid
            .and_then(|uid| users.name_of(uid))
            .map(str::to_owned),
        state: row.state.filter(char::is_ascii_graphic),
        cpu_percent: finite(row.cpu_percent),
        rss_bytes: row.rss_bytes,
        gpus: row.gpus.iter().map(report_link).collect(),
    }
}

fn report_link(link: &ProcessGpuLink) -> ReportProcessGpu {
    ReportProcessGpu {
        gpu: link.gpu.to_string(),
        usage: link.usage,
        utilization_percent: finite(link.utilization_percent),
        encoder_percent: finite(link.encoder_percent),
        decoder_percent: finite(link.decoder_percent),
        memory_bytes: link.memory_bytes,
    }
}

/// JSON has no NaN or infinity: such a figure is no figure.
fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::attributes;
    use crate::metric::Metric;
    use crate::reading::{Missing, Remark};
    use crate::snapshot::Value;
    use crate::testing::{counted, gpu_process, measured, missing, process_table, put, snapshot};

    const GPU: &str = "gpu:GPU-aaaa1111";
    const SECOND: u64 = 1_000_000_000;

    fn context<'a>(users: &'a UserNames, readers: &'a [ReaderStatus]) -> ReportContext<'a> {
        ReportContext {
            now_boot_ns: 10 * SECOND,
            now_unix_ms: 1_800_000_000_000,
            users,
            readers,
        }
    }

    /// Every series is listed once, by entity, metric and scope, with its
    /// value; one without a value keeps its row, says why and holds no
    /// number.
    #[test]
    fn every_series_is_listed_with_its_evidence() {
        let mut snapshot = snapshot();
        snapshot.revision = 7;
        let swap = missing(Missing::Warmup, 9 * SECOND);
        put(
            &mut snapshot,
            Metric::MemorySwapInBps,
            "memory",
            "system",
            swap,
        );
        let kills = Value {
            stale_ns: 9 * SECOND,
            ..counted(4, 8 * SECOND)
        };
        put(
            &mut snapshot,
            Metric::MemoryOomKills,
            "memory",
            "system",
            kills,
        );
        let busy = Value {
            quality: Quality::Usable,
            remark: Some(Remark::TotalPower),
            ..measured(94.5, 9 * SECOND + SECOND / 2)
        };
        put(
            &mut snapshot,
            Metric::GpuUtilizationCompute,
            GPU,
            "gpu",
            busy,
        );
        let users = UserNames::default();
        let report = SnapshotReport::of(&snapshot, &context(&users, &[]));

        assert_eq!(report.snapshot_revision, 7);
        assert_eq!(report.uptime_ms, 10_000);
        let [busy, kills, warming] = report.metrics.as_slice() else {
            panic!("three series: {:?}", report.metrics);
        };
        assert_eq!(busy.metric, "gpu.utilization.compute");
        assert_eq!(busy.value, Some(Scalar::Real(94.5)));
        assert_eq!((busy.age_ms, busy.stale), (500, false));
        assert_eq!(busy.quality, ReportQuality::Usable);
        assert_eq!(busy.reasons, ["FORMULA_HOST_POWER_TOTAL"]);
        assert_eq!(busy.source.as_deref(), Some("procfs:test:value"));
        assert_eq!(kills.value, Some(Scalar::Whole(4)));
        assert!(kills.stale, "past its deadline: the last value, said so");
        assert_eq!(warming.value, None, "no reading is never 0");
        assert_eq!(warming.state, SeriesState::Unavailable);
        assert_eq!(warming.quality, ReportQuality::Unknown);
        assert_eq!(
            (warming.source.as_ref(), warming.reasons.as_slice()),
            (None, &["WARMUP"][..])
        );
    }

    /// The processes are those that use a GPU, with their owner's name and
    /// what they use of each GPU; a command line never leaves the monitor.
    #[test]
    fn processes_are_the_gpu_processes_without_their_command_lines() {
        let mut train = gpu_process(4242, "python3", &[(GPU, Some(8 << 30))]);
        train.command = "python3 train.py --token acme-secret".to_owned();
        train.cpu_percent = Some(250.0);
        train.gpus[0].utilization_percent = Some(94.0);
        train.gpus[0].decoder_percent = Some(f64::NAN);
        let shell = gpu_process(7, "bash", &[]);
        let mut snapshot = snapshot();
        snapshot.processes = process_table(9 * SECOND, vec![train, shell]);
        snapshot.processes.gpu_links_truncated = true;
        let users = UserNames::from_passwd("alice:x:1000:1000::/home/alice:/bin/sh\n");
        let report = SnapshotReport::of(&snapshot, &context(&users, &[]));

        assert!(report.processes_truncated);
        let [process] = report.processes.as_slice() else {
            panic!("only the GPU process: {:?}", report.processes);
        };
        assert_eq!((process.pid, process.name.as_str()), (4242, "python3"));
        assert_eq!(
            (process.uid, process.user.as_deref()),
            (Some(1000), Some("alice"))
        );
        let [link] = process.gpus.as_slice() else {
            panic!("one GPU: {:?}", process.gpus);
        };
        assert_eq!((link.gpu.as_str(), link.memory_bytes), (GPU, Some(8 << 30)));
        assert_eq!(link.utilization_percent, Some(94.0));
        assert_eq!(link.decoder_percent, None, "not a number: no figure");
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains("acme-secret") && !json.contains("train.py"),
            "{json}"
        );

        // A bound that cut the table dropped no GPU process while a row
        // without a GPU was kept (they go first); with GPU rows alone left,
        // one may be missing.
        snapshot.processes.gpu_links_truncated = false;
        snapshot.processes.truncated = true;
        assert!(!SnapshotReport::of(&snapshot, &context(&users, &[])).processes_truncated);
        snapshot.processes.rows.pop();
        assert!(SnapshotReport::of(&snapshot, &context(&users, &[])).processes_truncated);
    }

    /// The document's JSON: plain numbers (whole ones for counts), `null`
    /// for what is unknown and the words scripts look for.
    #[test]
    fn the_document_is_plain_json() {
        let mut snapshot = snapshot();
        snapshot.host.is_replay = true;
        snapshot.host.kernel = None;
        let gpu =
            Entity::new(GPU, EntityKind::Gpu, "Acme GPU 9000").with(attributes::NVML_INDEX, "0");
        snapshot.entities.insert(gpu.id.clone(), gpu);
        let gone = missing(Missing::Unsupported, 9 * SECOND);
        put(
            &mut snapshot,
            Metric::GpuUtilizationCompute,
            GPU,
            "gpu",
            gone,
        );
        let kills = counted(4, 9 * SECOND);
        put(
            &mut snapshot,
            Metric::MemoryOomKills,
            "memory",
            "system",
            kills,
        );
        let mut broke = ReaderStatus::starting(AdapterId::Nvml);
        broke.state = ReaderState::Restarting;
        broke.detail = Some("it ended".to_owned());
        let mut healthy = ReaderStatus::starting(AdapterId::Procfs);
        healthy.state = ReaderState::Healthy;
        healthy.pid = Some(4242);
        let users = UserNames::default();
        let report = SnapshotReport::of(&snapshot, &context(&users, &[healthy, broke]));

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["format"], "dgxtop-snapshot/1");
        assert_eq!(json["namespace"], "replay");
        assert_eq!(json["host"]["name"], "test-node");
        assert!(json["host"]["kernel"].is_null());
        assert_eq!(json["taken_unix_ms"], 1_800_000_000_000_u64);
        // Which reader delivered: its state and why, no more.
        assert_eq!(
            json["adapters"],
            serde_json::json!([
                {"id": "procfs", "state": "healthy", "detail": null},
                {"id": "nvml", "state": "circuit_open", "detail": "it ended"},
            ])
        );
        assert_eq!(
            json["entities"],
            serde_json::json!([{
                "id": GPU, "kind": "gpu", "name": "Acme GPU 9000", "parent": "host",
                "attributes": {"nvml_index": "0"},
            }])
        );
        assert_eq!(
            json["metrics"],
            serde_json::json!([
                {
                    "metric": "gpu.utilization.compute", "entity": GPU, "scope": "gpu",
                    "label": "GPU compute", "value": null, "unit": "percent",
                    "state": "unavailable", "quality": "unknown", "kind": "measured",
                    "stale": false, "age_ms": 1000, "source": null,
                    "reasons": ["NO_ELIGIBLE_CANDIDATE", "READ_UNSUPPORTED"],
                },
                {
                    "metric": "memory.oom_kills", "entity": "memory", "scope": "system",
                    "label": "OOM kills", "value": 4, "unit": "count",
                    "state": "selected", "quality": "verified", "kind": "measured",
                    "stale": false, "age_ms": 1000, "source": "procfs:test:value",
                    "reasons": [],
                },
            ])
        );
        assert_eq!(json["processes"], serde_json::json!([]));
        assert_eq!(json["processes_truncated"], false);
    }
}
