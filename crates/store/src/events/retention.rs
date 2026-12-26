//! The protected ranges come from the same committed rows as the event
//! list. Merge once when that list changes, then delete only in the gaps.

use dgxtop_core::event::timeline::Window;
use rusqlite::{Connection, Result, Transaction, params};

/// Bound work after long outages and after a batch of events expires.
const DELETE_BATCH: i64 = 128;
const MAX_GAPS: usize = 16;

#[derive(Debug)]
pub(super) struct Retention {
    /// Before this instant all that remains is protected. A restart or an
    /// expired incident rewinds the cursor; it never has to be persisted.
    checked: i64,
    pinned: Option<Vec<Window>>,
}

impl Retention {
    pub(super) const fn new() -> Self {
        Self {
            checked: i64::MIN,
            pinned: None,
        }
    }

    pub(super) fn changed(&mut self, expired: bool) {
        self.pinned = None;
        if expired {
            self.checked = i64::MIN;
        }
    }

    pub(super) fn committed(&mut self, checked: i64, at_ms: i64) {
        // A clock reset can put a fresh sample behind the old cursor.
        self.checked = checked.min(at_ms);
    }

    /// Returns the next cursor. Only advance it after a successful commit.
    pub(super) fn prune(&mut self, tx: &Transaction<'_>, cutoff: i64) -> Result<i64> {
        let mut cursor = self.checked;
        if cursor >= cutoff {
            return Ok(cursor);
        }
        if self.pinned.is_none() {
            self.pinned = Some(merged(tx)?);
        }
        let pinned = self.pinned.as_deref().unwrap_or_default();
        let first = pinned.partition_point(|span| span.to_ms < cursor);
        let mut remaining = DELETE_BATCH;
        let mut delete = tx.prepare_cached(
            "DELETE FROM moments WHERE at_ms IN (
                 SELECT at_ms FROM moments WHERE at_ms >= ?1 AND at_ms < ?2
                 ORDER BY at_ms LIMIT ?3
             )",
        )?;
        for next in pinned[first..]
            .iter()
            .map(Some)
            .chain([None])
            .take(MAX_GAPS)
        {
            let end = next.map_or(cutoff, |span| span.from_ms.min(cutoff));
            if cursor < end {
                let deleted = delete.execute(params![cursor, end, remaining])?;
                remaining -= i64::try_from(deleted).unwrap_or(remaining);
                if remaining == 0 {
                    break;
                }
            }
            if end == cutoff {
                return Ok(cutoff);
            }
            if let Some(span) = next {
                cursor = span.to_ms.saturating_add(1);
                if cursor >= cutoff {
                    return Ok(cursor);
                }
            }
        }
        Ok(cursor)
    }
}

fn merged(connection: &Connection) -> Result<Vec<Window>> {
    let mut query = connection.prepare_cached(
        "SELECT from_ms,to_ms FROM events WHERE from_ms IS NOT NULL ORDER BY from_ms",
    )?;
    let mut rows = query.query([])?;
    let mut windows: Vec<Window> = Vec::new();
    while let Some(row) = rows.next()? {
        let from_ms = row.get(0)?;
        let to_ms = row.get(1)?;
        if let Some(last) = windows.last_mut()
            && last.to_ms >= from_ms
        {
            last.to_ms = last.to_ms.max(to_ms);
        } else {
            windows.push(Window { from_ms, to_ms });
        }
    }
    Ok(windows)
}
