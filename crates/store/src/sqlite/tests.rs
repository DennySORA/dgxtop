//! Which files are used, which start over and which are left alone.

use dgxtop_core::testing::MemoryLogger;

use super::*;
use crate::scratch::Scratch;

const FORMAT: Format = Format {
    tables: "CREATE TABLE bars (owner INTEGER, tier INTEGER, start_utc_ns INTEGER,
                 PRIMARY KEY (owner, tier, start_utc_ns)) STRICT, WITHOUT ROWID;",
    tables_version: 3,
    version: 7,
};

fn open(path: &Path, format: Format) -> (Database, Arc<MemoryLogger>) {
    let logger = Arc::new(MemoryLogger::default());
    let mut database = Database::new(path.to_path_buf(), format, logger.clone());
    database.connection().unwrap();
    (database, logger)
}

fn put(database: &mut Database, bars: &[(i64, i64, i64)]) {
    database
        .transaction("putting bars", |transaction| {
            for bar in bars {
                transaction.execute("INSERT INTO bars VALUES (?1, ?2, ?3)", *bar)?;
            }
            Ok(())
        })
        .unwrap();
}

fn count(database: &mut Database) -> i64 {
    database
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM bars", [], |row| row.get(0))
        .unwrap()
}

/// A database made here is private, carries its stamps and is used again.
#[test]
fn a_file_of_this_format_is_used_again() {
    let folder = Scratch::new();
    let path = folder.path("bars.sqlite3");
    let (mut database, logger) = open(&path, FORMAT);
    put(&mut database, &[(1, 1, 5)]);
    assert_eq!(folder.names().len(), 3, "the file and its two journals");
    drop(database);
    let mode = std::fs::metadata(&path).unwrap().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(folder.names(), ["bars.sqlite3"]);
    let (mut database, _) = open(&path, FORMAT);
    assert_eq!(count(&mut database), 1);
    let stamps: (i32, i32) = database
        .connection()
        .unwrap()
        .query_row(
            "SELECT application_id, user_version
             FROM pragma_application_id, pragma_user_version",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stamps, (0x4447_0007, 3));
    assert_eq!(logger.records(), vec![]);
}

/// Another format, no format, a file that is no database, a damaged one and
/// a link start over, each with a line in the log; the file found is set
/// aside, and what a link points to stays.
#[test]
fn what_cannot_be_used_starts_over() {
    let folder = Scratch::new();
    let path = folder.path("bars.sqlite3");
    let starts_over = |what: &str| {
        let (mut database, logger) = open(&path, FORMAT);
        assert_eq!(count(&mut database), 0, "{what}");
        let lines = logger.records();
        assert_eq!(lines.len(), 1, "{what}: {lines:?}");
        assert!(lines[0].2.contains("bars.sqlite3.unusable: "), "{lines:?}");
    };
    for other in [
        Format {
            version: 8,
            ..FORMAT
        },
        Format {
            tables_version: 2,
            ..FORMAT
        },
    ] {
        put(&mut open(&path, other).0, &[(1, 1, 1)]);
        starts_over("another format");
        let mut aside = open(&folder.path("bars.sqlite3.unusable"), other).0;
        assert_eq!(count(&mut aside), 1);
        std::fs::remove_file(&path).unwrap();
    }
    Connection::open(&path)
        .unwrap()
        .execute_batch(FORMAT.tables)
        .unwrap();
    starts_over("no format");
    std::fs::write(&path, [7; 9_000]).unwrap();
    starts_over("no database");
    let aside = std::fs::read(folder.path("bars.sqlite3.unusable")).unwrap();
    assert_eq!(aside, [7; 9_000]);

    let bars: Vec<(i64, i64, i64)> = (0..5_000).map(|start| (1, 1, start)).collect();
    put(&mut open(&path, FORMAT).0, &bars);
    let mut bytes = std::fs::read(&path).unwrap();
    let damaged = 3 * 4096..4 * 4096;
    bytes[damaged].fill(0xEE);
    std::fs::write(&path, bytes).unwrap();
    starts_over("a damaged page");

    std::fs::rename(&path, folder.path("elsewhere")).unwrap();
    std::os::unix::fs::symlink(folder.path("elsewhere"), &path).unwrap();
    starts_over("a link");
    assert!(folder.path("elsewhere").is_file());
}

/// What is not the file's fault is an error and deletes nothing.
#[test]
fn a_file_that_is_not_at_fault_is_left_alone() {
    let folder = Scratch::new();
    let missing = folder.path("no-such-folder/bars.sqlite3");
    let logger = Arc::new(MemoryLogger::default());
    let mut database = Database::new(missing, FORMAT, logger);
    assert!(database.connection().is_err());

    let path = folder.path("bars.sqlite3");
    put(&mut open(&path, FORMAT).0, &[(1, 1, 5)]);
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (mut database, log) = open(&path, FORMAT);
    let written = database.transaction("putting bars", |transaction| {
        transaction.execute("DELETE FROM bars", [])
    });
    assert!(
        matches!(written, Err(InfraError::Database(_))),
        "{written:?}"
    );
    holder.execute_batch("ROLLBACK").unwrap();
    assert_eq!(count(&mut database), 1);
    assert_eq!(log.records(), vec![]);
}

/// A failed step takes the whole transaction back.
#[test]
fn a_transaction_is_stored_whole_or_not_at_all() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder.path("bars.sqlite3"), FORMAT);
    let failed = database.transaction("putting bars", |transaction| {
        transaction.execute("INSERT INTO bars VALUES (1, 1, 1)", [])?;
        transaction.execute("INSERT INTO bars VALUES (1, 1, 1)", [])
    });
    let text = failed.unwrap_err().to_string();
    assert!(text.contains("putting bars"), "{text}");
    assert_eq!(count(&mut database), 0);
}

/// Past the limit a write fails as on a full disk and the rest stays.
#[test]
fn a_full_file_refuses_more() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder.path("bars.sqlite3"), FORMAT);
    put(&mut database, &[(1, 1, 1)]);
    database
        .connection()
        .unwrap()
        .execute_batch("PRAGMA max_page_count = 4")
        .unwrap();
    let full = database.transaction("putting bars", |transaction| {
        for start in 0..100_000 {
            transaction.execute("INSERT INTO bars VALUES (2, 1, ?1)", [start])?;
        }
        Ok(())
    });
    assert!(
        matches!(
            full,
            Err(InfraError::DiskFull {
                operation: "putting bars"
            })
        ),
        "{full:?}"
    );
    assert_eq!(count(&mut database), 1);
}

/// Each owner keeps its latest bars of each size, however many others have.
#[test]
fn the_newest_bars_of_each_size_stay() {
    let folder = Scratch::new();
    let (mut database, _) = open(&folder.path("bars.sqlite3"), FORMAT);
    let kept = i64::try_from(TIER_BUCKETS).unwrap();
    let bars: Vec<(i64, i64, i64)> = (0..kept + 40)
        .flat_map(|start| [(1, 1, start * 60), (2, 1, start * 7)])
        .chain((0..5).map(|start| (1, 2, start)))
        .collect();
    put(&mut database, &bars);
    let deleted = database
        .transaction("pruning", |transaction| {
            keep_newest_bars(transaction, "bars", "owner")
        })
        .unwrap();
    assert_eq!(deleted, 80);
    let oldest: Vec<(i64, i64, i64)> = database
        .connection()
        .unwrap()
        .prepare("SELECT owner, tier, min(start_utc_ns) FROM bars GROUP BY owner, tier")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(oldest, vec![(1, 1, 40 * 60), (1, 2, 0), (2, 1, 40 * 7)]);
}
