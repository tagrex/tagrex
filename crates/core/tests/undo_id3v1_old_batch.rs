//! #1030, criterion 7: a batch recorded before the journal kept the ID3v1
//! tags of its files undoes as before.
//!
//! Such a batch has an empty `id3v1_tags` list. It is built here from a batch
//! the executor applied, with that list emptied, and recorded in a fresh
//! journal: a `VecJournal`, and an SQLite journal that is closed and opened
//! again before the undo. "As before" is what the undo did before #1030: the
//! fields get their old values back, and an ID3v1 tag is kept in step only
//! when the file still has one; the undo does not make one up.
//!
//! In a file of its own because it names the new field of [`AppliedBatch`]:
//! the tests of `undo_id3v1.rs` still build without it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use tagrex_core::journal::{AppliedBatch, BatchId, SqliteJournal, UndoJournal, VecJournal};
use tagrex_core::model::{
    set_legacy_code_page, set_write_id3v23, TagBlockKind, TagEngine, TagField,
};
use tagrex_core::plan::{ChangePlan, Executor, FieldChange, FileChange};

static TURN: Mutex<()> = Mutex::new(());

/// Holds the app-wide preferences for one test, and puts them back at its end.
struct Preferences(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Preferences {
    fn take() -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        set_write_id3v23(false);
        set_legacy_code_page("");
        Self(turn)
    }
}

impl Drop for Preferences {
    fn drop(&mut self) {
        set_write_id3v23(false);
        set_legacy_code_page("");
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A scratch directory for one case, removed when the case is done with it.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tagrex-undo-id3v1-old-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn roots(&self) -> Vec<PathBuf> {
        vec![self.0.clone()]
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn tags_of(path: &Path) -> BTreeMap<TagField, String> {
    TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{} does not read: {err}", path.display()))
        .tags
}

/// The ID3v1 tag the file ends with, if it ends with one.
fn tail_id3v1(file: &[u8]) -> Option<Vec<u8>> {
    let at = file.len().checked_sub(128)?;
    (&file[at..at + 3] == b"TAG").then(|| file[at..].to_vec())
}

fn tail_of(path: &Path) -> Option<Vec<u8>> {
    tail_id3v1(&std::fs::read(path).unwrap())
}

/// The title of an ID3v1 tag, by the standard: bytes 3 to 33, without the
/// zero padding.
fn v1_title(tag: &[u8]) -> String {
    let raw = &tag[3..33];
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).to_string()
}

// The file: an ID3v2.3 tag, silent MPEG audio and an ID3v1.1 tag with the
// same values.

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

fn frame(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [
        id.as_slice(),
        &(body.len() as u32).to_be_bytes(),
        &[0, 0],
        body,
    ]
    .concat()
}

fn text(value: &str) -> Vec<u8> {
    [&[0], value.as_bytes()].concat()
}

fn padded(text: &str, len: usize) -> Vec<u8> {
    let mut out = text.as_bytes().to_vec();
    out.resize(len, 0);
    out
}

fn mp3() -> (Vec<u8>, Vec<u8>) {
    let mut content = [
        frame(b"TIT2", &text("Title")),
        frame(b"TPE1", &text("Artist")),
        frame(b"TALB", &text("Album")),
        frame(b"TYER", &text("2020")),
        frame(b"TRCK", &text("5")),
        frame(b"TCON", &text("Rock")),
        frame(b"COMM", b"\0eng\0Note"),
    ]
    .concat();
    content.extend([0; 64]);
    let id3v2 = [
        b"ID3\x03\0\0".as_slice(),
        &syncsafe(content.len()),
        &content,
    ]
    .concat();
    let mut audio_frame = vec![0xFF, 0xFB, 0x90, 0x00];
    audio_frame.resize(417, 0);
    let id3v1 = [
        b"TAG".to_vec(),
        padded("Title", 30),
        padded("Artist", 30),
        padded("Album", 30),
        padded("2020", 4),
        padded("Note", 28),
        vec![0, 5, 17],
    ]
    .concat();
    (
        [id3v2, audio_frame.repeat(20), id3v1.clone()].concat(),
        id3v1,
    )
}

fn clear_change(path: &Path) -> FileChange {
    FileChange {
        path: path.to_path_buf(),
        tag_changes: tags_of(path)
            .into_iter()
            .map(|(field, value)| FieldChange {
                field,
                old: Some(value),
                new: None,
            })
            .collect(),
        ..FileChange::default()
    }
}

fn title_change(path: &Path) -> FileChange {
    FileChange {
        path: path.to_path_buf(),
        tag_changes: vec![FieldChange {
            field: TagField::Title,
            old: Some("Title".to_string()),
            new: Some("New Title".to_string()),
        }],
        ..FileChange::default()
    }
}

/// Apply `change`, then record the batch again in `journal` as a batch from
/// before #1030 would be: with no ID3v1 tags. Returns its id there.
fn record_as_old(change: FileChange, dir: &TempDir, journal: &mut dyn UndoJournal) -> BatchId {
    let plan = ChangePlan {
        description: "Edit".to_string(),
        changes: vec![change],
        ..ChangePlan::default()
    };
    let applied = Executor::apply(&plan, &mut VecJournal::new(), &dir.roots())
        .unwrap_or_else(|err| panic!("the write failed: {err:?}"));
    let old = AppliedBatch {
        id: BatchId(0),
        id3v1_tags: Vec::new(),
        lyrics_frames: Vec::new(),
        portable_lyrics: true,
        interrupted: true,
        ..applied
    };
    let id = journal.record(&old).unwrap();
    let finished = AppliedBatch {
        id,
        interrupted: false,
        ..old
    };
    journal.finish(id, &finished).unwrap();
    id
}

/// Apply `change`, record it as an old batch in a fresh journal, run
/// `after_write`, and undo the batch. The SQLite journal is closed and opened
/// again from its file before the undo, as on a restart.
fn apply_old_and_undo(sqlite: bool, dir: &TempDir, change: FileChange, after_write: impl Fn()) {
    let at = if sqlite {
        "sqlite journal"
    } else {
        "vec journal"
    };
    if sqlite {
        let db = dir.0.join("journal.sqlite");
        let mut journal = SqliteJournal::open(&db).unwrap();
        let id = record_as_old(change, dir, &mut journal);
        after_write();
        drop(journal);
        let mut journal = SqliteJournal::open(&db).unwrap();
        Executor::undo(&mut journal, id, &dir.roots())
            .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
        assert!(journal.batches().unwrap().is_empty(), "{at}");
    } else {
        let mut journal = VecJournal::new();
        let id = record_as_old(change, dir, &mut journal);
        after_write();
        Executor::undo(&mut journal, id, &dir.roots())
            .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
        assert!(journal.batches().unwrap().is_empty(), "{at}");
    }
}

/// An old batch whose write removed the ID3v1 tag: its undo succeeds and
/// the fields show again; no ID3v1 tag is made up, as before.
#[test]
fn c7_an_old_batch_that_removed_the_id3v1_tag_undoes_as_before() {
    let _turn = Preferences::take();
    for sqlite in [false, true] {
        let dir = TempDir::new("removed");
        let (bytes, _) = mp3();
        let path = dir.file("track.mp3", &bytes);
        let before = tags_of(&path);
        apply_old_and_undo(sqlite, &dir, clear_change(&path), || {
            assert!(tail_of(&path).is_none(), "the write kept the ID3v1 tag");
        });
        assert_eq!(tags_of(&path), before, "sqlite {sqlite}: the fields");
        assert!(
            tail_of(&path).is_none(),
            "sqlite {sqlite}: the undo of an old batch made up an ID3v1 tag"
        );
        assert_eq!(
            TagEngine::read_block(&path, TagBlockKind::Id3v1).unwrap(),
            None,
            "sqlite {sqlite}"
        );
    }
}

/// An old batch of an ordinary edit on a file that kept its ID3v1 tag: the
/// undo gives the field its old value back and keeps the ID3v1 tag in step.
#[test]
fn c7_an_old_batch_of_an_ordinary_edit_undoes_as_before() {
    let _turn = Preferences::take();
    for sqlite in [false, true] {
        let dir = TempDir::new("edit");
        let (bytes, _) = mp3();
        let path = dir.file("track.mp3", &bytes);
        let before = tags_of(&path);
        apply_old_and_undo(sqlite, &dir, title_change(&path), || {
            let tail = tail_of(&path).expect("the write removed the ID3v1 tag");
            assert_eq!(v1_title(&tail), "New Title", "ID3v1 is not in step");
        });
        assert_eq!(tags_of(&path), before, "sqlite {sqlite}: the fields");
        let tail = tail_of(&path).expect("the undo removed the ID3v1 tag");
        assert_eq!(
            v1_title(&tail),
            "Title",
            "sqlite {sqlite}: ID3v1 not in step"
        );
    }
}
