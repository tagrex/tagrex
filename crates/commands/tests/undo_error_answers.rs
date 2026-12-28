//! #1076 and #1078: what the interface gets from an undo that failed, for the
//! cases that the review found.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::PathBuf;

use lyrics_harness::*;
use serde_json::Value;
use tagrex_commands::App;
use tagrex_core::plan::UndoOptions;
use undo_harness::*;

const OTHERS: UndoOptions = UndoOptions {
    mode: tagrex_core::plan::UndoMode::Strict,
    skip_missing: true,
};

fn undo_fails(app: &mut App, id: i64) -> Value {
    answer(app.undo(id).unwrap_err())
}

/// A set of dropped files lists the names that it was opened with. After an undo
/// that stopped part-way the table reads `touched` instead, which finds each file
/// under the name that it has now.
#[cfg(unix)]
#[test]
fn a_stop_in_a_set_of_files_names_every_path_to_read_again() {
    let library = Library::open("error-file-set");
    let files: Vec<(PathBuf, PathBuf)> = ["A/a.flac", "B/b.flac"]
        .into_iter()
        .map(|name| library.song(name, None))
        .map(|old| (old.clone(), old.with_extension("new.flac")))
        .collect();
    let old: Vec<PathBuf> = files.iter().map(|(old, _)| old.clone()).collect();
    let journal = library.base.join("set.sqlite");
    let mut app = App::open_file_set(&library.dir, old, &journal).unwrap();
    let id = app
        .apply(&renames_with_artist(&app, &files, "Batch"))
        .unwrap()
        .id;

    let Some(shut) = Shut::folder(&library.dir.join("B")) else {
        return;
    };
    let failed = undo_fails(&mut app, id);
    drop(shut);
    assert!(files[0].0.is_file() && files[1].1.is_file(), "{failed}");

    let touched: Vec<PathBuf> = serde_json::from_value(failed["touched"].clone()).unwrap();
    let rows = app.list_track_rows(&touched);
    let mut read: Vec<String> = rows.into_iter().map(|row| row.path).collect();
    read.sort();
    assert_eq!(read, keys(&[&files[0].0, &files[1].1]));
}

/// The first write fails and leaves the file as it was: nothing was undone, so the
/// table keeps the edits in progress.
#[cfg(unix)]
#[test]
fn a_first_write_that_changes_nothing_is_no_stop_part_way() {
    let mut library = Library::open("error-first-write");
    let song = library.song("a.flac", None);
    let plan = artist_plan(&library.app, &[&song], "Batch");
    let id = library.apply(&plan).id;
    let before = library.tree();

    let Some(folder) = Shut::folder(&library.dir) else {
        return;
    };
    let file = Shut::new(&song, 0o444);
    let failed = undo_fails(&mut library.app, id);
    drop(file);
    drop(folder);
    assert_eq!(library.tree(), before);
    assert!(failed.get("renamed").is_none(), "{failed}");
    assert_eq!(history(&library.app), [id]);
    library.app.undo(id).unwrap();
}

/// The folder has its old name again and the history cannot be written: the session
/// follows the folder, and the next undo completes the batch.
#[test]
fn a_folder_that_is_back_is_followed_when_the_history_fails() {
    let mut library = Library::open("error-folder-history");
    let song = library.song("01.flac", None);
    let plan = library.app.preview_folder_rename("%title%", &[]).unwrap();
    let id = library.apply(&plan).id;
    let new = library.base.join("Seed Title");
    assert_eq!(library.app.library_root(), new);

    let other = rusqlite::Connection::open(library.base.join("journal.sqlite")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let failed = undo_fails(&mut library.app, id);
    other.execute_batch("ROLLBACK").unwrap();

    assert_eq!(code(&failed), "error.journal", "{failed}");
    let renamed: Pairs = serde_json::from_value(failed["renamed"].clone()).unwrap();
    assert_eq!(renamed, [(key(&new.join("01.flac")), key(&song))]);
    assert_eq!(library.app.library_root(), library.dir);
    assert_eq!(listed(&library.app), [key(&song)]);
    library.app.undo(id).unwrap();
    assert_eq!(history(&library.app), [0i64; 0]);
}

/// Every file can be on a drive that is not connected. The interface has to know,
/// because "undo the others" would only take the batch off the history.
#[test]
fn the_error_says_when_no_file_of_the_batch_is_there() {
    let mut library = Library::open("error-all-missing");
    let songs = [library.song("a.flac", None), library.song("b.mp3", None)];
    let plan = artist_plan(&library.app, &[&songs[0], &songs[1]], "Batch");
    let id = library.apply(&plan).id;
    let away = |song: &PathBuf| song.with_extension("away");

    std::fs::rename(&songs[0], away(&songs[0])).unwrap();
    let one = undo_fails(&mut library.app, id);
    assert_names_missing(&one, &songs[0]);
    assert!(one["message"]["args"].get("all").is_none(), "{one}");

    std::fs::rename(&songs[1], away(&songs[1])).unwrap();
    let all = undo_fails(&mut library.app, id);
    assert_names_missing(&all, &songs[0]);
    assert_eq!(all["message"]["args"]["all"], "true");

    // The drive is back, and the undo works in full.
    for song in &songs {
        std::fs::rename(away(song), song).unwrap();
    }
    library.app.undo(id).unwrap();

    // A copy that the undo can remove is something left to do.
    let source = std::slice::from_ref(&songs[0]);
    let copy = library
        .app
        .preview_move("Copies/a", source, None, true, false);
    let mut plan = artist_plan(&library.app, &[&songs[1]], "Batch");
    plan.changes.extend(copy.unwrap().changes);
    let id = library.apply(&plan).id;
    std::fs::remove_file(&songs[1]).unwrap();
    let some = undo_fails(&mut library.app, id);
    assert!(some["message"]["args"].get("all").is_none(), "{some}");
    let mut progress = |_: &_| {};
    library
        .app
        .undo_with_options(id, OTHERS, &mut progress)
        .unwrap();
    assert!(!library.dir.join("Copies/a.flac").exists());
}
