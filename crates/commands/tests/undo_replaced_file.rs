//! #1081: a batch gave a file a new name and wrote into it, the renamed file is
//! gone, and a file is at the old name. The undo writes into it without a
//! question only when it is the file as the batch left it. The numbers in the
//! comments are the acceptance criteria of the issue.
//!
//! Each case is one batch that writes into `Песня.mp3` and renames it with the
//! lyrics next to it, renames `Locked/mate.flac` with a new artist, and gives
//! `Tags/tagged.flac` a new artist. What must be on the disk after it is what
//! the undo of the same batch leaves with every file in its place, except for
//! the file that took the old name.
//!
//! "A different file" is another recording: twice as much audio. So its length
//! differs from that of the file of the batch, and it is a different file also
//! when both are written within one tick of the clock of the file system. A
//! test that needs the same length sets another time and says so.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use lyrics_fixture::{ape_tag, id3_frame, id3_tag, id3v1, mpeg_audio, text_utf16, ALL};
use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::{App, SettingsDto};
use tagrex_core::model::{CoverArt, TagBlockKind, TagEngine, TagField};
use tagrex_core::plan::{UndoMode, UndoOptions};
use undo_harness::*;
use Write::*;

const STRICT: UndoOptions = options(UndoMode::Strict, false);
const KEEP: UndoOptions = options(UndoMode::KeepChanged, false);
const OVERWRITE: UndoOptions = options(UndoMode::Overwrite, false);

const fn options(mode: UndoMode, skip_missing: bool) -> UndoOptions {
    UndoOptions { mode, skip_missing }
}

fn run(app: &mut App, id: i64, options: UndoOptions) -> Result<Value, Value> {
    app.undo_with_options(id, options, &mut |_| {})
        .map(|report| serde_json::to_value(report).unwrap())
        .map_err(answer)
}

#[track_caller]
fn undo(app: &mut App, id: i64, options: UndoOptions, context: &str) -> Value {
    run(app, id, options).unwrap_or_else(|refused| panic!("{context}: {refused}"))
}

/// The undo asks about `path` and changes nothing.
#[track_caller]
fn assert_asks(library: &mut Library, id: i64, options: UndoOptions, path: &Path, context: &str) {
    let before = library.tree();
    let batches = history(&library.app);
    let redo = library.app.redo_count();
    let refused = match run(&mut library.app, id, options) {
        Err(refused) => refused,
        Ok(done) => panic!("{context}: undone without a question: {done}"),
    };
    let asked = code(&refused);
    assert_eq!(asked, "error.plan.changedSinceApplied", "{context}");
    let args = &refused["message"]["args"];
    assert_eq!(args["path"], key(path), "{context}");
    let renamed = refused.get("renamed").unwrap_or(&Value::Null);
    assert!(renamed.is_null(), "{context}: nothing changed: {refused}");
    assert_tree(&library.tree(), &before, context);
    assert_eq!(history(&library.app), batches, "{context}");
    assert_eq!(library.app.redo_count(), redo, "{context}");
}

/// The `[path, field]` pairs of `kept`, sorted: the issue gives them no order. A
/// pair that is there twice stays there twice.
fn kept(answer: &Value) -> Pairs {
    let list = answer["kept"].as_array().unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_string();
    let mut kept: Pairs = list
        .iter()
        .map(|one| (text(&one["path"]), text(&one["field"])))
        .collect();
    kept.sort();
    kept
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

fn set_modified(path: &Path, time: SystemTime) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

/// A time that no write in a test gives: one of the past, in whole seconds.
fn long_ago() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
}

// ---------------------------------------------------------------------------
// The batch and the files
// ---------------------------------------------------------------------------

/// What the batch writes into the file that it renames.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Write {
    /// It removes the ID3v1 tag.
    RemoveV1,
    /// It makes an APE tag of the ID3v1 tag: two blocks change.
    Convert,
    Artist,
    Cover,
}

const EACH: [&[Write]; 5] = [
    &[RemoveV1],
    &[Convert],
    &[Artist],
    &[Cover],
    &[RemoveV1, Artist, Cover],
];

const V1_ARTIST: &str = "Old artist";

fn old_v1() -> Vec<u8> {
    id3v1("Old title", V1_ARTIST)
}

/// An MP3 with `frames` times twenty frames of audio.
fn mp3(title: &str, artist: &str, audio: usize, end: &[u8]) -> Vec<u8> {
    let frames = [
        id3_frame(4, b"TIT2", &text_utf16(title)),
        id3_frame(4, b"TPE1", &text_utf16(artist)),
    ];
    let audio = mpeg_audio().repeat(audio);
    [id3_tag(4, &frames), audio, end.to_vec()].concat()
}

struct Case {
    library: Library,
    writes: &'static [Write],
    id: i64,
    old: PathBuf,
    new: PathBuf,
    mate: [PathBuf; 2],
    tagged: PathBuf,
    /// The images that the batch left in the file.
    covers: Vec<CoverArt>,
    /// The library as the batch left it, and after an undo with every file.
    applied: Tree,
    undone: Tree,
}

const OLD: &str = "Песня.mp3";
const NEW: &str = "Björk - Song.mp3";
const MATE: &str = "Locked/mate.flac";
const TAGS: &str = "Tags/tagged.flac";

impl Case {
    fn open(name: &str, writes: &'static [Write]) -> Self {
        let mut library = Library::open(name);
        let old = library.dir.join(OLD);
        let original = mp3("Old title", V1_ARTIST, 1, &old_v1());
        put(&old, &original);
        library.file("Песня.lrc", b"[00:01.00]Line\n");
        let mate = library.song(MATE, None);
        let tagged = library.song(TAGS, None);

        let app = &library.app;
        let one = std::slice::from_ref(&old);
        let mut plan = app.preview_rename_file(&old, "Björk - Song").unwrap();
        let change = &mut plan.changes[0];
        assert_eq!(change.sidecar_renames.len(), 1);
        for write in writes {
            let part = match write {
                RemoveV1 => app.preview_remove_tag_block(one, "id3v1"),
                Convert => app.preview_convert_tag_block(one, "id3v1", "ape", None),
                Artist => Ok(artist_plan(app, &[&old], "Batch")),
                Cover => app.preview_cover_embed(one, &cover()),
            };
            let part = part.unwrap().changes.remove(0);
            change.tag_changes.extend(part.tag_changes);
            change.block_changes.extend(part.block_changes);
            change.cover_change = part.cover_change.or(change.cover_change.take());
        }
        let mate_new = mate.with_file_name("mate new.flac");
        let files = [(mate, mate_new)];
        plan.changes
            .extend(renames_with_artist(app, &files, "Batch").changes);
        plan.changes
            .extend(artist_plan(app, &[&tagged], "Batch").changes);
        let [(mate, mate_new)] = files;

        let before = library.tree();
        let first = library.apply(&plan).id;
        library.app.undo(first).unwrap();
        let undone = library.tree();
        let Entry::File(back) = &undone[OLD] else {
            panic!("a file");
        };
        assert_eq!(back[back.len() - 128..], old_v1(), "the ID3v1 tag");
        for (name, entry) in &before {
            if let Entry::File(bytes) = entry {
                std::fs::write(library.dir.join(name), bytes).unwrap();
            }
        }
        let id = library.apply(&plan).id;
        let new = library.dir.join(NEW);
        let case = Self {
            writes,
            id,
            covers: TagEngine::read_covers(&new).unwrap(),
            applied: library.tree(),
            library,
            old,
            new,
            mate: [mate, mate_new],
            tagged,
            undone,
        };
        assert!(!case.old.exists());
        // The batch did what the name of the write says.
        let left = std::fs::read(&case.new).unwrap();
        assert_eq!(ends_with_v1(&left), !case.changes_blocks());
        assert_eq!(case.covers.len(), usize::from(writes.contains(&Cover)));
        case
    }

    fn changes_blocks(&self) -> bool {
        self.writes.contains(&RemoveV1) || self.writes.contains(&Convert)
    }

    /// A different file whose changed parts read as the batch left them, by
    /// chance: the same artist, the same image, no ID3v1 tag.
    fn equal_by_chance(&self) -> Vec<u8> {
        let artist = match self.writes.contains(&Artist) {
            true => "Batch",
            false => "Someone",
        };
        let end = if self.writes.contains(&Convert) {
            let item = |name: &str, value: &str| (name.to_string(), value.into(), 0);
            ape_tag(&[item("Title", "Old title"), item("Artist", V1_ARTIST)])
        } else if self.changes_blocks() {
            Vec::new()
        } else {
            id3v1("Another", artist)
        };
        self.made(mp3("Another", artist, 2, &end), &self.covers)
    }

    /// A different file whose changed parts read as nothing that the batch knows.
    fn with_other_values(&self) -> Vec<u8> {
        let end = id3v1("Another", "Someone");
        let mut covers = self.covers.clone();
        for cover in &mut covers {
            cover.description = "Another image".to_string();
        }
        self.made(mp3("Another", "Someone", 2, &end), &covers)
    }

    /// A different file whose changed parts read as they were before the batch.
    fn as_before(&self) -> Vec<u8> {
        mp3("Another", V1_ARTIST, 2, &old_v1())
    }

    /// `bytes` with images, made outside the library.
    fn made(&self, bytes: Vec<u8>, covers: &[CoverArt]) -> Vec<u8> {
        let path = put(&self.library.base.join("made/made.mp3"), &bytes);
        if !covers.is_empty() {
            TagEngine::write_covers(&path, covers).unwrap();
        }
        let made = std::fs::read(path).unwrap();
        let Entry::File(left) = &self.applied[NEW] else {
            panic!("a file");
        };
        assert_ne!(made.len(), left.len(), "a different file");
        made
    }

    /// The renamed file is deleted, and `bytes` are saved under its old name.
    fn replace(&self, bytes: &[u8]) {
        std::fs::remove_file(&self.new).unwrap();
        std::fs::write(&self.old, bytes).unwrap();
    }

    /// The library after an undo that left `bytes` at the old name.
    fn undone_but(&self, bytes: &[u8]) -> Tree {
        let mut tree = self.undone.clone();
        tree.insert(OLD.to_string(), Entry::File(bytes.to_vec()));
        tree
    }

    /// What `kept` names for the file (criterion 2).
    fn kept(&self) -> Pairs {
        let mut fields = Vec::new();
        if self.writes.contains(&Artist) {
            fields.push("artist");
        }
        if self.writes.contains(&Cover) {
            fields.push("cover");
        }
        if self.changes_blocks() {
            fields.push("tag_blocks");
        }
        let path = key(&self.old);
        let named = fields.iter().map(|field| (path.clone(), field.to_string()));
        named.collect()
    }

    fn asks(&mut self, options: UndoOptions, context: &str) {
        let old = self.old.clone();
        assert_asks(&mut self.library, self.id, options, &old, context);
    }

    /// The undo runs without a question, writes nothing into the file at the old
    /// name, and undoes the rest.
    fn undoes_the_rest_only(&mut self, options: UndoOptions, context: &str) {
        let bytes = std::fs::read(&self.old).unwrap();
        set_modified(&self.old, long_ago());
        let done = undo(&mut self.library.app, self.id, options, context);
        assert_tree(&self.library.tree(), &self.undone_but(&bytes), context);
        assert_eq!(modified(&self.old), long_ago(), "{context}: written");
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(done["missing"], json!([]), "{context}");
        assert_eq!(history(&self.library.app), [0i64; 0], "{context}");
    }

    /// The undo runs without a question and leaves every file as it was.
    fn is_undone_in_full(&mut self, options: UndoOptions, context: &str) {
        let done = undo(&mut self.library.app, self.id, options, context);
        assert_tree(&self.library.tree(), &self.undone, context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(done["missing"], json!([]), "{context}");
        assert_eq!(history(&self.library.app), [0i64; 0], "{context}");
        assert_eq!(self.library.app.redo_count(), 1, "{context}");
    }

    /// Open the library with a journal that version 1.19.1 could have written:
    /// its tables, and of each batch only what they have room for.
    fn with_the_journal_of_an_older_version(&mut self) {
        let path = self.library.base.join("older.sqlite");
        let older = rusqlite::Connection::open(&path).unwrap();
        older
            .execute_batch(include_str!("fixtures/journal-1.19.1.sql"))
            .unwrap();
        let names = |sql: &str| -> Vec<String> {
            let mut found = older.prepare(sql).unwrap();
            let names = found.query_map([], |row| row.get(0)).unwrap();
            names.map(Result::unwrap).collect()
        };
        let tables = names(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        );
        assert_eq!(tables.len(), 23);
        let now = self.library.base.join("journal.sqlite");
        older.pragma_update(None, "foreign_keys", false).unwrap();
        older.execute("ATTACH ?1 AS now", [key(&now)]).unwrap();
        for table in tables {
            let columns = names(&format!("SELECT name FROM pragma_table_info('{table}')"));
            let columns = columns.join(", ");
            older
                .execute_batch(&format!(
                    "INSERT INTO main.{table} ({columns}) SELECT {columns} FROM now.{table}"
                ))
                .unwrap();
        }
        // That version put only copies in this table, and no batch here has one.
        older.execute_batch("DELETE FROM main.copy_stamps").unwrap();
        drop(older);
        self.library.app = App::open(self.library.dir.clone(), &path).unwrap();
        self.library.app.apply_settings(&SettingsDto::default());
        assert_eq!(history(&self.library.app), [self.id]);
    }
}

fn ends_with_v1(bytes: &[u8]) -> bool {
    bytes[bytes.len() - 128..].starts_with(b"TAG")
}

/// Save another song at `path`: it has lyrics, which no file of a batch here has,
/// and `artist`. The padding of a tag can take the lyrics in, and the length is
/// then that of the file of the batch. So the time is an hour later: without it,
/// the two could be one file on a file system with a coarse clock.
fn put_another_song(path: &Path, artist: Option<&str>) -> Vec<u8> {
    let bytes = song_bytes(path, Some("The words of another song"));
    put(path, &bytes);
    if let Some(artist) = artist {
        edit_outside(path, TagField::Artist, artist);
    }
    set_modified(path, SystemTime::now() + Duration::from_secs(3600));
    std::fs::read(path).unwrap()
}

fn artist(path: &Path) -> Option<String> {
    field(path, &TagField::Artist)
}

/// Each kind of write, each without and with a restart (criterion 9).
fn each_case(name: &str, mut test: impl FnMut(&mut Case, &str, bool)) {
    for (n, writes) in EACH.into_iter().enumerate() {
        for restart in [false, true] {
            let mut case = Case::open(&format!("{name}-{n}-{restart}"), writes);
            if restart {
                case.library.restart();
            }
            test(
                &mut case,
                &format!("{writes:?}, restart: {restart}"),
                restart,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 1. A different file is never written without a question
// ---------------------------------------------------------------------------

#[test]
fn a_different_file_with_equal_values_is_asked_about() {
    each_case("replaced-equal", |case, context, _| {
        case.replace(&case.equal_by_chance());
        case.asks(STRICT, context);
        // And again: the first question left nothing behind.
        case.asks(STRICT, context);
    });
}

#[test]
fn a_different_file_with_other_values_is_asked_about() {
    each_case("replaced-other", |case, context, _| {
        case.replace(&case.with_other_values());
        case.asks(STRICT, context);
    });
}

/// The same length with another time, and the same time with another length.
#[test]
fn the_length_or_the_time_alone_does_not_make_it_the_same_file() {
    each_case("replaced-stamp", |case, context, _| {
        let mut bytes = std::fs::read(&case.new).unwrap();
        let time = modified(&case.new);
        // One byte in the last frame of the audio, so every value is the same.
        let audio = mpeg_audio();
        let at = bytes
            .windows(audio.len())
            .position(|part| part == audio)
            .unwrap();
        bytes[at + audio.len() - 1] ^= 0x55;
        case.replace(&bytes);
        // The same length: only the time tells it from the file of the batch
        // without reading it, so it must not be the same by chance.
        set_modified(&case.old, time + Duration::from_secs(3600));
        case.asks(STRICT, &format!("{context}, the same length"));

        std::fs::write(&case.old, case.equal_by_chance()).unwrap();
        set_modified(&case.old, time);
        case.asks(STRICT, &format!("{context}, the same time"));
    });
}

/// The file at the old name has no tags that can be read.
#[test]
fn a_file_that_is_no_audio_is_asked_about_and_can_be_kept() {
    each_case("replaced-damaged", |case, context, _| {
        let bytes = b"the only copy of something else";
        case.replace(bytes);
        case.asks(STRICT, context);
        let done = undo(&mut case.library.app, case.id, KEEP, context);
        assert_tree(&case.library.tree(), &case.undone_but(bytes), context);
        assert_eq!(kept(&done), case.kept(), "{context}");
    });
}

/// Every format: the different file has the artist of the batch.
#[test]
fn a_different_file_of_every_format_is_asked_about() {
    let mut library = Library::open("replaced-formats");
    let files: Vec<(PathBuf, PathBuf)> = ALL
        .iter()
        .map(|kind| {
            let ext = kind.extension();
            let old = library.song(&format!("{ext}.{ext}"), None);
            (old, library.dir.join(format!("{ext} new.{ext}")))
        })
        .collect();
    let plan = renames_with_artist(&library.app, &files, "Batch");
    let id = library.apply(&plan).id;
    library.restart();
    // Each one alone: the others are where the batch left them.
    for (old, new) in &files {
        let context = key(new);
        let left = std::fs::read(new).unwrap();
        std::fs::remove_file(new).unwrap();
        put_another_song(old, Some("Batch"));
        assert_asks(&mut library, id, STRICT, old, &context);
        std::fs::remove_file(old).unwrap();
        std::fs::write(new, left).unwrap();
    }
    // All of them.
    let mut expected = library.tree();
    for (old, new) in &files {
        std::fs::remove_file(new).unwrap();
        let bytes = put_another_song(old, Some("Batch"));
        let name = |path: &Path| key(Path::new(path.file_name().unwrap()));
        expected.remove(&name(new)).unwrap();
        expected.insert(name(old), Entry::File(bytes));
    }
    let done = undo(&mut library.app, id, KEEP, "all formats");
    assert_tree(&library.tree(), &expected, "all formats");
    let mut all: Pairs = files
        .iter()
        .map(|(old, _)| (key(old), "artist".to_string()))
        .collect();
    all.sort();
    assert_eq!(kept(&done), all);
}

/// Beside every other kind of change. The batch also removed the empty folder
/// `Inbox`, and a question does not bring it back.
#[test]
fn a_different_file_in_a_batch_of_every_kind() {
    let mut mixed = Mixed::open("replaced-mixed");
    for (new, field_name) in [(BOTH, "artist"), (TRACK, "cover")] {
        let id = mixed.apply();
        let path = mixed.path(new);
        let file = mixed.files.iter().find(|file| file.new == path).unwrap();
        let (old, name) = (file.old.clone(), key(Path::new(new)));
        let covers = TagEngine::read_covers(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        put_another_song(&old, (new == BOTH).then_some("Batch"));
        if new == TRACK {
            let time = modified(&old);
            TagEngine::write_covers(&old, &covers).unwrap();
            set_modified(&old, time);
        }
        let bytes = std::fs::read(&old).unwrap();
        assert_asks(&mut mixed.library, id, STRICT, &old, &name);

        let done = undo(&mut mixed.library.app, id, KEEP, &name);
        let mut expected = mixed.undone.clone();
        let old_name = key(old.strip_prefix(&mixed.library.dir).unwrap());
        expected.insert(old_name, Entry::File(bytes));
        assert_tree(&mixed.library.tree(), &expected, &name);
        assert_eq!(kept(&done), [(key(&old), field_name.to_string())]);
        assert_eq!(renamed_tracks(&done), mixed.track_renames(&[new]));
    }
}

/// A redo makes a new batch, which knows its files as well.
#[test]
fn a_batch_made_by_a_redo_asks_too() {
    each_case("replaced-redo", |case, context, restart| {
        if restart {
            return;
        }
        case.library.app.undo(case.id).unwrap();
        case.library.app.redo_with(&mut |_| {}).unwrap().unwrap();
        case.id = history(&case.library.app)[0];
        case.replace(&case.equal_by_chance());
        case.asks(STRICT, context);
    });
}

// ---------------------------------------------------------------------------
// 2 and 3. The answers to the question
// ---------------------------------------------------------------------------

#[test]
fn undo_the_untouched_leaves_the_different_file_byte_for_byte() {
    for equal in [true, false] {
        each_case(&format!("replaced-keep-{equal}"), |case, context, _| {
            let context = format!("{context}, equal: {equal}");
            let bytes = match equal {
                true => case.equal_by_chance(),
                false => case.with_other_values(),
            };
            case.replace(&bytes);
            let done = undo(&mut case.library.app, case.id, KEEP, &context);
            // The lyrics next to it are renamed back, as the other files are.
            assert_tree(&case.library.tree(), &case.undone_but(&bytes), &context);
            assert_eq!(kept(&done), case.kept(), "{context}");
            assert_eq!(done["missing"], json!([]), "{context}");
            let mate = (key(&case.mate[1]), key(&case.mate[0]));
            assert_eq!(renamed_tracks(&done), [mate], "{context}");
            assert_eq!(history(&case.library.app), [0i64; 0], "{context}");
            assert_eq!(case.library.app.redo_count(), 0, "{context}");
            assert!(case.library.app.redo_with(&mut |_| {}).unwrap().is_none());
        });
    }
}

/// One field reads as the batch left it, one as before the batch, and one as
/// neither. All are named, and a later edit of another file beside them.
#[test]
fn every_field_of_the_change_is_named() {
    let mut library = Library::open("replaced-fields");
    let [old, edited] = ["old.flac", "edited.flac"].map(|name| library.song(name, None));
    let edits = [
        edit(&old, "artist", "Batch"),
        edit(&old, "album", "Batch album"),
        edit(&old, "title", "Batch title"),
        edit(&edited, "artist", "Batch"),
    ];
    let mut plan = library.app.preview_tag_edits(&edits).unwrap();
    let new = library.dir.join("new.flac");
    for change in &mut plan.changes {
        if change.path == key(&old) {
            change.rename_to = Some(key(&new));
        }
    }
    let id = library.apply(&plan).id;
    std::fs::remove_file(&new).unwrap();
    put_another_song(&old, Some("Batch"));
    let time = modified(&old);
    edit_outside(&old, TagField::Title, "Another title");
    set_modified(&old, time);
    assert_eq!(field(&old, &TagField::Album), None);
    let bytes = std::fs::read(&old).unwrap();
    // Before the other file is edited, so that there is one thing to ask about.
    assert_asks(&mut library, id, STRICT, &old, "fields");
    edit_outside(&edited, TagField::Artist, "Later");

    let done = undo(&mut library.app, id, KEEP, "fields");
    let named = |path: &Path, field: &str| (key(path), field.to_string());
    let mut expected = vec![
        named(&edited, "artist"),
        named(&old, "album"),
        named(&old, "artist"),
        named(&old, "title"),
    ];
    expected.sort();
    assert_eq!(kept(&done), expected);
    assert_eq!(std::fs::read(&old).unwrap(), bytes);
    assert_eq!(artist(&edited).as_deref(), Some("Later"));
}

#[test]
fn the_older_batch_can_be_undone_after_a_file_was_left() {
    let mut library = Library::open("replaced-older");
    let [old, other] = ["old.flac", "other.flac"].map(|name| library.song(name, None));
    let plan = artist_plan(&library.app, &[&other], "First");
    let first = library.apply(&plan).id;
    let new = library.dir.join("new.flac");
    let plan = renames_with_artist(&library.app, &[(old.clone(), new.clone())], "Batch");
    let second = library.apply(&plan).id;
    std::fs::remove_file(&new).unwrap();
    put_another_song(&old, Some("Batch"));
    assert_asks(&mut library, second, STRICT, &old, "the newer batch");
    undo(&mut library.app, second, KEEP, "the newer batch");
    assert_eq!(history(&library.app), [first]);
    undo(&mut library.app, first, STRICT, "the older batch");
    assert_eq!(artist(&other), None);
    assert_eq!(artist(&old).as_deref(), Some("Batch"));
}

#[test]
fn undo_all_writes_into_the_different_file() {
    each_case("replaced-overwrite", |case, context, _| {
        case.replace(&case.equal_by_chance());
        let done = undo(&mut case.library.app, case.id, OVERWRITE, context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(history(&case.library.app), [0i64; 0], "{context}");
        let bytes = std::fs::read(&case.old).unwrap();
        assert_tree(&case.library.tree(), &case.undone_but(&bytes), context);
        if case.changes_blocks() {
            // A write of a field brings the title of the file into this tag too,
            // so only a batch without one gives back the same bytes.
            let v1 = &bytes[bytes.len() - 128..];
            let same = if case.writes.contains(&Artist) {
                33..63
            } else {
                0..128
            };
            assert!(ends_with_v1(&bytes), "{context}");
            assert_eq!(v1[same.clone()], old_v1()[same], "{context}");
        }
        if case.writes.contains(&Convert) {
            let ape = TagEngine::read_block(&case.old, TagBlockKind::Ape).unwrap();
            assert_eq!(ape, None, "{context}");
        }
        if case.writes.contains(&Artist) {
            assert_eq!(artist(&case.old).as_deref(), Some(V1_ARTIST));
        }
        assert_eq!(TagEngine::read_covers(&case.old).unwrap(), []);
        // The rest of the file is its own.
        let title = field(&case.old, &TagField::Title);
        assert_eq!(title.as_deref(), Some("Another"), "{context}");
        let audio = mpeg_audio().repeat(2);
        assert!(bytes.windows(audio.len()).any(|part| part == audio));
    });
}

// ---------------------------------------------------------------------------
// 4 and 5. The file of the batch under its old name
// ---------------------------------------------------------------------------

#[test]
fn the_file_of_the_batch_that_was_renamed_by_hand_is_undone() {
    each_case("replaced-by-hand", |case, context, _| {
        std::fs::rename(&case.new, &case.old).unwrap();
        case.is_undone_in_full(STRICT, context);
    });
}

/// It came back from another drive: a copy with the same bytes and the same
/// time, as a file manager makes it.
#[test]
fn the_file_of_the_batch_that_was_away_is_undone() {
    each_case("replaced-away", |case, context, _| {
        let bytes = std::fs::read(&case.new).unwrap();
        let time = modified(&case.new);
        case.replace(&bytes);
        set_modified(&case.old, time);
        case.is_undone_in_full(STRICT, context);
    });
}

/// An undo gave the file its old name and then stopped at another file.
#[cfg(unix)]
#[test]
fn the_file_that_a_stopped_undo_renamed_is_undone() {
    each_case("replaced-stopped", |case, context, restart| {
        let Some(shut) = Shut::folder(case.mate[0].parent().unwrap()) else {
            return;
        };
        let failed = run(&mut case.library.app, case.id, STRICT).unwrap_err();
        drop(shut);
        assert_eq!(code(&failed), "error.io", "{context}");
        assert!(case.old.is_file() && !case.new.exists(), "{context}");
        // Its name is back, and its tags are not.
        let now = case.library.tree();
        assert_eq!(now.get(OLD), case.applied.get(NEW), "{context}");
        if restart {
            case.library.restart();
        }
        case.is_undone_in_full(STRICT, context);
    });
}

#[test]
fn the_files_of_every_format_are_undone_after_a_rename_by_hand() {
    let mut library = Library::open("replaced-formats-back");
    let files: Vec<(PathBuf, PathBuf)> = ALL
        .iter()
        .map(|kind| {
            let ext = kind.extension();
            let old = library.song(&format!("{ext}.{ext}"), None);
            (old, library.dir.join(format!("{ext} new.{ext}")))
        })
        .collect();
    let plan = renames_with_artist(&library.app, &files, "Batch");
    let id = library.apply(&plan).id;
    library.restart();
    for (old, new) in &files {
        std::fs::rename(new, old).unwrap();
    }
    let done = undo(&mut library.app, id, STRICT, "every format");
    assert_eq!(done["kept"], json!([]));
    for (old, new) in &files {
        assert_eq!(artist(old), None, "{}", old.display());
        let title = field(old, &TagField::Title);
        assert_eq!(title.as_deref(), Some("Seed Title"));
        assert!(!new.exists());
    }
}

/// The later edit is of a field that the batch did not write.
#[test]
fn the_file_of_the_batch_that_was_edited_under_its_old_name_is_asked_about() {
    each_case("replaced-edited", |case, context, _| {
        std::fs::rename(&case.new, &case.old).unwrap();
        edit_outside(&case.old, TagField::Album, "A later album");
        // The edit can fit into the padding of the tag, and the length then
        // stays. An hour later, so that the time differs on every file system.
        let later = modified(&case.old) + Duration::from_secs(3600);
        set_modified(&case.old, later);
        let bytes = std::fs::read(&case.old).unwrap();
        case.asks(STRICT, context);
        let done = undo(&mut case.library.app, case.id, KEEP, context);
        assert_tree(&case.library.tree(), &case.undone_but(&bytes), context);
        assert_eq!(kept(&done), case.kept(), "{context}");
    });
}

// ---------------------------------------------------------------------------
// 6 and 7. Nothing to put back, and nothing to write
// ---------------------------------------------------------------------------

#[test]
fn a_file_that_reads_as_before_the_batch_is_not_written() {
    for (n, options) in [STRICT, KEEP].into_iter().enumerate() {
        each_case(&format!("replaced-before-{n}"), |case, context, _| {
            case.replace(&case.as_before());
            case.undoes_the_rest_only(options, &format!("{context}, {options:?}"));
        });
    }
}

/// One of the three parts of the change does not read as before the batch.
#[test]
fn a_file_that_reads_as_before_in_part_is_asked_about() {
    for part in [RemoveV1, Artist, Cover] {
        let context = format!("{part:?} differs");
        let writes = &[RemoveV1, Artist, Cover];
        let mut case = Case::open(&format!("replaced-in-part-{part:?}"), writes);
        let artist = if part == Artist { "Batch" } else { V1_ARTIST };
        let v1 = old_v1();
        let end: &[u8] = if part == RemoveV1 { &[] } else { &v1 };
        let covers = match part {
            Cover => case.covers.clone(),
            _ => Vec::new(),
        };
        let bytes = case.made(mp3("Another", artist, 2, end), &covers);
        case.replace(&bytes);
        case.asks(STRICT, &context);
        let done = undo(&mut case.library.app, case.id, KEEP, &context);
        assert_tree(&case.library.tree(), &case.undone_but(&bytes), &context);
        assert_eq!(kept(&done), case.kept(), "{context}");
    }
}

/// An undo put the file back in full and then stopped at another one.
#[cfg(unix)]
#[test]
fn a_file_that_a_stopped_undo_put_back_is_not_written_again() {
    each_case("replaced-put-back", |case, context, restart| {
        let (Some(folder), Some(file)) = (
            Shut::folder(case.tagged.parent().unwrap()),
            Shut::new(&case.tagged, 0o444),
        ) else {
            return;
        };
        run(&mut case.library.app, case.id, STRICT).unwrap_err();
        drop((folder, file));
        let now = case.library.tree();
        assert_eq!(now.get(OLD), case.undone.get(OLD), "{context}");
        assert_eq!(artist(&case.tagged).as_deref(), Some("Batch"));
        if restart {
            case.library.restart();
        }
        set_modified(&case.old, long_ago());
        case.is_undone_in_full(STRICT, context);
        assert_eq!(modified(&case.old), long_ago(), "{context}: written");
    });
}

/// The batch only renamed the file and the lyrics next to it.
#[test]
fn a_batch_that_only_renamed_has_nothing_to_ask() {
    for restart in [false, true] {
        for audio in [false, true] {
            let context = format!("audio: {audio}, restart: {restart}");
            let mut case = Case::open(&format!("replaced-renamed-{audio}-{restart}"), &[]);
            if restart {
                case.library.restart();
            }
            case.replace(&match audio {
                true => case.equal_by_chance(),
                false => b"the only copy of something else".to_vec(),
            });
            case.undoes_the_rest_only(STRICT, &context);
        }
    }
}

/// Of a batch of every kind: the files that it only renamed, next to a track
/// that it wrote into as well.
#[test]
fn a_file_that_was_only_renamed_in_a_larger_batch_is_not_asked_about() {
    let mut mixed = Mixed::open("replaced-mixed-renamed");
    for new in [SORTED, LRC, TXT] {
        let id = mixed.apply();
        let path = mixed.path(new);
        let file = mixed.files.iter().find(|file| file.new == path).unwrap();
        let old = file.old.clone();
        std::fs::remove_file(&path).unwrap();
        put(&old, b"the only copy of something else");
        set_modified(&old, long_ago());
        let done = undo(&mut mixed.library.app, id, STRICT, new);
        let mut expected = mixed.undone.clone();
        expected.insert(
            key(old.strip_prefix(&mixed.library.dir).unwrap()),
            Entry::File(b"the only copy of something else".to_vec()),
        );
        assert_tree(&mixed.library.tree(), &expected, new);
        assert_eq!(modified(&old), long_ago(), "{new}");
        assert_eq!(done["kept"], json!([]), "{new}");
    }
}

/// The criteria are about a file at the old name. One that is where the batch
/// left it is compared as today: an edit of another field does not matter.
#[test]
fn a_file_at_its_new_name_is_undone_as_today() {
    each_case("replaced-not", |case, context, _| {
        edit_outside(&case.new, TagField::Album, "A later album");
        set_modified(&case.new, long_ago());
        let done = undo(&mut case.library.app, case.id, STRICT, context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert!(!case.new.exists() && !case.mate[1].exists());
        assert_eq!(artist(&case.old).as_deref(), Some(V1_ARTIST));
        let album = field(&case.old, &TagField::Album);
        assert_eq!(album.as_deref(), Some("A later album"), "{context}");
        assert!(ends_with_v1(&std::fs::read(&case.old).unwrap()));
        assert_eq!(TagEngine::read_covers(&case.old).unwrap(), []);
    });
}

// ---------------------------------------------------------------------------
// 8. A batch from the history of an older version
// ---------------------------------------------------------------------------

/// Fields and images are compared as today: equal ones are undone.
#[test]
fn an_older_batch_compares_fields_and_images() {
    for (n, writes) in [&[Artist][..], &[Cover]].into_iter().enumerate() {
        let context = format!("{writes:?}");
        let mut case = Case::open(&format!("replaced-older-fields-{n}"), writes);
        case.with_the_journal_of_an_older_version();
        case.replace(&case.with_other_values());
        case.asks(STRICT, &context);

        std::fs::write(&case.old, case.equal_by_chance()).unwrap();
        let done = undo(&mut case.library.app, case.id, STRICT, &context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(TagEngine::read_covers(&case.old).unwrap(), []);
        if writes.contains(&Artist) {
            assert_eq!(artist(&case.old).as_deref(), Some(V1_ARTIST));
        }
        let bytes = std::fs::read(&case.old).unwrap();
        assert_tree(&case.library.tree(), &case.undone_but(&bytes), &context);
    }
}

/// Nothing says if the file is that of the batch, so the undo asks also when it
/// is.
#[test]
fn an_older_batch_asks_about_tag_blocks() {
    for (n, writes) in [&[RemoveV1][..], &[Convert], &[RemoveV1, Artist, Cover]]
        .into_iter()
        .enumerate()
    {
        let context = format!("{writes:?}");
        let mut case = Case::open(&format!("replaced-older-blocks-{n}"), writes);
        case.with_the_journal_of_an_older_version();
        let left = std::fs::read(&case.new).unwrap();
        case.replace(&case.equal_by_chance());
        case.asks(STRICT, &context);
        std::fs::write(&case.old, case.with_other_values()).unwrap();
        case.asks(STRICT, &context);

        std::fs::write(&case.old, left).unwrap();
        case.asks(STRICT, &format!("{context}, the file of the batch"));
        case.is_undone_in_full(OVERWRITE, &context);
    }
}

#[test]
fn an_older_batch_can_leave_the_file_with_its_tag_blocks() {
    for (n, writes) in [&[RemoveV1][..], &[Convert]].into_iter().enumerate() {
        let context = format!("{writes:?}");
        let mut case = Case::open(&format!("replaced-older-keep-{n}"), writes);
        case.with_the_journal_of_an_older_version();
        let bytes = case.equal_by_chance();
        case.replace(&bytes);
        let done = undo(&mut case.library.app, case.id, KEEP, &context);
        assert_tree(&case.library.tree(), &case.undone_but(&bytes), &context);
        assert_eq!(kept(&done), case.kept(), "{context}");
        assert_eq!(case.library.app.redo_count(), 0, "{context}");
    }
}

#[test]
fn an_older_batch_does_not_ask_about_tag_blocks_that_read_as_before() {
    for (n, writes) in [&[RemoveV1][..], &[Convert]].into_iter().enumerate() {
        let context = format!("{writes:?}");
        let mut case = Case::open(&format!("replaced-older-before-{n}"), writes);
        case.with_the_journal_of_an_older_version();
        case.replace(&case.as_before());
        case.undoes_the_rest_only(STRICT, &context);
    }
}

/// With every file where the batch left it there is nothing to ask.
#[test]
fn an_older_batch_with_every_file_in_its_place_is_undone() {
    for (n, writes) in EACH.into_iter().enumerate() {
        let context = format!("{writes:?}");
        let mut case = Case::open(&format!("replaced-older-whole-{n}"), writes);
        case.with_the_journal_of_an_older_version();
        case.is_undone_in_full(STRICT, &context);
    }
}

// ---------------------------------------------------------------------------
// With a missing file (#1078)
// ---------------------------------------------------------------------------

/// Another file of the batch is missing. The two questions come one after the
/// other, and the replaced file is not one of the missing ones.
#[test]
fn a_missing_file_and_a_replaced_one_are_two_questions() {
    each_case("replaced-missing", |case, context, _| {
        let bytes = case.equal_by_chance();
        case.replace(&bytes);
        let gone = case.mate[1].clone();
        std::fs::remove_file(&gone).unwrap();
        let before = case.library.tree();
        for mode in [UndoMode::Strict, UndoMode::KeepChanged] {
            let app = &mut case.library.app;
            let refused = run(app, case.id, options(mode, false)).unwrap_err();
            assert_names_missing(&refused, &gone);
            assert_tree(&case.library.tree(), &before, context);
        }
        case.asks(options(UndoMode::Strict, true), context);
        let both = options(UndoMode::KeepChanged, true);
        let done = undo(&mut case.library.app, case.id, both, context);
        let mut expected = case.undone_but(&bytes);
        expected
            .remove(&key(&Path::new("Locked").join("mate.flac")))
            .unwrap();
        assert_tree(&case.library.tree(), &expected, context);
        assert_eq!(sorted_list(&done, "missing"), keys(&[&gone]));
        assert_eq!(kept(&done), case.kept(), "{context}");
        assert_eq!(history(&case.library.app), [0i64; 0], "{context}");
    });
}
