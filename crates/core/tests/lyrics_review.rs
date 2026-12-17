//! #1034, the cases the review found beside the acceptance tests:
//!
//! - a `TXXX:LYRICS` or freeform `LYRICS` beside the standard lyrics is the
//!   legacy spelling: the standard item stays the field, and an unrelated
//!   write keeps it;
//! - undo puts the lyrics back when the file's `USLT` states a language the
//!   writer refuses (#952), and in the description the code page reads;
//! - the frame undo puts back is written in the file's own revision;
//! - a batch journaled before #1034, which names the lyrics `USLT`, `©lyr` or
//!   `Lyrics`, undoes.

mod lyrics_fixture;
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use lyrics_fixture::*;
use tagrex_core::journal::{AppliedBatch, BatchId, SqliteJournal, UndoJournal, VecJournal};
use tagrex_core::model::{
    set_legacy_code_page, set_write_id3v23, Id3v2Revision, TagEngine, TagField,
};
use tagrex_core::plan::{ChangePlan, Executor, FieldChange, FileChange};

static TURN: Mutex<()> = Mutex::new(());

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

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tagrex-lyrics-review-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, kind: Kind, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(format!("track.{}", kind.extension()));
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

fn lyrics() -> TagField {
    TagField::Custom("LYRICS".to_string())
}

fn shown(path: &Path) -> Option<String> {
    TagEngine::read(path).unwrap().tags.get(&lyrics()).cloned()
}

fn retitle(path: &Path) {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(TagField::Title, "A new title".to_string());
    TagEngine::write(&file).unwrap();
}

fn uslt(path: &Path) -> Vec<Uslt> {
    uslt_frames(&std::fs::read(path).unwrap(), as_latin1)
}

fn change(path: &Path, field: TagField, old: Option<&str>, new: Option<&str>) -> FileChange {
    FileChange {
        path: path.to_path_buf(),
        tag_changes: vec![FieldChange {
            field,
            old: old.map(str::to_string),
            new: new.map(str::to_string),
        }],
        ..FileChange::default()
    }
}

fn apply(
    path: &Path,
    dir: &TempDir,
    journal: &mut dyn UndoJournal,
    old: Option<&str>,
    new: Option<&str>,
) -> BatchId {
    let plan = ChangePlan {
        description: "Edit".to_string(),
        changes: vec![change(path, lyrics(), old, new)],
        ..ChangePlan::default()
    };
    Executor::apply(&plan, journal, &dir.roots())
        .unwrap_or_else(|err| panic!("the write failed: {err:?}"))
        .id
}

#[test]
fn a_txxx_lyrics_beside_the_uslt_frame_does_not_take_its_place() {
    let _turn = Preferences::take();
    for kind in ID3V2_KINDS {
        for name in ["LYRICS", "Lyrics"] {
            let dir = TempDir::new("txxx");
            let frames = [
                id3_frame(4, b"TIT2", &text_utf16("Title")),
                id3_frame(4, b"USLT", &uslt_utf8(b"eng", "", "Real lyrics\nline two")),
                id3_frame(4, b"TXXX", &txxx_utf16(name, "Other text")),
            ];
            let path = dir.file(kind, &id3_file(kind, &id3_tag(4, &frames)));
            assert_eq!(
                shown(&path).as_deref(),
                Some("Real lyrics\nline two"),
                "{kind:?} {name}"
            );
            // The other text is a field of its own, under the frame's name.
            let own = TagField::Custom(format!("TXXX:{name}"));
            assert_eq!(
                TagEngine::read(&path)
                    .unwrap()
                    .tags
                    .get(&own)
                    .map(String::as_str),
                Some("Other text"),
                "{kind:?} {name}"
            );
            let file = std::fs::read(&path).unwrap();
            let (uslt_before, txxx_before) =
                (frame_bodies(&file, "USLT"), frame_bodies(&file, "TXXX"));
            retitle(&path);
            let file = std::fs::read(&path).unwrap();
            assert_eq!(
                frame_bodies(&file, "USLT"),
                uslt_before,
                "{kind:?} {name}: the USLT frame changed"
            );
            assert_eq!(
                frame_bodies(&file, "TXXX"),
                txxx_before,
                "{kind:?} {name}: the TXXX frame changed"
            );
            // An edit of that field lands in its own frame.
            let mut read = TagEngine::read(&path).unwrap();
            read.tags.insert(own.clone(), "Edited text".to_string());
            TagEngine::write(&read).unwrap();
            assert_eq!(
                txxx_frames(&std::fs::read(&path).unwrap()),
                vec![(name.to_string(), "Edited text".to_string())],
                "{kind:?} {name}"
            );
            assert_eq!(shown(&path).as_deref(), Some("Real lyrics\nline two"));
        }
    }
}

#[test]
fn a_freeform_lyrics_atom_beside_the_lyr_atom_does_not_take_its_place() {
    let _turn = Preferences::take();
    let dir = TempDir::new("freeform");
    let atoms = [
        ilst_text_atom(b"\xa9nam", "Title"),
        ilst_text_atom(b"\xa9lyr", "Real lyrics"),
        freeform_atom("com.apple.iTunes", "LYRICS", "Other text"),
    ]
    .concat();
    let path = dir.file(Kind::M4a, &m4a_with(&atoms));
    let own = TagField::Custom("----:LYRICS".to_string());
    assert_eq!(shown(&path).as_deref(), Some("Real lyrics"));
    assert_eq!(
        TagEngine::read(&path)
            .unwrap()
            .tags
            .get(&own)
            .map(String::as_str),
        Some("Other text")
    );
    let freeform = |path: &Path| -> Vec<IlstAtom> {
        ilst_atoms(&std::fs::read(path).unwrap())
            .into_iter()
            .filter(|atom| atom.name.contains("LYRICS"))
            .collect()
    };
    let before = freeform(&path);
    assert_eq!(before.len(), 1, "{before:?}");
    retitle(&path);
    assert_eq!(shown(&path).as_deref(), Some("Real lyrics"));
    assert_eq!(
        standard_lyrics(Kind::M4a, &std::fs::read(&path).unwrap()),
        vec!["Real lyrics".to_string()]
    );
    assert_eq!(freeform(&path), before, "the freeform atom changed");
    let mut read = TagEngine::read(&path).unwrap();
    read.tags.insert(own.clone(), "Edited text".to_string());
    TagEngine::write(&read).unwrap();
    assert_eq!(
        TagEngine::read(&path)
            .unwrap()
            .tags
            .get(&own)
            .map(String::as_str),
        Some("Edited text")
    );
    assert_eq!(shown(&path).as_deref(), Some("Real lyrics"));
}

/// A batch journaled before #1034 that edited `LYRICS` on an MP3 edited a
/// `TXXX:LYRICS`: its undo, also over a later change, puts the `TXXX` back and
/// leaves the `USLT` lyrics as they are.
#[test]
fn an_older_batch_that_edited_a_txxx_lyrics_undoes_into_the_txxx() {
    let _turn = Preferences::take();
    let dir = TempDir::new("old-txxx");
    let seed = |text: &str| {
        id3_file(
            Kind::Mp3,
            &id3_tag(
                4,
                &[
                    id3_frame(4, b"TIT2", &text_utf16("Title")),
                    id3_frame(4, b"USLT", &uslt_utf8(b"eng", "", "Real lyrics")),
                    id3_frame(4, b"TXXX", &txxx_utf16("LYRICS", text)),
                ],
            ),
        )
    };
    let path = dir.file(Kind::Mp3, &seed("Old text"));
    let own = TagField::Custom("TXXX:LYRICS".to_string());
    let applied = {
        let plan = ChangePlan {
            description: "Edit".to_string(),
            changes: vec![change(
                &path,
                own.clone(),
                Some("Old text"),
                Some("New text"),
            )],
            ..ChangePlan::default()
        };
        Executor::apply(&plan, &mut VecJournal::new(), &dir.roots()).unwrap()
    };
    // As the older version journaled it: under the name `LYRICS`.
    let mut old = AppliedBatch {
        id: BatchId(0),
        lyrics_frames: Vec::new(),
        portable_lyrics: false,
        ..applied
    };
    for change in &mut old.plan.changes {
        for field_change in &mut change.tag_changes {
            field_change.field = lyrics();
        }
    }
    for value in &mut old.applied_values {
        value.field = lyrics();
    }
    let db = dir.0.join("journal.sqlite");
    let id = SqliteJournal::open(&db).unwrap().record(&old).unwrap();
    let mut journal = SqliteJournal::open(&db).unwrap();
    Executor::undo_with_mode(
        &mut journal,
        id,
        &dir.roots(),
        tagrex_core::plan::UndoMode::Overwrite,
        &mut |_| {},
    )
    .unwrap();
    let file = std::fs::read(&path).unwrap();
    assert_eq!(
        txxx_frames(&file),
        vec![("LYRICS".to_string(), "Old text".to_string())]
    );
    let frames = uslt_frames(&file, as_latin1);
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0].text, "Real lyrics");
}

/// An older batch on an MKA whose lyrics tag is spelled `lyrics` undoes: the
/// field reads as `LYRICS` now.
#[test]
fn an_older_batch_on_an_mka_with_a_lowercase_lyrics_tag_undoes() {
    let _turn = Preferences::take();
    let dir = TempDir::new("old-mka");
    let bytes = file_with_lyrics(Kind::Mka, Some("Old lyrics"), &[]);
    let path = dir.file(Kind::Mka, &bytes);
    let applied = {
        let plan = ChangePlan {
            description: "Edit".to_string(),
            changes: vec![change(
                &path,
                lyrics(),
                Some("Old lyrics"),
                Some("New lyrics"),
            )],
            ..ChangePlan::default()
        };
        Executor::apply(&plan, &mut VecJournal::new(), &dir.roots()).unwrap()
    };
    let lower = TagField::Custom("lyrics".to_string());
    let mut old = AppliedBatch {
        id: BatchId(0),
        lyrics_frames: Vec::new(),
        portable_lyrics: false,
        ..applied
    };
    for change in &mut old.plan.changes {
        for field_change in &mut change.tag_changes {
            field_change.field = lower.clone();
        }
    }
    for value in &mut old.applied_values {
        value.field = lower.clone();
    }
    let mut journal = VecJournal::new();
    let id = journal.record(&old).unwrap();
    Executor::undo(&mut journal, id, &dir.roots())
        .unwrap_or_else(|err| panic!("the undo failed: {err:?}"));
    assert_eq!(shown(&path).as_deref(), Some("Old lyrics"));
}

/// A `USLT` frame that states its language as three zero bytes: undo of an
/// edit and of a clear succeeds and gives the text back, under `XXX`, the
/// language every write states it as.
#[test]
fn undo_puts_back_lyrics_whose_language_the_writer_refuses() {
    let _turn = Preferences::take();
    for (old, new) in [(Some("New lyrics"), "change"), (None, "clear")] {
        let dir = TempDir::new(new);
        let frames = [
            id3_frame(3, b"TIT2", &text_utf16("Title")),
            id3_frame(
                3,
                b"USLT",
                &uslt_utf16(&[0, 0, 0], "Verse", "Old lyrics\nline two"),
            ),
        ];
        let path = dir.file(Kind::Mp3, &id3_file(Kind::Mp3, &id3_tag(3, &frames)));
        let mut journal = VecJournal::new();
        let id = apply(&path, &dir, &mut journal, Some("Old lyrics\nline two"), old);
        Executor::undo(&mut journal, id, &dir.roots())
            .unwrap_or_else(|err| panic!("{new}: the undo failed: {err:?}"));
        assert_eq!(
            shown(&path).as_deref(),
            Some("Old lyrics\nline two"),
            "{new}"
        );
        let frames = uslt(&path);
        assert_eq!(frames.len(), 1, "{new}: {frames:?}");
        assert_eq!(frames[0].description, "Verse", "{new}");
    }
}

/// A Latin-1 `USLT` description in cp1251 bytes comes back after the undo of a
/// clear as the code page reads it.
#[test]
fn undo_of_a_clear_gives_the_description_back_as_the_code_page_reads_it() {
    let _turn = Preferences::take();
    set_legacy_code_page("windows-1251");
    let dir = TempDir::new("cp1251");
    let mut body = vec![0u8];
    body.extend_from_slice(b"rus");
    body.extend_from_slice(&cp1251("Куплет"));
    body.push(0);
    body.extend_from_slice(&cp1251("Старый текст"));
    let frames = [
        id3_frame(3, b"TIT2", &text_utf16("Title")),
        id3_frame(3, b"USLT", &body),
    ];
    let path = dir.file(Kind::Mp3, &id3_file(Kind::Mp3, &id3_tag(3, &frames)));
    let mut journal = VecJournal::new();
    let id = apply(&path, &dir, &mut journal, Some("Старый текст"), None);
    Executor::undo(&mut journal, id, &dir.roots()).unwrap();
    assert_eq!(shown(&path).as_deref(), Some("Старый текст"));
    let frames = uslt(&path);
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0].language, "rus");
    assert_eq!(frames[0].description, "Куплет");
}

/// The frame undo puts back goes into an ID3v2.3 tag as 2.3.
#[test]
fn the_frame_undo_puts_back_keeps_the_files_revision() {
    let _turn = Preferences::take();
    let dir = TempDir::new("revision");
    let frames = [id3_frame(3, b"TIT2", &text_utf16("Title"))];
    let path = dir.file(Kind::Mp3, &id3_file(Kind::Mp3, &id3_tag(3, &frames)));
    assert!(TagEngine::put_lyrics_frame(&path, *b"deu", "Strophe", "Text").unwrap());
    assert_eq!(
        TagEngine::id3v2_revision(&path).unwrap(),
        Some(Id3v2Revision::V3)
    );
    assert_eq!(shown(&path).as_deref(), Some("Text"));
    // The frame is there now, so nothing is written again.
    assert!(!TagEngine::put_lyrics_frame(&path, *b"deu", "Strophe", "Text").unwrap());
}

/// A batch as a version before #1034 journaled it: the lyrics under the
/// format's own name, and no `USLT` frame. Its undo in strict mode finds the
/// field as the batch left it and gives the old text back.
#[test]
fn a_batch_journaled_under_the_old_lyrics_names_undoes() {
    let _turn = Preferences::take();
    let cases: [(Kind, &str, Vec<u8>); 3] = [
        (
            Kind::Mp3,
            "USLT",
            id3_file(
                Kind::Mp3,
                &id3_tag(
                    4,
                    &[
                        id3_frame(4, b"TIT2", &text_utf16("Title")),
                        id3_frame(4, b"USLT", &uslt_utf8(b"eng", "Verse", "Old lyrics")),
                    ],
                ),
            ),
        ),
        (
            Kind::M4a,
            "\u{a9}lyr",
            file_with_lyrics(Kind::M4a, Some("Old lyrics"), &[]),
        ),
        (
            Kind::WavPack,
            "Lyrics",
            file_with_lyrics(Kind::WavPack, Some("Old lyrics"), &[]),
        ),
    ];
    for (kind, name, bytes) in cases {
        for sqlite in [false, true] {
            let at = format!("{kind:?} {name}, sqlite {sqlite}");
            let dir = TempDir::new("old-batch");
            let path = dir.file(kind, &bytes);
            let applied = {
                let plan = ChangePlan {
                    description: "Edit".to_string(),
                    changes: vec![change(
                        &path,
                        lyrics(),
                        Some("Old lyrics"),
                        Some("New lyrics"),
                    )],
                    ..ChangePlan::default()
                };
                Executor::apply(&plan, &mut VecJournal::new(), &dir.roots())
                    .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"))
            };
            let old_name = TagField::Custom(name.to_string());
            let mut old = AppliedBatch {
                id: BatchId(0),
                lyrics_frames: Vec::new(),
                portable_lyrics: false,
                interrupted: true,
                ..applied
            };
            for change in &mut old.plan.changes {
                for field_change in &mut change.tag_changes {
                    field_change.field = old_name.clone();
                }
            }
            for value in &mut old.applied_values {
                value.field = old_name.clone();
            }
            let undo = |journal: &mut dyn UndoJournal| {
                let id = journal.record(&old).unwrap();
                let finished = AppliedBatch {
                    id,
                    interrupted: false,
                    ..old.clone()
                };
                journal.finish(id, &finished).unwrap();
                id
            };
            if sqlite {
                let db = dir.0.join("journal.sqlite");
                let id = undo(&mut SqliteJournal::open(&db).unwrap());
                let mut journal = SqliteJournal::open(&db).unwrap();
                Executor::undo(&mut journal, id, &dir.roots())
                    .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            } else {
                let mut journal = VecJournal::new();
                let id = undo(&mut journal);
                Executor::undo(&mut journal, id, &dir.roots())
                    .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            }
            assert_eq!(shown(&path).as_deref(), Some("Old lyrics"), "{at}");
            std::fs::write(&path, &bytes).unwrap();
        }
    }
}
