//! A live estimate of stored payload, independent of how many incidents
//! overlap. It excludes the one-off migration, indexes and WAL traffic.

use std::path::Path;

use dgxtop_core::errors::InfraError;
use dgxtop_core::event::timeline::{DAY_MS, Usage};

use super::{EventFile, READING, failure, reader};

impl EventFile {
    /// Database size and recent storage rate, only while using playback.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` if the catalog or recent samples cannot be read.
    pub fn usage(path: &Path) -> Result<Usage, InfraError> {
        let db = reader(path)?;
        let page_size: u32 = db
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .map_err(failure(READING))?;
        let pages: u32 = db
            .pragma_query_value(None, "page_count", |row| row.get(0))
            .map_err(failure(READING))?;
        let sql = "SELECT count(*) AS samples,
                          sum(length(body)+length(levels)+coalesce(length(details),0)) AS total_size,
                          max(at_ms)-min(at_ms) AS span
                   FROM moments WHERE layout IS NOT NULL
                     AND at_ms >= (SELECT max(at_ms) FROM moments)-900000";
        let (samples, size, span): (i64, i64, i64) = db
            .query_row(sql, [], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, Option<i64>>(1)?.unwrap_or_default(),
                    row.get::<_, Option<i64>>(2)?.unwrap_or_default(),
                ))
            })
            .map_err(failure(READING))?;
        // The time between N samples contains N-1 intervals.
        let day_bytes = (samples >= 6 && span > 0).then(|| {
            (size.saturating_mul(DAY_MS) / span)
                .saturating_mul(samples - 1)
                .div_euclid(samples)
                .unsigned_abs()
        });
        Ok(Usage {
            file_bytes: u64::from(page_size) * u64::from(pages),
            day_bytes,
        })
    }
}
