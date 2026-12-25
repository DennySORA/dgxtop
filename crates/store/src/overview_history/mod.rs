//! The Overview History's file, `history_tiers.sqlite3`: every series' bars
//! of every size.
//!
//! The history says what is written and when it is pruned; at most
//! [`MAX_OVERVIEW_SERIES`] series with 300 bars of each size stay.

mod archive;

use std::path::PathBuf;
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::{HostId, Series};
use dgxtop_core::metric::Metric;
use dgxtop_core::overview_history::{MAX_OVERVIEW_SERIES, OverviewBucket, StoredSeries};
use dgxtop_core::ports::{Logger, OverviewStore};
use dgxtop_core::tiers::Tier;
use rusqlite::{Connection, Row, Transaction, params};

use crate::sqlite::{Database, Format, failure, keep_newest_bars};

const FORMAT: Format = Format {
    tables: include_str!("schema.sql"),
    tables_version: 1,
    version: 2,
};

/// See the module documentation.
#[derive(Debug)]
pub struct OverviewDatabase {
    database: Database,
    /// The host whose series are read and written: a file copied from
    /// another one holds that one's as well.
    host: HostId,
}

impl OverviewDatabase {
    /// The database at `path`, opened when it is read; `logger` hears what
    /// became of a file that cannot be used.
    #[must_use]
    pub const fn new(path: PathBuf, host: HostId, logger: Arc<dyn Logger>) -> Self {
        Self {
            database: Database::new(path, FORMAT, logger),
            host,
        }
    }
}

impl OverviewStore for OverviewDatabase {
    fn load(&mut self) -> Result<Vec<StoredSeries>, InfraError> {
        archive::take_over(&mut self.database)?;
        self.prune()?;
        read(self.database.connection()?, &self.host).map_err(failure("reading the history"))
    }

    fn save(&mut self, buckets: &[StoredSeries]) -> Result<(), InfraError> {
        if buckets.is_empty() {
            return Ok(());
        }
        self.database
            .transaction("saving the history", |transaction| {
                for stored in buckets {
                    let series_id = series_id(transaction, &self.host, &stored.series)?;
                    for (tier, bucket) in &stored.buckets {
                        write(transaction, (series_id, *tier), bucket)?;
                    }
                }
                Ok(())
            })
    }

    fn prune(&mut self) -> Result<(), InfraError> {
        self.database
            .transaction("pruning the history", |transaction| {
                keep_newest_bars(transaction, "tier_buckets", "series_id")?;
                // Their bars go with them.
                transaction.execute(
                    "DELETE FROM tier_series WHERE series_id NOT IN (
                         SELECT series_id FROM tier_buckets GROUP BY series_id
                         ORDER BY max(start_utc_ns) DESC LIMIT ?1)",
                    [i64::try_from(MAX_OVERVIEW_SERIES).unwrap_or(i64::MAX)],
                )?;
                Ok(())
            })
    }
}

/// The series' id, which it gets when it is new. The update changes nothing:
/// without it a series that is there would give no row.
fn series_id(
    transaction: &Transaction<'_>,
    host: &HostId,
    series: &Series,
) -> rusqlite::Result<i64> {
    transaction
        .prepare_cached(
            "INSERT INTO tier_series (host_id, entity_id, metric_id, scope)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT DO UPDATE SET host_id = excluded.host_id
             RETURNING series_id",
        )?
        .query_row(
            params![
                host.as_str(),
                series.entity.as_str(),
                series.metric.id(),
                series.scope.as_str(),
            ],
            |row| row.get(0),
        )
}

/// Writes one bar over what was written of it before.
fn write(
    transaction: &Transaction<'_>,
    (series_id, tier): (i64, Tier),
    bucket: &OverviewBucket,
) -> rusqlite::Result<()> {
    if bucket.is_empty() {
        return Ok(());
    }
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO tier_buckets (series_id, tier, start_utc_ns, covered_ns,
                 weighted_sum, minimum, maximum, sample_count, total)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, NULL)",
        )?
        .execute(params![
            series_id,
            tier.code(),
            bucket.start_utc_ns,
            i64::try_from(bucket.covered_ns).unwrap_or(i64::MAX),
            bucket.weighted_sum,
            bucket.minimum,
            bucket.maximum,
        ])?;
    Ok(())
}

/// Every series of `host` with its bars, those of each size oldest first.
/// A row that names a metric or a size this build does not know is left out.
fn read(connection: &Connection, host: &HostId) -> rusqlite::Result<Vec<StoredSeries>> {
    let mut statement = connection.prepare(
        "SELECT series_id, metric_id, entity_id, scope FROM tier_series
         WHERE host_id = ?1 ORDER BY series_id",
    )?;
    let mut rows = statement.query([host.as_str()])?;
    let mut stored = Vec::new();
    while let Some(row) = rows.next()? {
        let metric: String = row.get(1)?;
        if let Some(metric) = Metric::from_id(&metric) {
            let (entity, scope): (String, String) = (row.get(2)?, row.get(3)?);
            stored.push(StoredSeries {
                series: Series::new(metric, entity, scope),
                buckets: read_bars(connection, row.get(0)?)?,
            });
        }
    }
    Ok(stored)
}

fn read_bars(
    connection: &Connection,
    series_id: i64,
) -> rusqlite::Result<Vec<(Tier, OverviewBucket)>> {
    let mut statement = connection.prepare_cached(
        "SELECT start_utc_ns, covered_ns, weighted_sum, minimum, maximum, tier
         FROM tier_buckets WHERE series_id = ?1 ORDER BY tier, start_utc_ns",
    )?;
    let mut rows = statement.query([series_id])?;
    let mut buckets = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(tier) = Tier::from_code(row.get(5)?) {
            buckets.push((tier, bucket_of(row)?));
        }
    }
    Ok(buckets)
}

fn bucket_of(row: &Row<'_>) -> rusqlite::Result<OverviewBucket> {
    Ok(OverviewBucket {
        start_utc_ns: row.get(0)?,
        covered_ns: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
        weighted_sum: row.get(2)?,
        minimum: row.get::<_, Option<f64>>(3)?.unwrap_or(f64::INFINITY),
        maximum: row.get::<_, Option<f64>>(4)?.unwrap_or(f64::NEG_INFINITY),
    })
}

#[cfg(test)]
mod tests;
