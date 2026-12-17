//! #1034: a batch journaled before the lyrics became one portable field is
//! undone and then redone. Its `LYRICS` on an MP3 was a `TXXX:LYRICS`; the
//! redo writes it there again, not into a `USLT` frame.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use lyrics_fixture::*;
use tagrex_commands::{App, SettingsDto};
use tagrex_core::journal::{AppliedBatch, BatchId, SqliteJournal, UndoJournal, VecJournal};
use tagrex_core::model::TagField;
use tagrex_core::plan::{ChangePlan, Executor, FieldChange, FileChange};

#[test]
fn a_redo_of_an_older_batch_writes_the_txxx_it_wrote() {
    let dir = mka_fixture::temp_path("lyrics-old-redo", "txxx");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("track.mp3");
    let frames = [id3_frame(4, b"TIT2", &text_utf16("Title"))];
    std::fs::write(&path, id3_file(Kind::Mp3, &id3_tag(4, &frames))).unwrap();

    // The batch as an older version recorded it: `TXXX:LYRICS` added, under
    // the name `LYRICS`.
    let plan = ChangePlan {
        description: "Edit".to_string(),
        changes: vec![FileChange {
            path: path.clone(),
            tag_changes: vec![FieldChange {
                field: TagField::Custom("TXXX:LYRICS".to_string()),
                old: None,
                new: Some("Added text".to_string()),
            }],
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    };
    let applied =
        Executor::apply(&plan, &mut VecJournal::new(), std::slice::from_ref(&dir)).unwrap();
    let lyrics = TagField::Custom("LYRICS".to_string());
    let mut old = AppliedBatch {
        id: BatchId(0),
        lyrics_frames: Vec::new(),
        portable_lyrics: false,
        ..applied
    };
    for change in &mut old.plan.changes {
        for field_change in &mut change.tag_changes {
            field_change.field = lyrics.clone();
        }
    }
    for value in &mut old.applied_values {
        value.field = lyrics.clone();
    }
    let db = dir.join("journal.sqlite");
    let id = SqliteJournal::open(&db).unwrap().record(&old).unwrap();

    let mut app = App::open(dir.clone(), &db).unwrap();
    app.apply_settings(&SettingsDto::default());
    app.undo(id.0).unwrap();
    assert!(txxx_frames(&std::fs::read(&path).unwrap()).is_empty());
    app.redo_with(&mut |_| {}).unwrap().expect("a redo");
    let file = std::fs::read(&path).unwrap();
    assert_eq!(
        txxx_frames(&file),
        vec![("LYRICS".to_string(), "Added text".to_string())]
    );
    assert!(uslt_frames(&file, as_latin1).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
