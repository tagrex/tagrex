//! What the sound scans decoded, kept between launches (#988).
//!
//! The identical-audio scan decodes audio digests (#821) and the
//! likely-the-same-recording scan acoustic fingerprints (#894). Both take
//! minutes on a large library, so each result is kept here with the state of
//! the file it was decoded from, and a later scan, in this launch or the next,
//! decodes only the files that changed since.
//!
//! The values are opaque bytes; the caller encodes them. Each kind of result
//! has its own name, which includes how much of the file it covers. Like the
//! listing store, nothing here may fail a scan: a store that cannot be opened
//! or used is rebuilt, and failing that the scan decodes every file.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};

/// The format of what is kept. Change it when a decoder or the analysis
/// changes what a file decodes to: the store is emptied on the next open.
const ANALYSIS_FORMAT: &str = "1";

/// Rows past which the store is emptied on open: files deleted or moved leave
/// their rows behind, and this keeps that from growing without end. Several
/// kinds per file, so a few hundred thousand files' worth.
const MAX_ROWS: i64 = 1_000_000;

/// One result to keep: the file's path, the file state it was decoded at, and
/// the encoded value.
pub type AnalysisRow = (String, String, Vec<u8>);

pub struct AnalysisStore {
    conn: Mutex<Option<Connection>>,
}

impl AnalysisStore {
    /// Open the store at `path`, rebuilding it when it is damaged or kept in
    /// another format. Without a usable store nothing is kept.
    pub fn open(path: &Path) -> Self {
        let conn = Self::connect(path).or_else(|| {
            let _ = std::fs::remove_file(path);
            Self::connect(path)
        });
        Self {
            conn: Mutex::new(conn),
        }
    }

    /// No store at all: every scan decodes every file.
    pub fn none() -> Self {
        Self {
            conn: Mutex::new(None),
        }
    }

    fn connect(path: &Path) -> Option<Connection> {
        let conn = Connection::open(path).ok()?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS analyses (
                 kind TEXT NOT NULL,
                 path TEXT NOT NULL,
                 stamp TEXT NOT NULL,
                 value BLOB NOT NULL,
                 PRIMARY KEY (kind, path)
             );",
        )
        .ok()?;
        // A file that is not this store, or one damaged past reading.
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM analyses", [], |row| row.get(0))
            .ok()?;
        let kept: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'format'", [], |row| {
                row.get(0)
            })
            .optional()
            .ok()?;
        if kept.as_deref() != Some(ANALYSIS_FORMAT) || rows > MAX_ROWS {
            conn.execute_batch("DELETE FROM analyses;").ok()?;
            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('format', ?1)",
                params![ANALYSIS_FORMAT],
            )
            .ok()?;
        }
        Some(conn)
    }

    /// The results of `kind` kept for `paths`, by path, each with the file
    /// state it was decoded at.
    pub fn load<'a>(
        &self,
        kind: &str,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> HashMap<String, (String, Vec<u8>)> {
        let mut found = HashMap::new();
        let guard = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Some(conn) = guard.as_ref() else {
            return found;
        };
        let Ok(transaction) = conn.unchecked_transaction() else {
            return found;
        };
        {
            let Ok(mut query) = transaction
                .prepare_cached("SELECT stamp, value FROM analyses WHERE kind = ?1 AND path = ?2")
            else {
                return found;
            };
            for path in paths {
                let row = query
                    .query_row(params![kind, path], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                    })
                    .optional();
                if let Ok(Some(row)) = row {
                    found.insert(path.to_string(), row);
                }
            }
        }
        let _ = transaction.commit();
        found
    }

    /// Keep `rows` of `kind`, replacing what was kept for those paths, in one
    /// transaction.
    pub fn save(&self, kind: &str, rows: &[AnalysisRow]) {
        if rows.is_empty() {
            return;
        }
        let guard = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Some(conn) = guard.as_ref() else {
            return;
        };
        let Ok(transaction) = conn.unchecked_transaction() else {
            return;
        };
        {
            let Ok(mut insert) = transaction.prepare_cached(
                "INSERT OR REPLACE INTO analyses (kind, path, stamp, value) VALUES (?1, ?2, ?3, ?4)",
            ) else {
                return;
            };
            for (path, stamp, value) in rows {
                let _ = insert.execute(params![kind, path, stamp, value]);
            }
        }
        let _ = transaction.commit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_kept_between_opens_by_kind_and_path() {
        let dir = std::env::temp_dir().join(format!("tagrex-analysis-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("analysis.sqlite");
        let _ = std::fs::remove_file(&path);
        {
            let store = AnalysisStore::open(&path);
            store.save(
                "digest:10",
                &[
                    ("/a.mp3".into(), "1".into(), vec![1, 2]),
                    ("/b.mp3".into(), "2".into(), vec![3]),
                ],
            );
            store.save("print:120", &[("/a.mp3".into(), "1".into(), vec![9])]);
            store.save("digest:10", &[("/b.mp3".into(), "3".into(), vec![4])]);
        }
        let store = AnalysisStore::open(&path);
        let kept = store.load("digest:10", ["/a.mp3", "/b.mp3", "/c.mp3"]);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept["/a.mp3"], ("1".to_string(), vec![1, 2]));
        assert_eq!(kept["/b.mp3"], ("3".to_string(), vec![4]));
        assert_eq!(store.load("print:120", ["/a.mp3"])["/a.mp3"].1, vec![9]);

        // A store in another format is emptied.
        store
            .conn
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .execute("UPDATE meta SET value = 'old' WHERE key = 'format'", [])
            .unwrap();
        drop(store);
        assert!(AnalysisStore::open(&path)
            .load("digest:10", ["/a.mp3"])
            .is_empty());

        // A damaged file is rebuilt, and no store keeps nothing.
        std::fs::write(&path, b"not a database").unwrap();
        let _ = std::fs::remove_file(dir.join("analysis.sqlite-wal"));
        let _ = std::fs::remove_file(dir.join("analysis.sqlite-shm"));
        let rebuilt = AnalysisStore::open(&path);
        rebuilt.save("k", &[("/x".into(), "s".into(), vec![1])]);
        assert_eq!(rebuilt.load("k", ["/x"]).len(), 1);
        let none = AnalysisStore::none();
        none.save("k", &[("/x".into(), "s".into(), vec![1])]);
        assert!(none.load("k", ["/x"]).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
