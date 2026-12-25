//! The runs and their bars as rows of `schema.sql`.

use dgxtop_core::action::Signal;
use dgxtop_core::identity::{BootId, HostId, Pid, PidNamespace, ProcessKey};
use dgxtop_core::process_history::{
    Aggregate, EndCause, RUN_METRICS, RunBucket, RunDetails, RunEnd, RunInfo, StoredRun,
};
use dgxtop_core::tiers::Tier;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, Row, Transaction, params};

/// Every run with its bars, those of each size oldest first. A run whose
/// identity this build does not take is left out.
pub(super) fn read(connection: &Connection) -> rusqlite::Result<Vec<StoredRun>> {
    let mut statement = connection.prepare("SELECT * FROM process_runs")?;
    let mut rows = statement.query([])?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(info) = run_of(row)? {
            let buckets = read_bars(connection, row.get("run_id")?)?;
            runs.push(StoredRun { info, buckets });
        }
    }
    Ok(runs)
}

fn read_bars(connection: &Connection, run_id: i64) -> rusqlite::Result<Vec<(Tier, RunBucket)>> {
    let mut statement = connection.prepare_cached(
        "SELECT tier, start_utc_ns, aggregates FROM process_buckets
         WHERE run_id = ?1 ORDER BY tier, start_utc_ns",
    )?;
    let mut rows = statement.query([run_id])?;
    let mut bars = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(tier) = Tier::from_code(row.get(0)?) {
            let Figures(values) = row.get(2)?;
            let start_utc_ns = row.get(1)?;
            bars.push((
                tier,
                RunBucket {
                    start_utc_ns,
                    values,
                },
            ));
        }
    }
    Ok(bars)
}

/// Writes a run over what was written of it before, and gives its id.
pub(super) fn write_run(transaction: &Transaction<'_>, run: &RunInfo) -> rusqlite::Result<i64> {
    let (cause, code) = run.end.map(|end| cause_columns(end.cause)).unzip();
    let (host, boot, namespace, pid, start) = key_params(&run.key);
    transaction
        .prepare_cached(
            "INSERT INTO process_runs (host_id, boot_id, pid_namespace, pid, start_time_ticks,
                 name, command, cwd, uid, gpus, started_utc_ns, last_seen_utc_ns, ended_utc_ns,
                 end_cause, end_code, parent_pid, parent_name, executable, cgroup, nice)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                 ?18, ?19, ?20)
             ON CONFLICT DO UPDATE SET
                 name = excluded.name, command = excluded.command, cwd = excluded.cwd,
                 uid = excluded.uid, gpus = excluded.gpus,
                 started_utc_ns = excluded.started_utc_ns,
                 last_seen_utc_ns = excluded.last_seen_utc_ns,
                 ended_utc_ns = excluded.ended_utc_ns, end_cause = excluded.end_cause,
                 end_code = excluded.end_code, parent_pid = excluded.parent_pid,
                 parent_name = excluded.parent_name, executable = excluded.executable,
                 cgroup = excluded.cgroup, nice = excluded.nice
             RETURNING run_id",
        )?
        .query_row(
            params![
                host,
                boot,
                namespace,
                pid,
                start,
                run.name,
                run.command,
                run.cwd,
                run.uid,
                run.gpus.join("\n"),
                run.started_utc_ns,
                run.last_seen_utc_ns,
                run.end.map(|end| end.utc_ns),
                cause,
                code.flatten(),
                run.details.parent_pid,
                run.details.parent_name,
                run.details.executable,
                run.details.cgroup,
                run.details.nice,
            ],
            |row| row.get(0),
        )
}

/// Writes one bar over what was written of it before.
pub(super) fn write_bar(
    transaction: &Transaction<'_>,
    (run_id, tier): (i64, Tier),
    bar: &RunBucket,
) -> rusqlite::Result<()> {
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO process_buckets (run_id, tier, start_utc_ns, aggregates)
             VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![run_id, tier.code(), bar.start_utc_ns, packed(bar)])?;
    Ok(())
}

/// Writes a minute of a run the file holds unless it holds that minute; how
/// many rows that made.
pub(super) fn write_lacking_minute(
    transaction: &Transaction<'_>,
    key: &ProcessKey,
    minute: &RunBucket,
) -> rusqlite::Result<usize> {
    let (host, boot, namespace, pid, start) = key_params(key);
    transaction
        .prepare_cached(
            "INSERT OR IGNORE INTO process_buckets (run_id, tier, start_utc_ns, aggregates)
             SELECT run_id, ?6, ?7, ?8 FROM process_runs
             WHERE host_id = ?1 AND boot_id = ?2 AND pid_namespace = ?3 AND pid = ?4
                 AND start_time_ticks = ?5",
        )?
        .execute(params![
            host,
            boot,
            namespace,
            pid,
            start,
            Tier::OneMinute.code(),
            minute.start_utc_ns,
            packed(minute),
        ])
}

/// Deletes a run; its bars go with it.
pub(super) fn delete(transaction: &Transaction<'_>, key: &ProcessKey) -> rusqlite::Result<()> {
    transaction
        .prepare_cached(
            "DELETE FROM process_runs
             WHERE host_id = ?1 AND boot_id = ?2 AND pid_namespace = ?3 AND pid = ?4
                 AND start_time_ticks = ?5",
        )?
        .execute(key_params(key))?;
    Ok(())
}

fn key_params(key: &ProcessKey) -> (&str, &str, &str, i32, i64) {
    (
        key.host_id.as_str(),
        key.boot_id.as_str(),
        key.pid_namespace.as_str(),
        key.pid.get(),
        i64::try_from(key.start_time_ticks).unwrap_or(i64::MAX),
    )
}

fn key_of(row: &Row<'_>) -> rusqlite::Result<Option<ProcessKey>> {
    let (host, boot): (String, String) = (row.get("host_id")?, row.get("boot_id")?);
    let namespace: String = row.get("pid_namespace")?;
    let (pid, start): (i64, i64) = (row.get("pid")?, row.get("start_time_ticks")?);
    let parsed = || {
        Some(ProcessKey {
            host_id: HostId::new(host).ok()?,
            boot_id: BootId::new(boot).ok()?,
            pid_namespace: PidNamespace::new(namespace).ok()?,
            pid: Pid::new(pid).ok()?,
            start_time_ticks: u64::try_from(start).ok()?,
        })
    };
    Ok(parsed())
}

fn run_of(row: &Row<'_>) -> rusqlite::Result<Option<RunInfo>> {
    let Some(key) = key_of(row)? else {
        return Ok(None);
    };
    let gpus: String = row.get("gpus")?;
    let ended: Option<i64> = row.get("ended_utc_ns")?;
    let cause: Option<String> = row.get("end_cause")?;
    let cause = cause_of(cause.as_deref(), row.get("end_code")?);
    Ok(Some(RunInfo {
        key,
        name: row.get("name")?,
        command: row.get("command")?,
        cwd: row.get("cwd")?,
        uid: row.get("uid")?,
        gpus: gpus.lines().map(str::to_owned).collect(),
        details: RunDetails {
            parent_pid: row.get("parent_pid")?,
            parent_name: row.get("parent_name")?,
            executable: row.get("executable")?,
            cgroup: row.get("cgroup")?,
            nice: row.get("nice")?,
        },
        started_utc_ns: row.get("started_utc_ns")?,
        last_seen_utc_ns: row.get("last_seen_utc_ns")?,
        end: ended
            .zip(cause)
            .map(|(utc_ns, cause)| RunEnd { utc_ns, cause }),
    }))
}

const fn cause_columns(cause: EndCause) -> (&'static str, Option<u8>) {
    match cause {
        EndCause::SignaledByDgxtop(Signal::Sigterm) => ("dgxtop_sigterm", None),
        EndCause::SignaledByDgxtop(Signal::Sigkill) => ("dgxtop_sigkill", None),
        EndCause::Signal(signal) => ("signal", Some(signal)),
        EndCause::Exit(code) => ("exit", Some(code)),
        EndCause::OutOfMemory => ("oom", None),
        EndCause::NotVisible => ("not_visible", None),
        EndCause::WhileAway => ("while_away", None),
        EndCause::HostRestarted => ("host_restarted", None),
    }
}

fn cause_of(text: Option<&str>, code: Option<u8>) -> Option<EndCause> {
    Some(match text? {
        "dgxtop_sigterm" => EndCause::SignaledByDgxtop(Signal::Sigterm),
        "dgxtop_sigkill" => EndCause::SignaledByDgxtop(Signal::Sigkill),
        "signal" => EndCause::Signal(code?),
        "exit" => EndCause::Exit(code?),
        "oom" => EndCause::OutOfMemory,
        "not_visible" => EndCause::NotVisible,
        "while_away" => EndCause::WhileAway,
        "host_restarted" => EndCause::HostRestarted,
        _ => return None,
    })
}

/// What a bar holds of one metric in the file: its count, mean and peak.
const METRIC_BYTES: usize = 12;

/// A bar's figures as the file holds them: 12 bytes a metric in the order of
/// `RunMetric`, little-endian, through the last one with a sample, so a run
/// on one GPU leaves the other GPUs' figures out (D-120).
fn packed(bar: &RunBucket) -> Vec<u8> {
    let used = bar.values.iter().rposition(|value| value.count > 0);
    let mut packed = Vec::new();
    for value in &bar.values[..=used.unwrap_or(0)] {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "seven digits of a mean are plenty for a chart"
        )]
        let mean = value.mean().unwrap_or(0.0) as f32;
        packed.extend(value.count.to_le_bytes());
        packed.extend(mean.to_le_bytes());
        packed.extend(value.max.to_le_bytes());
    }
    packed
}

/// The figures of a bar, those left out empty. One of more metrics than this
/// build knows, or no whole number of them, is not read.
struct Figures([Aggregate; RUN_METRICS]);

impl FromSql for Figures {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let packed = value.as_blob()?;
        let (metrics, rest) = packed.as_chunks::<METRIC_BYTES>();
        if !rest.is_empty() || !(1..=RUN_METRICS).contains(&metrics.len()) {
            let size = packed.len();
            let problem = format!("a bar of {size} bytes is not 1 to {RUN_METRICS} metrics");
            return Err(FromSqlError::Other(problem.into()));
        }
        let mut values = [Aggregate::default(); RUN_METRICS];
        for (value, metric) in values.iter_mut().zip(metrics) {
            if let ([count, mean, peak], _) = metric.as_chunks::<4>() {
                *value = Aggregate::from_parts(
                    u32::from_le_bytes(*count),
                    f32::from_le_bytes(*mean),
                    f32::from_le_bytes(*peak),
                );
            }
        }
        Ok(Self(values))
    }
}
