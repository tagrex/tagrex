//! #1074: the undo journal is created, and an older one is upgraded, in one
//! transaction. The numbers in the test comments are the acceptance criteria of
//! the issue.
//!
//! SQLite counts the transactions that wrote to a database in its header (the
//! file change counter, bytes 24 to 27, big-endian: section 1.3.7 of the file
//! format), so the number of commits is read from the file.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Barrier};
use std::time::{Duration, Instant};

use tagrex_core::journal::{BatchId, SqliteJournal, UndoJournal};
use tagrex_core::model::{TagEngine, TagField};
use tagrex_core::plan::{ChangePlan, Executor, FieldChange, FileChange};

/// The whole journal of the first build that had one: three tables, with no
/// index and none of the later columns.
const FIRST_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS batches (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        description TEXT NOT NULL,
        applied_at  INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS file_changes (
        id        INTEGER PRIMARY KEY AUTOINCREMENT,
        batch_id  INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
        path      TEXT NOT NULL,
        rename_to TEXT
    );
    CREATE TABLE IF NOT EXISTS field_changes (
        id             INTEGER PRIMARY KEY AUTOINCREMENT,
        file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
        field          TEXT NOT NULL,
        old_value      TEXT,
        new_value      TEXT
    );";

/// Every table of a journal as version 1.19.1 leaves it.
const TABLES: [&str; 23] = [
    "allowed_roots",
    "applied_covers",
    "applied_values",
    "batches",
    "block_change_fields",
    "block_change_images",
    "block_changes",
    "block_removal_fields",
    "block_removal_images",
    "block_removals",
    "copy_stamps",
    "cover_changes",
    "cover_images",
    "created_dirs",
    "field_changes",
    "file_changes",
    "folder_renames",
    "id3v1_tags",
    "id3v2_revisions",
    "lyrics_frames",
    "removed_dirs",
    "sidecar_renames",
    "stored_items",
];

/// The columns that came to a table after the table did.
const LATER_COLUMNS: [(&str, &str); 5] = [
    ("file_changes", "copied"),
    ("batches", "message"),
    ("batches", "interrupted"),
    ("block_changes", "text_to_unicode"),
    ("batches", "portable_lyrics"),
];

const MINIMAL_FLAC: [u8; 76] = [
    0x66, 0x4c, 0x61, 0x43, 0x00, 0x00, 0x00, 0x22, 0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xf8,
    0xc9, 0x18, 0x00, 0xc2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xb8, 0xee,
];

// ---------------------------------------------------------------------------
// Journals on disk
// ---------------------------------------------------------------------------

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tagrex-one-transaction-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Resolved: the temporary folder of macOS is behind a link.
        Self(std::fs::canonicalize(dir).unwrap())
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn db(&self) -> PathBuf {
        self.0.join("journal.sqlite")
    }

    fn flac(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, MINIMAL_FLAC).unwrap();
        path
    }

    /// The names in the folder that start with the name of the journal.
    fn journal_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("journal.sqlite"))
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

/// How many transactions have written to the database at `path`; 0 when there
/// is no file or nothing in it.
fn commits(path: &Path) -> u32 {
    let bytes = std::fs::read(path).unwrap_or_default();
    if bytes.is_empty() {
        return 0;
    }
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
    // In a write-ahead log the header does not count each transaction.
    assert_eq!(bytes[18], 1, "the journal is in the rollback mode");
    u32::from_be_bytes(bytes[24..28].try_into().unwrap())
}

/// Every table with its columns, and every index. A transaction that a killed
/// program left is rolled back first, as at the next start.
fn schema(path: &Path) -> BTreeSet<String> {
    let conn = raw(path);
    let mut stmt = conn
        .prepare("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'")
        .unwrap();
    let objects: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut found = BTreeSet::new();
    for (kind, name) in objects {
        if kind == "table" {
            let mut columns = conn.prepare(&format!("PRAGMA table_info({name})")).unwrap();
            let columns: Vec<String> = columns
                .query_map([], |row| row.get(1))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            for column in columns {
                found.insert(format!("column {name}.{column}"));
            }
        }
        found.insert(format!("{kind} {name}"));
    }
    found
}

/// The schema of a new journal, made once in `dir`.
fn whole_schema(dir: &TempDir) -> BTreeSet<String> {
    let path = dir.path().join("reference.sqlite");
    if !path.exists() {
        drop(SqliteJournal::open(&path).unwrap());
    }
    schema(&path)
}

/// Two batches of the first build and the files as they left them: an artist on
/// `one.flac`, then a rename of `two.flac` with a title.
struct OldJournal {
    dir: TempDir,
    one: PathBuf,
    two: PathBuf,
    renamed: PathBuf,
}

impl OldJournal {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let one = dir.flac("one.flac");
        let two = dir.path().join("two.flac");
        let renamed = dir.flac("Второй трек.flac");
        for (path, field, value) in [
            (&one, TagField::Artist, "First Artist"),
            (&renamed, TagField::Title, "Второй"),
        ] {
            let mut file = TagEngine::read(path).unwrap();
            file.tags.insert(field, value.to_string());
            TagEngine::write(&file).unwrap();
        }
        let conn = raw(&dir.db());
        conn.execute_batch(FIRST_SCHEMA).unwrap();
        conn.execute_batch(
            "INSERT INTO batches VALUES (3, 'set artist', 1784000000);
             INSERT INTO batches VALUES (7, 'rename', 1784000100);",
        )
        .unwrap();
        for (id, batch, path, rename_to) in [
            (11, 3, &one, None),
            (12, 7, &two, Some(renamed.to_string_lossy())),
        ] {
            conn.execute(
                "INSERT INTO file_changes VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id, batch, path.to_string_lossy(), rename_to],
            )
            .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO field_changes VALUES (21, 11, 'artist', NULL, 'First Artist');
             INSERT INTO field_changes VALUES (22, 12, 'title', NULL, 'Второй');",
        )
        .unwrap();
        drop(conn);
        Self {
            dir,
            one,
            two,
            renamed,
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.db()
    }

    /// Both batches are as the first build wrote them.
    fn assert_batches(&self, journal: &SqliteJournal) {
        let batches = journal.batches().unwrap();
        let heads: Vec<_> = batches
            .iter()
            .map(|batch| (batch.id, batch.description.as_str(), batch.applied_at))
            .collect();
        assert_eq!(
            heads,
            [
                (BatchId(7), "rename", 1_784_000_100),
                (BatchId(3), "set artist", 1_784_000_000),
            ]
        );
        for batch in &batches {
            assert_eq!(batch.message, None);
            assert!(!batch.interrupted);
            assert_eq!(batch.plan.changes.len(), 1);
            assert!(!batch.plan.changes[0].copy);
        }
        let rename = &batches[0].plan.changes[0];
        assert_eq!(rename.path, self.two);
        assert_eq!(rename.rename_to.as_ref(), Some(&self.renamed));
        assert_eq!(
            rename.tag_changes,
            [set(TagField::Title, "Второй")],
            "the fields of the rename"
        );
        let artist = &batches[1].plan.changes[0];
        assert_eq!(artist.path, self.one);
        assert_eq!(artist.rename_to, None);
        assert_eq!(artist.tag_changes, [set(TagField::Artist, "First Artist")]);
    }
}

fn set(field: TagField, new: &str) -> FieldChange {
    FieldChange {
        field,
        old: None,
        new: Some(new.to_string()),
    }
}

/// Record one batch by an apply to a new file, and give its id.
fn apply_one(dir: &TempDir, name: &str, journal: &mut SqliteJournal) -> BatchId {
    let plan = ChangePlan {
        description: name.to_string(),
        changes: vec![FileChange {
            path: dir.flac(name),
            tag_changes: vec![set(TagField::Artist, "A")],
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    };
    Executor::apply(&plan, journal, &[dir.path().to_path_buf()])
        .unwrap()
        .id
}

fn count(path: &Path, table: &str) -> i64 {
    raw(path)
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

// ---------------------------------------------------------------------------
// 1. One transaction
// ---------------------------------------------------------------------------

#[test]
fn the_first_open_of_a_new_journal_is_one_transaction() {
    let dir = TempDir::new("new");
    let journal = SqliteJournal::open(&dir.db()).unwrap();
    assert_eq!(commits(&dir.db()), 1);
    assert!(journal.batches().unwrap().is_empty());
}

/// The recovery of a damaged journal makes an empty file first, and an empty
/// file is also what a program that stopped at the very start leaves.
#[test]
fn the_first_open_of_an_empty_file_is_one_transaction() {
    let dir = TempDir::new("empty");
    std::fs::write(dir.db(), b"").unwrap();
    let (journal, aside) = SqliteJournal::open_or_recover(&dir.db()).unwrap();
    assert_eq!(aside, None, "an empty file is not damaged");
    assert_eq!(commits(&dir.db()), 1);
    assert!(journal.batches().unwrap().is_empty());
}

#[test]
fn the_upgrade_of_the_oldest_journal_is_one_transaction() {
    let old = OldJournal::new("upgrade");
    let before = commits(&old.db());
    let journal = SqliteJournal::open(&old.db()).unwrap();
    assert_eq!(commits(&old.db()) - before, 1);
    old.assert_batches(&journal);
}

/// Nothing of the journal may get lost on the way into one transaction.
#[test]
fn a_new_journal_has_every_table_and_every_later_column() {
    let dir = TempDir::new("whole");
    drop(SqliteJournal::open(&dir.db()).unwrap());
    let schema = schema(&dir.db());
    for table in TABLES {
        assert!(schema.contains(&format!("table {table}")), "{table}");
        if table != "batches" {
            // Each lookup by the parent has its index (#449).
            let conn = raw(&dir.db());
            let indexes: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = ?1 \
                     AND sql IS NOT NULL",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(indexes > 0, "{table} has no index");
        }
    }
    for (table, column) in LATER_COLUMNS {
        let column = format!("column {table}.{column}");
        assert!(schema.contains(&column), "{column}");
    }
}

/// Journals of every version between the first one and this one are on disk, and
/// so are journals of an upgrade that stopped part-way. So whichever one piece
/// is missing, the open has to see that and add it, in one transaction.
#[test]
fn whatever_is_missing_is_added_in_one_transaction() {
    let dir = TempDir::new("one-missing");
    let whole = whole_schema(&dir);
    let reference = dir.path().join("reference.sqlite");
    let mut drops: Vec<String> = Vec::new();
    {
        let conn = raw(&reference);
        let mut stmt = conn
            .prepare(
                "SELECT type, name FROM sqlite_master WHERE type IN ('table', 'index') \
                 AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok(format!(
                    "DROP {} {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?
                ))
            })
            .unwrap();
        drops.extend(rows.map(Result::unwrap));
    }
    assert!(drops.len() >= TABLES.len() * 2 - 1, "{drops:?}");
    drops.extend(
        LATER_COLUMNS.map(|(table, column)| format!("ALTER TABLE {table} DROP COLUMN {column}")),
    );
    let mut wrong = Vec::new();
    for sql in drops {
        std::fs::copy(&reference, dir.db()).unwrap();
        {
            let conn = raw(&dir.db());
            conn.execute_batch(&format!(
                "PRAGMA synchronous = OFF; PRAGMA foreign_keys = OFF; {sql}; PRAGMA user_version = 0;"
            ))
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
        }
        assert_ne!(schema(&dir.db()), whole, "{sql} takes something away");
        let before = commits(&dir.db());
        drop(SqliteJournal::open(&dir.db()).unwrap_or_else(|err| panic!("{sql}: {err}")));
        let after = commits(&dir.db());
        if schema(&dir.db()) != whole {
            wrong.push(format!("{sql}: not added again"));
        } else if after - before != 1 {
            wrong.push(format!("{sql}: {} transactions", after - before));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An upgrade that cannot be finished leaves the file byte for byte as it was,
/// is an error, and does not set the healthy journal aside. Each case stops the
/// upgrade at another place.
#[test]
fn an_upgrade_that_fails_part_way_leaves_the_file_as_it_was() {
    let cases = [
        (
            "index",
            // An index cannot have the name of a table.
            "CREATE TABLE idx_folder_renames_batch (id INTEGER)",
            "DROP TABLE idx_folder_renames_batch",
        ),
        (
            "view",
            // A view takes neither a new column nor an index.
            "CREATE VIEW block_changes AS SELECT 1 AS id, 2 AS file_change_id",
            "DROP VIEW block_changes",
        ),
        (
            "column",
            // There is no column to index.
            "CREATE TABLE stored_items (id INTEGER PRIMARY KEY)",
            "DROP TABLE stored_items",
        ),
    ];
    for (name, conflict, remove) in cases {
        let old = OldJournal::new(&format!("fails-{name}"));
        raw(&old.db()).execute_batch(conflict).unwrap();
        let before = std::fs::read(old.db()).unwrap();
        let before_schema = schema(&old.db());

        assert!(SqliteJournal::open(&old.db()).is_err(), "{name}");
        assert_eq!(schema(&old.db()), before_schema, "{name}: a part is in");
        assert!(
            std::fs::read(old.db()).unwrap() == before,
            "{name}: the file changed"
        );

        assert!(
            SqliteJournal::open_or_recover(&old.db()).is_err(),
            "{name}: not damaged, so an error as before"
        );
        assert_eq!(old.dir.journal_files(), ["journal.sqlite"], "{name}");
        assert!(std::fs::read(old.db()).unwrap() == before, "{name}");

        // With the obstacle gone the same file is upgraded, with its history.
        raw(&old.db()).execute_batch(remove).unwrap();
        let journal = SqliteJournal::open(&old.db()).unwrap();
        old.assert_batches(&journal);
    }
}

const CHILD_JOURNAL: &str = "TAGREX_TEST_JOURNAL_TO_OPEN";

/// Not a test: the program that `a_killed_program_…` starts and stops.
#[test]
fn child_that_opens_the_journal_it_is_told_to() {
    if let Some(path) = std::env::var_os(CHILD_JOURNAL) {
        drop(SqliteJournal::open(Path::new(&path)).unwrap());
    }
}

/// The program stops in the middle: killed when it starts to write, and when
/// its first transaction is in the file. Either way the next start finds the
/// journal as it was before, or all of it.
#[test]
fn a_killed_program_leaves_all_of_the_journal_or_nothing() {
    let reference = TempDir::new("killed-reference");
    let whole = whole_schema(&reference);
    for (kind, trigger) in [
        ("new", "write"),
        ("new", "commit"),
        ("old", "write"),
        ("old", "commit"),
    ] {
        let label = format!("{kind} journal, killed at the first {trigger}");
        let tag = format!("killed-{kind}-{trigger}");
        let (dir, old) = if kind == "old" {
            let old = OldJournal::new(&tag);
            (None, Some(old))
        } else {
            (Some(TempDir::new(&tag)), None)
        };
        let db = old
            .as_ref()
            .map(OldJournal::db)
            .unwrap_or_else(|| dir.as_ref().unwrap().db());
        let before = old
            .as_ref()
            .map(|old| schema(&old.db()))
            .unwrap_or_default();
        let counted = commits(&db);
        let rollback = PathBuf::from(format!("{}-journal", db.display()));

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_that_opens_the_journal_it_is_told_to"])
            .env(CHILD_JOURNAL, &db)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        while child.try_wait().unwrap().is_none() {
            let now = match trigger {
                "write" => rollback.exists(),
                // Read by hand: the header may be half-way through a write.
                _ => std::fs::read(&db)
                    .ok()
                    .and_then(|bytes| Some(bytes.get(24..28)? != counted.to_be_bytes()))
                    .unwrap_or(false),
            };
            if now {
                let _ = child.kill();
                break;
            }
            std::thread::yield_now();
        }
        child.wait().unwrap();

        let found = schema(&db);
        assert!(
            found == before || found == whole,
            "{label}: {} of {} pieces are in the file",
            found.len(),
            whole.len()
        );
        // The next start finishes the work, and the history is there.
        let journal = SqliteJournal::open(&db).unwrap();
        assert_eq!(schema(&db), whole, "{label}");
        match &old {
            Some(old) => old.assert_batches(&journal),
            None => assert!(journal.batches().unwrap().is_empty()),
        }
    }
}

// ---------------------------------------------------------------------------
// 2. An older journal keeps its batches
// ---------------------------------------------------------------------------

#[test]
fn the_batches_of_the_oldest_journal_are_undone_after_the_upgrade() {
    let old = OldJournal::new("undo-old");
    {
        let journal = SqliteJournal::open(&old.db()).unwrap();
        old.assert_batches(&journal);
    }
    // The next start reads the same.
    let mut journal = SqliteJournal::open(&old.db()).unwrap();
    old.assert_batches(&journal);
    let roots = [old.dir.path().to_path_buf()];

    Executor::undo(&mut journal, BatchId(7), &roots).unwrap();
    assert!(old.two.is_file() && !old.renamed.exists());
    assert!(TagEngine::read(&old.two).unwrap().tags.is_empty());
    assert_eq!(
        TagEngine::read(&old.one)
            .unwrap()
            .tags
            .get(&TagField::Artist)
            .map(String::as_str),
        Some("First Artist"),
        "the other batch is still applied"
    );
    // The rows of the undone batch go with it, those of the other one stay.
    assert_eq!(count(&old.db(), "file_changes"), 1);
    assert_eq!(count(&old.db(), "field_changes"), 1);

    Executor::undo(&mut journal, BatchId(3), &roots).unwrap();
    assert!(TagEngine::read(&old.one).unwrap().tags.is_empty());
    assert!(journal.batches().unwrap().is_empty());
    assert_eq!(count(&old.db(), "file_changes"), 0);
    assert_eq!(count(&old.db(), "field_changes"), 0);
}

/// The id of a new batch is above all that were there, so an id never names
/// another batch.
#[test]
fn an_upgraded_journal_takes_new_batches() {
    let old = OldJournal::new("record-old");
    let mut journal = SqliteJournal::open(&old.db()).unwrap();
    let id = apply_one(&old.dir, "three.flac", &mut journal);
    assert_eq!(id, BatchId(8));
    drop(journal);
    let mut journal = SqliteJournal::open(&old.db()).unwrap();
    let ids: Vec<_> = journal.batches().unwrap().iter().map(|b| b.id).collect();
    assert_eq!(ids, [BatchId(8), BatchId(7), BatchId(3)]);
    let undone = Executor::undo(&mut journal, id, &[old.dir.path().to_path_buf()]);
    undone.unwrap();
    old.assert_batches(&journal);
}

/// A batch removed from the journal takes its rows with it in the connection
/// that made the journal too: SQLite ignores a change of that setting while a
/// transaction is open.
#[test]
fn a_batch_of_a_new_journal_goes_with_its_rows() {
    let dir = TempDir::new("cascade");
    let mut journal = SqliteJournal::open(&dir.db()).unwrap();
    let id = apply_one(&dir, "one.flac", &mut journal);
    assert_eq!(count(&dir.db(), "field_changes"), 1);
    journal.rollback(id).unwrap();
    for table in ["batches", "file_changes", "field_changes", "applied_values"] {
        assert_eq!(count(&dir.db(), table), 0, "{table}");
    }
}

// ---------------------------------------------------------------------------
// 3. A journal that is up to date
// ---------------------------------------------------------------------------

/// An up-to-date journal with one batch, as version 1.19.1 leaves it: that
/// version keeps no version number in the file.
fn up_to_date(tag: &str) -> (TempDir, BatchId) {
    let dir = TempDir::new(tag);
    let mut journal = SqliteJournal::open(&dir.db()).unwrap();
    let id = apply_one(&dir, "one.flac", &mut journal);
    drop(journal);
    raw(&dir.db())
        .execute_batch("PRAGMA user_version = 0")
        .unwrap();
    (dir, id)
}

fn assert_one_batch(journal: &SqliteJournal, dir: &TempDir, id: BatchId) {
    let batches = journal.batches().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].id, id);
    let headers = journal.headers(&[dir.path().to_path_buf()]).unwrap();
    assert_eq!(headers.len(), 1);
}

#[test]
fn the_open_of_an_up_to_date_journal_does_not_write() {
    let (dir, id) = up_to_date("no-write");
    let bytes = std::fs::read(dir.db()).unwrap();
    let modified = std::fs::metadata(dir.db()).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    for _ in 0..2 {
        let journal = SqliteJournal::open(&dir.db()).unwrap();
        assert_one_batch(&journal, &dir, id);
        drop(journal);
        let (journal, aside) = SqliteJournal::open_or_recover(&dir.db()).unwrap();
        assert_eq!(aside, None);
        assert_one_batch(&journal, &dir, id);
    }
    assert!(std::fs::read(dir.db()).unwrap() == bytes);
    assert_eq!(
        std::fs::metadata(dir.db()).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(dir.journal_files(), ["journal.sqlite"]);
}

/// An older journal is up to date once it is upgraded.
#[test]
fn the_second_open_of_an_upgraded_journal_does_not_write() {
    let old = OldJournal::new("second-open");
    drop(SqliteJournal::open(&old.db()).unwrap());
    let bytes = std::fs::read(old.db()).unwrap();
    old.assert_batches(&SqliteJournal::open(&old.db()).unwrap());
    assert!(std::fs::read(old.db()).unwrap() == bytes);
}

#[cfg(unix)]
mod read_only {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn chmod(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Whether the permissions hold here: they do not for the superuser.
    fn is_read_only(path: &Path) -> bool {
        std::fs::OpenOptions::new().write(true).open(path).is_err()
    }

    /// The folder is read-only too, so not even a file next to it can be made.
    #[test]
    fn a_read_only_journal_that_is_up_to_date_opens() {
        let (dir, id) = up_to_date("read-only");
        let bytes = std::fs::read(dir.db()).unwrap();
        chmod(&dir.db(), 0o444);
        chmod(dir.path(), 0o555);
        let opened = SqliteJournal::open(&dir.db())
            .map(|journal| journal.batches().unwrap().len())
            .map_err(|err| err.to_string());
        let recovered = SqliteJournal::open_or_recover(&dir.db())
            .map(|(journal, aside)| (journal.batches().unwrap()[0].id, aside))
            .map_err(|err| err.to_string());
        chmod(dir.path(), 0o755);
        assert_eq!(opened, Ok(1));
        assert_eq!(recovered, Ok((id, None)));
        assert!(std::fs::read(dir.db()).unwrap() == bytes);
    }

    /// An older journal that cannot be written is an error, and stays in its
    /// place: it is not damaged.
    #[test]
    fn a_read_only_older_journal_is_not_set_aside() {
        let old = OldJournal::new("read-only-old");
        let bytes = std::fs::read(old.db()).unwrap();
        chmod(&old.db(), 0o444);
        if !is_read_only(&old.db()) {
            return;
        }
        assert!(SqliteJournal::open_or_recover(&old.db()).is_err());
        assert_eq!(old.dir.journal_files(), ["journal.sqlite"]);
        assert!(std::fs::read(old.db()).unwrap() == bytes);
        chmod(&old.db(), 0o644);
        old.assert_batches(&SqliteJournal::open(&old.db()).unwrap());
    }
}

/// Another TagRex is in the middle of recording a batch.
#[test]
fn an_up_to_date_journal_opens_while_another_connection_writes() {
    let (dir, id) = up_to_date("write-lock");
    let writer = raw(&dir.db());
    writer
        .execute_batch(
            "BEGIN IMMEDIATE;
             INSERT INTO batches (description, applied_at) VALUES ('not committed', 1);",
        )
        .unwrap();
    let start = Instant::now();
    let journal = SqliteJournal::open(&dir.db()).unwrap();
    assert_one_batch(&journal, &dir, id);
    let (journal, aside) = SqliteJournal::open_or_recover(&dir.db()).unwrap();
    assert_eq!(aside, None);
    assert_one_batch(&journal, &dir, id);
    drop(journal);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "the open does not wait for the writer"
    );
    writer.execute_batch("ROLLBACK").unwrap();
}

/// The open ends its transaction: a journal that stays open for the whole
/// session must not lock out another program.
#[test]
fn an_open_journal_holds_no_lock() {
    let (current, _) = up_to_date("lock-current");
    let fresh = TempDir::new("lock-new");
    let old = OldJournal::new("lock-old");
    for db in [current.db(), fresh.db(), old.db()] {
        let journal = SqliteJournal::open(&db).unwrap();
        let other = raw(&db);
        other.busy_timeout(Duration::ZERO).unwrap();
        other
            .execute_batch(
                "BEGIN IMMEDIATE;
                 INSERT INTO batches (description, applied_at) VALUES ('other', 1);
                 COMMIT;",
            )
            .unwrap_or_else(|err| panic!("{}: {err}", db.display()));
        assert_eq!(journal.batches().unwrap()[0].description, "other");
    }
}

// ---------------------------------------------------------------------------
// 4. Two programs at the same time
// ---------------------------------------------------------------------------

/// `programs` connections open the journal at `db` at the same moment, and each
/// one then reads it.
fn open_together(db: &Path, programs: usize) -> Vec<Result<usize, String>> {
    let barrier = Barrier::new(programs);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..programs)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    let journal = SqliteJournal::open(db).map_err(|err| err.to_string())?;
                    let batches = journal.batches().map_err(|err| err.to_string())?;
                    Ok(batches.len())
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    })
}

#[test]
fn programs_that_open_the_same_new_journal_all_succeed() {
    let dir = TempDir::new("together-new");
    let whole = whole_schema(&dir);
    for round in 0..15 {
        let programs = 2 + round % 3;
        let db = dir.path().join(format!("journal-{round}.sqlite"));
        assert_eq!(
            open_together(&db, programs),
            vec![Ok(0); programs],
            "round {round}"
        );
        assert_eq!(schema(&db), whole, "round {round}");
    }
}

#[test]
fn programs_that_open_the_same_old_journal_all_succeed() {
    let old = OldJournal::new("together-old");
    let whole = whole_schema(&old.dir);
    let before = std::fs::read(old.db()).unwrap();
    for round in 0..15 {
        let programs = 2 + round % 3;
        std::fs::write(old.db(), &before).unwrap();
        assert_eq!(
            open_together(&old.db(), programs),
            vec![Ok(2); programs],
            "round {round}"
        );
        assert_eq!(schema(&old.db()), whole, "round {round}");
        old.assert_batches(&SqliteJournal::open(&old.db()).unwrap());
    }
}

/// Open `db` in another thread while `writer` has a write transaction, let it
/// wait for some time, then commit.
fn open_during(db: &Path, writer: &rusqlite::Connection) -> Result<usize, String> {
    std::thread::scope(|scope| {
        let (started, starts) = mpsc::channel();
        let opener = scope.spawn(move || {
            started.send(()).unwrap();
            let journal = SqliteJournal::open(db).map_err(|err| err.to_string())?;
            let batches = journal.batches().map_err(|err| err.to_string())?;
            Ok(batches.len())
        });
        starts.recv().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        writer.execute_batch("COMMIT").unwrap();
        opener.join().unwrap()
    })
}

/// The other program is slow: the open waits for it and does not give up at
/// once.
#[test]
fn the_open_waits_for_a_program_that_makes_the_same_journal() {
    let dir = TempDir::new("wait-new");
    let whole = whole_schema(&dir);
    let writer = raw(&dir.db());
    writer
        .execute_batch(&format!("BEGIN IMMEDIATE; {FIRST_SCHEMA}"))
        .unwrap();
    assert_eq!(open_during(&dir.db(), &writer), Ok(0));
    assert_eq!(schema(&dir.db()), whole);
}

/// The other program is in the middle of the same upgrade. What it adds is not
/// visible until it commits, so what is missing has to be looked for again after
/// the wait: a column that is added twice is an error.
#[test]
fn the_open_waits_for_a_program_that_upgrades_the_same_journal() {
    let old = OldJournal::new("wait-old");
    let whole = whole_schema(&old.dir);
    let writer = raw(&old.db());
    writer
        .execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE file_changes ADD COLUMN copied INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE batches ADD COLUMN message TEXT;
             ALTER TABLE batches ADD COLUMN interrupted INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE batches ADD COLUMN portable_lyrics INTEGER NOT NULL DEFAULT 0;",
        )
        .unwrap();
    assert_eq!(open_during(&old.db(), &writer), Ok(2));
    assert_eq!(schema(&old.db()), whole);
    old.assert_batches(&SqliteJournal::open(&old.db()).unwrap());
}

// ---------------------------------------------------------------------------
// 5. A damaged journal
// ---------------------------------------------------------------------------

/// Set aside byte for byte: what an upgrade did before it met the damage is not
/// in the file that is kept for recovery.
#[test]
fn a_damaged_older_journal_is_set_aside_as_it_was() {
    for damage in ["page", "cut", "header"] {
        let old = OldJournal::new(&format!("damaged-{damage}"));
        let db = old.db();
        let whole = whole_schema(&old.dir);
        let root: usize = {
            let conn = raw(&db);
            conn.query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = 'file_changes'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap() as usize
        };
        let mut bytes = std::fs::read(&db).unwrap();
        let page = usize::from(u16::from_be_bytes(bytes[16..18].try_into().unwrap()));
        match damage {
            "page" => bytes[(root - 1) * page..root * page].fill(0xFF),
            "cut" => bytes.truncate(bytes.len() - page),
            _ => bytes[16..100].fill(0xFF),
        }
        std::fs::write(&db, &bytes).unwrap();

        let (journal, aside) = SqliteJournal::open_or_recover(&db)
            .unwrap_or_else(|err| panic!("{damage}: the folder does not open: {err}"));
        let aside = aside.unwrap_or_else(|| panic!("{damage}: nothing set aside"));
        assert!(
            std::fs::read(&aside).unwrap() == bytes,
            "{damage}: the file set aside is not as it was"
        );
        assert!(journal.batches().unwrap().is_empty(), "{damage}");
        assert_eq!(commits(&db), 1, "{damage}: the fresh journal");
        assert_eq!(schema(&db), whole, "{damage}: the fresh journal");
    }
}
