//! The runs as rows of `schema.sql`.

use dgxtop_core::action::Signal;
use dgxtop_core::bars::Bar;
use dgxtop_core::identity::{Pid, ProcessKey};
use dgxtop_core::process_history::{EndCause, RunDetails, RunEnd, RunFigures, RunInfo, RunMetric};
use dgxtop_core::recorded::StoredRun;
use rusqlite::{Connection, Row, Transaction, params};

/// Every run. One whose identity this build does not take is left out.
pub(super) fn read(connection: &Connection) -> rusqlite::Result<Vec<StoredRun>> {
    let mut statement = connection.prepare("SELECT * FROM runs")?;
    let mut rows = statement.query([])?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(info) = run_of(row)? {
            runs.push(StoredRun {
                number: row.get("number")?,
                info,
                whole: figures_of(row.get_ref("figures")?.as_blob()?),
            });
        }
    }
    Ok(runs)
}

/// Writes a run over what was written of it before.
pub(super) fn write(transaction: &Transaction<'_>, run: &StoredRun) -> rusqlite::Result<()> {
    let info = &run.info;
    let (cause, code) = info.end.map(|end| cause_columns(end.cause)).unzip();
    let (host, boot, namespace, pid, start) = key_params(&info.key);
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO runs (number, host_id, boot_id, pid_namespace, pid,
                 start_time_ticks, name, command, cwd, uid, gpus, started_utc_ns,
                 last_seen_utc_ns, ended_utc_ns, end_cause, end_code, parent_pid, parent_name,
                 executable, cgroup, nice, figures)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                 ?17, ?18, ?19, ?20, ?21, ?22)",
        )?
        .execute(params![
            run.number,
            host,
            boot,
            namespace,
            pid,
            start,
            info.name,
            info.command,
            info.cwd,
            info.uid,
            info.gpus.join("\n"),
            info.started_utc_ns,
            info.last_seen_utc_ns,
            info.end.map(|end| end.utc_ns),
            cause,
            code.flatten(),
            info.details.parent_pid,
            info.details.parent_name,
            info.details.executable,
            info.details.cgroup,
            info.details.nice,
            packed(&run.whole),
        ])?;
    Ok(())
}

/// The blocks keep what they hold of it.
pub(super) fn delete(transaction: &Transaction<'_>, key: &ProcessKey) -> rusqlite::Result<()> {
    transaction
        .prepare_cached(
            "DELETE FROM runs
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

/// `None` for a PID or a start time that no process can have.
fn key_of(row: &Row<'_>) -> rusqlite::Result<Option<ProcessKey>> {
    let text = |column: &str| row.get::<_, String>(column);
    let pid = Pid::new(row.get("pid")?).ok();
    let start = u64::try_from(row.get::<_, i64>("start_time_ticks")?).ok();
    let Some((pid, start_time_ticks)) = pid.zip(start) else {
        return Ok(None);
    };
    Ok(Some(ProcessKey {
        host_id: text("host_id")?.into(),
        boot_id: text("boot_id")?.into(),
        pid_namespace: text("pid_namespace")?.into(),
        pid,
        start_time_ticks,
    }))
}

/// The run that a row of the old or of the new table is of.
pub(super) fn run_of(row: &Row<'_>) -> rusqlite::Result<Option<RunInfo>> {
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

fn cause_columns(cause: EndCause) -> (&'static str, Option<u16>) {
    match cause {
        EndCause::SignaledByDgxtop(Signal::Sigterm) => ("dgxtop_sigterm", None),
        EndCause::SignaledByDgxtop(Signal::Sigkill) => ("dgxtop_sigkill", None),
        EndCause::Signal(signal) => ("signal", Some(signal.into())),
        EndCause::Exit(code) => ("exit", Some(code.into())),
        EndCause::OutOfMemory => ("oom", None),
        EndCause::GpuError(code) => ("gpu_error", Some(code)),
        EndCause::NotVisible => ("not_visible", None),
        EndCause::WhileAway => ("while_away", None),
        EndCause::HostRestarted => ("host_restarted", None),
    }
}

fn cause_of(text: Option<&str>, code: Option<u16>) -> Option<EndCause> {
    let byte = || u8::try_from(code?).ok();
    Some(match text? {
        "dgxtop_sigterm" => EndCause::SignaledByDgxtop(Signal::Sigterm),
        "dgxtop_sigkill" => EndCause::SignaledByDgxtop(Signal::Sigkill),
        "signal" => EndCause::Signal(byte()?),
        "exit" => EndCause::Exit(byte()?),
        "oom" => EndCause::OutOfMemory,
        "gpu_error" => EndCause::GpuError(code?),
        "not_visible" => EndCause::NotVisible,
        "while_away" => EndCause::WhileAway,
        "host_restarted" => EndCause::HostRestarted,
        _ => return None,
    })
}

/// See `schema.sql`.
fn packed(whole: &RunFigures) -> Vec<u8> {
    let of = |metric: &RunMetric| whole.of(*metric);
    let used = RunMetric::ALL
        .iter()
        .rposition(|metric| !of(metric).is_empty());
    let used = RunMetric::ALL.iter().take(used.map_or(0, |last| last + 1));
    let figures = used.flat_map(|metric| {
        let bar = of(metric);
        [
            bar.held_s,
            bar.mean().unwrap_or_default(),
            bar.peak().unwrap_or_default(),
        ]
    });
    figures.flat_map(f64::to_le_bytes).collect()
}

fn figures_of(packed: &[u8]) -> RunFigures {
    let mut whole = RunFigures::default();
    let (numbers, _) = packed.as_chunks::<8>();
    let numbers: Vec<f64> = numbers
        .iter()
        .map(|number| f64::from_le_bytes(*number))
        .collect();
    for (metric, [held_s, mean, peak]) in RunMetric::ALL.into_iter().zip(numbers.as_chunks().0) {
        let mut bar = Bar::default();
        if *held_s > 0.0 {
            bar.hold(*held_s, *mean, *peak);
        }
        *whole.of_mut(metric) = bar;
    }
    whole
}
