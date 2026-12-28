//! #1078: an undo of a batch with a missing file is refused, changes nothing
//! and names the file at the path where the batch left it. The numbers in the
//! comments are the acceptance criteria of the issue. The undo of the other
//! files is in `undo_without_missing.rs`.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::App;
use tagrex_core::model::TagField;
use tagrex_core::plan::UndoMode;
use undo_harness::*;

fn undo(app: &mut App, id: i64) -> Value {
    serde_json::to_value(app.undo(id).unwrap()).unwrap()
}

fn undo_fails(app: &mut App, id: i64) -> Value {
    answer(app.undo(id).unwrap_err())
}

/// The undo is refused, the answer names `path`, and nothing changed.
#[track_caller]
fn assert_refused(library: &mut Library, id: i64, path: &Path) {
    let before = library.tree();
    let batches = history(&library.app);
    let refused = undo_fails(&mut library.app, id);
    assert_names_missing(&refused, path);
    assert_tree(&library.tree(), &before, "a refused undo");
    assert_eq!(history(&library.app), batches);
}

// ---------------------------------------------------------------------------
// 1 and 2. Refused, and in full when the file is back
// ---------------------------------------------------------------------------

/// Each file of a batch of every kind, the files next to a track too. The
/// folders are compared as well: the batch removed the empty `Inbox`, and a
/// refused undo does not bring it back.
#[test]
fn an_undo_without_one_of_its_files_changes_nothing() {
    let mut mixed = Mixed::open("missing-each");
    for name in [TAGGED, BOTH, SORTED, TRACK, LRC, TXT, COVER] {
        let id = mixed.apply();
        let path = mixed.path(name);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_refused(&mut mixed.library, id, &path);
        // And again: the first refusal left nothing behind.
        assert_refused(&mut mixed.library, id, &path);

        std::fs::write(&path, bytes).unwrap();
        let answer = undo(&mut mixed.library.app, id);
        assert_tree(&mixed.library.tree(), &mixed.undone, name);
        assert_eq!(answer["missing"], json!([]), "{answer}");
        assert_eq!(renamed_tracks(&answer), mixed.track_renames(&[]));
        assert_eq!(mixed.library.app.redo_count(), 1, "the undo was complete");
        assert!(!history(&mixed.library.app).contains(&id));
    }
}

/// "The first missing file" is the first one in the batch.
#[test]
fn the_first_of_several_missing_files_is_named() {
    let mut mixed = Mixed::open("missing-first");
    let id = mixed.apply();
    // From the last one to the first one of the batch.
    for name in [COVER, TRACK, SORTED, BOTH, TAGGED] {
        let path = mixed.path(name);
        std::fs::remove_file(&path).unwrap();
        assert_refused(&mut mixed.library, id, &path);
    }
}

/// Only the undo that was told to leaves a missing file out.
#[test]
fn no_mode_leaves_a_missing_file_out() {
    let mut mixed = Mixed::open("missing-modes");
    let id = mixed.apply();
    let path = mixed.path(BOTH);
    std::fs::remove_file(&path).unwrap();
    let before = mixed.library.tree();
    for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
        let app = &mut mixed.library.app;
        let refused = app.undo_with_mode(id, mode, &mut |_| {}).unwrap_err();
        assert_names_missing(&answer(refused), &path);
        assert_tree(&mixed.library.tree(), &before, "refused");
    }
    let refused = mixed.library.app.undo_with(id, &mut |_| {}).unwrap_err();
    assert_names_missing(&answer(refused), &path);
    assert_tree(&mixed.library.tree(), &before, "refused");
    assert_eq!(history(&mixed.library.app)[0], id);
}

/// The whole folder of the file is gone, or another program renamed it.
#[test]
fn a_file_whose_folder_is_gone_is_missing() {
    let mut mixed = Mixed::open("missing-folder");
    for name in [TAGGED, SORTED] {
        let id = mixed.apply();
        let path = mixed.path(name);
        let elsewhere = mixed.path("Moved away");
        std::fs::rename(path.parent().unwrap(), &elsewhere).unwrap();
        assert_refused(&mut mixed.library, id, &path);
        std::fs::rename(&elsewhere, path.parent().unwrap()).unwrap();
        undo(&mut mixed.library.app, id);
        assert_tree(&mixed.library.tree(), &mixed.undone, name);

        let id = mixed.apply();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        assert_refused(&mut mixed.library, id, &path);
    }
}

/// Another program gave the file a third name: that file stays as it is.
#[test]
fn a_file_with_a_third_name_is_missing() {
    let mut mixed = Mixed::open("missing-third-name");
    for name in [TAGGED, BOTH, TRACK] {
        let id = mixed.apply();
        let path = mixed.path(name);
        let third = path.with_file_name("Björk — третий.flac");
        std::fs::rename(&path, &third).unwrap();
        assert_refused(&mut mixed.library, id, &path);
        std::fs::rename(&third, &path).unwrap();
        undo(&mut mixed.library.app, id);
        assert_tree(&mixed.library.tree(), &mixed.undone, name);
    }
}

/// The batch moved the file out of the library, and it is gone there.
#[test]
fn a_file_missing_outside_the_library_is_named_there() {
    let mut library = Library::open("missing-outside");
    let old = library.song("one.flac", None);
    let outside = library.base.join("outside");
    std::fs::create_dir(&outside).unwrap();
    let one = std::slice::from_ref(&old);
    let plan = library
        .app
        .preview_move("New/%title%", one, Some(&outside), false, false)
        .unwrap();
    let new = outside.join("New").join("Seed Title.flac");
    let id = library.apply(&plan).id;
    library.restart();
    let bytes = std::fs::read(&new).unwrap();
    std::fs::remove_file(&new).unwrap();
    let before = tree(&outside);
    assert_refused(&mut library, id, &new);
    assert_eq!(tree(&outside), before);
    std::fs::write(&new, &bytes).unwrap();
    undo(&mut library.app, id);
    assert_eq!(std::fs::read(&old).unwrap(), bytes);
}

/// An undo that stopped part-way, and then a file is deleted.
#[test]
fn a_file_missing_after_an_undo_that_stopped_is_named() {
    let mut library = Library::open("missing-later");
    let files = ["a.flac", "b.flac"].map(|name| {
        let old = library.song(name, None);
        let new = old.with_file_name(format!("new {name}"));
        (old, new)
    });
    let plan = renames_with_artist(&library.app, &files, "Batch");
    let id = library.apply(&plan).id;
    // As an undo leaves it that got as far as the first name (#604).
    std::fs::rename(&files[0].1, &files[0].0).unwrap();
    let bytes = std::fs::read(&files[1].1).unwrap();
    std::fs::remove_file(&files[1].1).unwrap();
    assert_refused(&mut library, id, &files[1].1);
    // The first one goes too, from its old place: the batch left it at the new.
    let first = std::fs::read(&files[0].0).unwrap();
    std::fs::remove_file(&files[0].0).unwrap();
    assert_refused(&mut library, id, &files[0].1);

    std::fs::write(&files[0].0, first).unwrap();
    std::fs::write(&files[1].1, bytes).unwrap();
    undo(&mut library.app, id);
    for (old, new) in &files {
        assert!(!new.exists());
        assert_eq!(field(old, &TagField::Artist), None);
    }
}

// ---------------------------------------------------------------------------
// 8 and 9. What is not missing
// ---------------------------------------------------------------------------

/// A copy that is gone, the file next to it, or both.
#[test]
fn a_copy_that_is_gone_does_not_stop_the_undo() {
    let mut mixed = Mixed::open("missing-copy");
    for gone in [&[COPY][..], &[COPY_LRC], &[COPY, COPY_LRC]] {
        let id = mixed.apply();
        for name in gone {
            std::fs::remove_file(mixed.path(name)).unwrap();
        }
        let answer = undo(&mut mixed.library.app, id);
        assert_tree(&mixed.library.tree(), &mixed.undone, &gone.join(" "));
        let missing = answer.get("missing").unwrap_or(&Value::Null);
        assert!(missing.is_null() || *missing == json!([]), "{answer}");
    }
    let id = mixed.apply();
    std::fs::remove_dir_all(mixed.path("Copies")).unwrap();
    undo(&mut mixed.library.app, id);
    assert_tree(&mixed.library.tree(), &mixed.undone, "the folder");
}

/// The person gave the files their old names by hand, some or all of them.
#[test]
fn a_file_that_is_back_at_its_old_path_does_not_stop_the_undo() {
    let mut mixed = Mixed::open("missing-back");
    for back in [&[BOTH][..], &[SORTED], &[LRC], &[TRACK, TXT], &[TRACK]] {
        let id = mixed.apply();
        for name in back {
            let path = mixed.path(name);
            let file = mixed.files.iter().find(|file| file.new == path).unwrap();
            std::fs::create_dir_all(file.old.parent().unwrap()).unwrap();
            std::fs::rename(&path, &file.old).unwrap();
        }
        let answer = undo(&mut mixed.library.app, id);
        assert_tree(&mixed.library.tree(), &mixed.undone, &back.join(" "));
        assert_eq!(renamed_tracks(&answer), mixed.track_renames(back));
    }
}

// ---------------------------------------------------------------------------
// 10. The open folder
// ---------------------------------------------------------------------------

fn folder_rename(library: &mut Library) -> (PathBuf, i64) {
    library.song("01.flac", None);
    library.song("02.mp3", None);
    let plan = library.app.preview_folder_rename("%title%", &[]).unwrap();
    let id = library.apply(&plan).id;
    (library.base.join("Seed Title"), id)
}

#[test]
fn a_renamed_folder_that_is_gone_is_refused_as_before() {
    let mut library = Library::open("missing-open-folder");
    let (new, id) = folder_rename(&mut library);
    let elsewhere = library.base.join("Elsewhere");
    std::fs::rename(&new, &elsewhere).unwrap();
    let before = tree(&library.base);
    let refused = undo_fails(&mut library.app, id);
    assert_ne!(code(&refused), "error.plan.fileMissing");
    assert_eq!(differing(&before, &tree(&library.base)), [""; 0]);
    std::fs::rename(&elsewhere, &new).unwrap();
    undo(&mut library.app, id);
    assert!(library.dir.join("01.flac").is_file() && !new.exists());
}

/// The step renames the folder and nothing in it.
#[test]
fn a_renamed_folder_without_one_of_its_files_goes_back() {
    let mut library = Library::open("missing-in-open-folder");
    let (new, id) = folder_rename(&mut library);
    std::fs::remove_file(new.join("01.flac")).unwrap();
    undo(&mut library.app, id);
    assert!(!new.exists() && library.dir.join("02.mp3").is_file());
    assert!(!library.dir.join("01.flac").exists());
}

// ---------------------------------------------------------------------------
// 11. A file that is there and cannot be read
// ---------------------------------------------------------------------------

/// A folder that nobody may enter: its files are there, "does it exist" says no.
#[cfg(unix)]
#[test]
fn a_file_in_a_folder_without_permission_is_not_missing() {
    let mut mixed = Mixed::open("missing-permission");
    for name in [TAGGED, SORTED] {
        let id = mixed.apply();
        let path = mixed.path(name);
        let folder = path.parent().unwrap();
        let Some(shut) = Shut::new(folder, 0o000) else {
            return;
        };
        let refused = undo_fails(&mut mixed.library.app, id);
        drop(shut);
        let cause = std::io::Error::from_raw_os_error(13);
        assert_eq!(code(&refused), "error.io", "{refused}");
        assert_eq!(refused["text"], format!("I/O error: {cause}"));
        // The refusal of today brings the empty `Inbox` back; that stays open.
        assert_tree_but(&mixed.library.tree(), &mixed.applied, "Inbox", name);
        assert_eq!(history(&mixed.library.app)[0], id);
        undo(&mut mixed.library.app, id);
        assert_tree(&mixed.library.tree(), &mixed.undone, name);
    }
}

#[test]
fn a_damaged_file_is_not_missing() {
    let mut library = Library::open("missing-damaged");
    let files = ["a.flac", "b.mp3"].map(|name| {
        let old = library.song(name, None);
        let new = old.with_file_name(format!("new {name}"));
        (old, new)
    });
    let plan = renames_with_artist(&library.app, &files, "Batch");
    let id = library.apply(&plan).id;
    let path = &files[0].1;
    let bytes = std::fs::read(path).unwrap();
    for damaged in [&b"not audio"[..], b""] {
        std::fs::write(path, damaged).unwrap();
        let before = library.tree();
        let refused = undo_fails(&mut library.app, id);
        assert_ne!(code(&refused), "error.plan.fileMissing");
        assert_tree(&library.tree(), &before, "refused");
        assert_eq!(history(&library.app), [id]);
    }
    std::fs::write(path, bytes).unwrap();
    undo(&mut library.app, id);
    assert_eq!(field(&files[0].0, &TagField::Artist), None);
}
