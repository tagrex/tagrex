//! What a listing read, kept between launches (#928).
//!
//! Opening a library read every file's tags again on every launch, even when
//! nothing in it had changed: minutes on a large library on a slow disk. This
//! keeps the table row of each file read, with the fingerprint it was read at,
//! so the next listing reads only the files whose fingerprint has moved.
//!
//! Display only, like the session's read cache: every write and every
//! staleness check reads the file itself. The rows are dropped wholesale when
//! anything that changes how a file reads changes (the read settings, the app
//! version). Nothing here may fail an open: a store that cannot be opened or
//! used is rebuilt, and failing that the listing simply reads every file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::TrackDto;

/// One row to keep: the file, the fingerprint it was read at, its table row.
pub(crate) type StoredRow = (PathBuf, String, TrackDto);

pub(crate) struct ListingStore {
    conn: Option<Connection>,
}

impl ListingStore {
    /// Open the store at `path`, rebuilding it when it is damaged. Without a
    /// usable store the listing reads every file, as it did before.
    pub fn open(path: &Path) -> Self {
        let conn = Self::connect(path).or_else(|| {
            let _ = std::fs::remove_file(path);
            Self::connect(path)
        });
        Self { conn }
    }

    /// No store at all: nothing is kept between launches.
    pub fn none() -> Self {
        Self { conn: None }
    }

    fn connect(path: &Path) -> Option<Connection> {
        let conn = Connection::open(path).ok()?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS rows (
                 path TEXT PRIMARY KEY,
                 stamp TEXT NOT NULL,
                 row TEXT NOT NULL
             );",
        )
        .ok()?;
        // A file that is not this store, or one damaged past reading.
        conn.query_row("SELECT count(*) FROM rows", [], |row| row.get::<_, i64>(0))
            .ok()?;
        Some(conn)
    }

    /// The rows kept for files under `root`, by path, after dropping them all
    /// if they were read under another `signature`.
    pub fn load_under(&self, root: &Path, signature: &str) -> HashMap<PathBuf, (String, TrackDto)> {
        let Some(conn) = &self.conn else {
            return HashMap::new();
        };
        let kept: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'signature'",
                [],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if kept.as_deref() != Some(signature) {
            let _ = conn.execute_batch("DELETE FROM rows;");
            let _ = conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('signature', ?1)",
                params![signature],
            );
            return HashMap::new();
        }
        let (low, high) = prefix_range(root);
        let Ok(mut query) =
            conn.prepare("SELECT path, stamp, row FROM rows WHERE path >= ?1 AND path < ?2")
        else {
            return HashMap::new();
        };
        let Ok(rows) = query.query_map(params![low, high], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        }) else {
            return HashMap::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|(path, stamp, row)| {
                let row: TrackDto = serde_json::from_str(&row).ok()?;
                Some((PathBuf::from(path), (stamp, row)))
            })
            .collect()
    }

    /// Keep `fresh` and forget `gone`, in one transaction.
    pub fn save(&self, fresh: &[StoredRow], gone: &[PathBuf]) {
        let Some(conn) = &self.conn else {
            return;
        };
        if fresh.is_empty() && gone.is_empty() {
            return;
        }
        let Ok(transaction) = conn.unchecked_transaction() else {
            return;
        };
        {
            let Ok(mut insert) = transaction.prepare_cached(
                "INSERT OR REPLACE INTO rows (path, stamp, row) VALUES (?1, ?2, ?3)",
            ) else {
                return;
            };
            for (path, stamp, row) in fresh {
                let (Some(path), Ok(row)) = (path.to_str(), serde_json::to_string(row)) else {
                    continue;
                };
                let _ = insert.execute(params![path, stamp, row]);
            }
            let Ok(mut delete) = transaction.prepare_cached("DELETE FROM rows WHERE path = ?1")
            else {
                return;
            };
            for path in gone {
                if let Some(path) = path.to_str() {
                    let _ = delete.execute(params![path]);
                }
            }
        }
        let _ = transaction.commit();
    }
}

/// The text range holding every path under `root`: from `root/` up to, not
/// including, the character after the separator.
fn prefix_range(root: &Path) -> (String, String) {
    let mut low = root.to_string_lossy().into_owned();
    let separator = std::path::MAIN_SEPARATOR;
    if !low.ends_with(separator) {
        low.push(separator);
    }
    let mut high = low.clone();
    high.pop();
    high.push(char::from_u32(separator as u32 + 1).unwrap_or(separator));
    (low, high)
}
