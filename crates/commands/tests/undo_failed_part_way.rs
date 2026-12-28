//! #1076: the error of an undo that stopped part-way names the files that the
//! undo renamed before it, as `[from, to]`. The numbers in the comments are the
//! acceptance criteria of the issue. What the table does with the answer (its
//! order, matches and selection) is tested with the interface.
//!
//! The error is read as the interface gets it, as JSON. The key `renamed` is
//! absent or null when the failed undo changed nothing.
//!
//! No test relies on which file an undo starts with: what a failed undo renamed
//! is read from the disk.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::PathBuf;

use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::{App, ErrorDto};
use tagrex_core::model::TagField;
use tagrex_core::plan::UndoMode;
use undo_harness::*;

fn undo(app: &mut App, id: i64) -> Value {
    serde_json::to_value(app.undo(id).unwrap()).unwrap()
}

fn undo_fails(app: &mut App, id: i64) -> Value {
    answer(app.undo(id).unwrap_err())
}

#[track_caller]
fn assert_no_list(answer: &Value) {
    let list = answer.get("renamed").unwrap_or(&Value::Null);
    assert!(list.is_null(), "nothing changed: {answer}");
}

/// Files in three folders, each renamed and given an artist by one batch.
struct Folders {
    library: Library,
    files: Vec<(PathBuf, PathBuf)>,
    id: i64,
    original: Tree,
}

const FOLDERS: [&str; 3] = ["A", "Бета", "C c"];

impl Folders {
    fn open(name: &str) -> Self {
        let mut library = Library::open(name);
        let mut files = Vec::new();
        for (folder, ext) in FOLDERS.iter().zip(["flac", "mp3", "m4a"]) {
            for name in ["x", "ё"] {
                let old = library.song(&format!("{folder}/{name}.{ext}"), None);
                let new = old.with_file_name(format!("{name} новый.{ext}"));
                files.push((old, new));
            }
        }
        let original = library.tree();
        let plan = renames_with_artist(&library.app, &files, "Batch");
        let id = library.apply(&plan).id;
        Self {
            library,
            files,
            id,
            original,
        }
    }

    /// The files at their old names now, `[new, old]`.
    fn back(&self) -> Pairs {
        let back = self.files.iter().filter(|(old, _)| old.is_file());
        let mut pairs: Pairs = back.map(|(old, new)| (key(new), key(old))).collect();
        pairs.sort();
        pairs
    }

    fn all(&self) -> Pairs {
        let all = self.files.iter();
        let mut pairs: Pairs = all.map(|(old, new)| (key(new), key(old))).collect();
        pairs.sort();
        pairs
    }

    /// Every file is at one of its two names, and the table lists them there.
    fn assert_listed_as_on_disk(&self) {
        let mut on_disk = Vec::new();
        for (old, new) in &self.files {
            assert_ne!(old.is_file(), new.is_file(), "{}", old.display());
            on_disk.push(key(if old.is_file() { old } else { new }));
        }
        on_disk.sort();
        assert_eq!(listed(&self.library.app), on_disk);
    }

    fn assert_undone(&self) {
        for (old, new) in &self.files {
            assert!(old.is_file() && !new.exists(), "{}", old.display());
            assert_eq!(field(old, &TagField::Artist), None);
            let title = field(old, &TagField::Title);
            assert_eq!(title.as_deref(), Some("Seed Title"));
        }
        let names = |tree: &Tree| tree.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&self.library.tree()), names(&self.original));
        assert_eq!(history(&self.library.app), [0i64; 0]);
    }
}

/// What the lists of the attempts name together.
fn joined(lists: &[Pairs]) -> Pairs {
    let mut all = lists.concat();
    all.sort();
    all
}

// ---------------------------------------------------------------------------
// 4 and 5. The list, the error and the history
// ---------------------------------------------------------------------------

/// Each folder in turn does not let its files go.
#[cfg(unix)]
#[test]
fn a_failed_undo_names_what_it_renamed_and_the_next_one_the_rest() {
    let mut partly = 0;
    for (n, folder) in FOLDERS.iter().enumerate() {
        let mut case = Folders::open(&format!("part-way-{n}"));
        let Some(shut) = Shut::folder(&case.library.dir.join(folder)) else {
            return;
        };
        let failed = undo_fails(&mut case.library.app, case.id);
        let first = case.back();
        assert!(first.len() <= 4, "a file left the read-only folder");
        if first.is_empty() {
            assert!(renamed_or_none(&failed).is_empty(), "{failed}");
        } else {
            partly += 1;
            assert_eq!(renamed_tracks(&failed), first, "{folder}");
        }
        // The words of the error are those of the system, as before.
        let cause = std::io::Error::from_raw_os_error(13);
        assert_eq!(code(&failed), "error.io");
        assert_eq!(
            failed["message"]["args"],
            json!({ "detail": cause.to_string() })
        );
        assert_eq!(failed["text"], format!("I/O error: {cause}"));
        assert_eq!(history(&case.library.app), [case.id]);
        case.assert_listed_as_on_disk();

        // Still read-only: nothing more is done, and nothing is named again.
        let before = case.library.tree();
        let failed = undo_fails(&mut case.library.app, case.id);
        assert_tree(&case.library.tree(), &before, "the second attempt");
        assert!(renamed_or_none(&failed).is_empty(), "{failed}");

        drop(shut);
        let last = renamed_tracks(&undo(&mut case.library.app, case.id));
        assert_eq!(joined(&[first, last]), case.all());
        case.assert_undone();
    }
    assert!(partly >= 2, "only {partly} undos stopped part-way");
}

/// The list, or an empty one when it was left out.
fn renamed_or_none(answer: &Value) -> Pairs {
    match answer.get("renamed") {
        None | Some(Value::Null) => Pairs::new(),
        Some(_) => renamed_tracks(answer),
    }
}

/// The files that the attempts name together are all files, each once, however
/// many attempts there are and with a new session between them.
#[cfg(unix)]
#[test]
fn three_attempts_name_every_file_once() {
    for restart in [false, true] {
        let mut case = Folders::open(&format!("part-way-three-{restart}"));
        let shut = |n: usize| Shut::folder(&case.library.dir.join(FOLDERS[n]));
        let (Some(second), Some(third)) = (shut(1), shut(2)) else {
            return;
        };
        let mut lists = vec![renamed_or_none(&undo_fails(&mut case.library.app, case.id))];
        for shut in [second, third] {
            drop(shut);
            assert_eq!(joined(&lists), case.back());
            if restart {
                case.library.restart();
            }
            lists.push(match case.library.app.undo(case.id) {
                Ok(report) => renamed_tracks(&serde_json::to_value(report).unwrap()),
                Err(error) => renamed_or_none(&answer(error)),
            });
        }
        assert_eq!(joined(&lists), case.all(), "{lists:?}");
        case.assert_undone();
    }
}

/// The other answers to the question about later edits, and a refusal before.
#[cfg(unix)]
#[test]
fn an_undo_with_a_mode_names_the_files_too() {
    for mode in [UndoMode::KeepChanged, UndoMode::Overwrite] {
        let mut partly = 0;
        for (n, folder) in FOLDERS.iter().enumerate() {
            let mut case = Folders::open(&format!("part-way-{mode:?}-{n}"));
            let edited = case.files[n * 2].clone();
            edit_outside(&edited.1, TagField::Artist, "Later");
            let before = case.library.tree();
            let refused = undo_fails(&mut case.library.app, case.id);
            assert_eq!(code(&refused), "error.plan.changedSinceApplied");
            assert_no_list(&refused);
            assert_tree(&case.library.tree(), &before, "refused");

            let Some(shut) = Shut::folder(&case.library.dir.join(folder)) else {
                return;
            };
            let app = &mut case.library.app;
            let failed = answer(app.undo_with_mode(case.id, mode, &mut |_| {}).unwrap_err());
            let first = case.back();
            partly += usize::from(!first.is_empty());
            assert_eq!(renamed_or_none(&failed), first, "{mode:?}");
            drop(shut);
            let app = &mut case.library.app;
            let done = app.undo_with_mode(case.id, mode, &mut |_| {}).unwrap();
            let last = renamed_tracks(&serde_json::to_value(done).unwrap());
            assert_eq!(joined(&[first, last]), case.all());
            let left = (mode == UndoMode::KeepChanged).then_some("Later");
            assert_eq!(field(&edited.0, &TagField::Artist).as_deref(), left);
        }
        assert!(partly >= 2, "{mode:?}: {partly}");
    }
}

/// All files have their old names, and then a tag cannot be written. The list
/// has every rename of the batch.
#[cfg(unix)]
#[test]
fn an_undo_that_fails_at_the_tags_names_every_rename() {
    let mut library = Library::open("part-way-tags");
    let files: Vec<(PathBuf, PathBuf)> = ["a.flac", "b.mp3"]
        .iter()
        .map(|name| {
            let old = library.song(name, None);
            let new = old.with_file_name(format!("new {name}"));
            (old, new)
        })
        .collect();
    let locked = library.song("Locked/tags.flac", None);
    let mut plan = renames_with_artist(&library.app, &files, "Batch");
    let tags = artist_plan(&library.app, &[&locked], "Batch");
    plan.changes.extend(tags.changes);
    let id = library.apply(&plan).id;
    let (Some(folder), Some(file)) = (
        Shut::folder(locked.parent().unwrap()),
        Shut::new(&locked, 0o444),
    ) else {
        return;
    };

    let failed = undo_fails(&mut library.app, id);
    let mut all: Pairs = files
        .iter()
        .map(|(old, new)| (key(new), key(old)))
        .collect();
    all.sort();
    assert!(files
        .iter()
        .all(|(old, new)| old.is_file() && !new.exists()));
    assert_eq!(renamed_tracks(&failed), all);
    assert_eq!(history(&library.app), [id]);
    assert_eq!(
        field(&locked, &TagField::Artist).as_deref(),
        Some("Batch"),
        "the file that failed is whole"
    );

    drop((folder, file));
    assert_eq!(renamed_tracks(&undo(&mut library.app, id)), Pairs::new());
    for path in [&files[0].0, &files[1].0, &locked] {
        assert_eq!(field(path, &TagField::Artist), None, "{}", path.display());
    }
}

/// "When it renamed nothing, the list is empty": a batch of tags alone, of which
/// some are already back.
#[cfg(unix)]
#[test]
fn an_undo_that_stopped_among_the_tags_has_an_empty_list() {
    let mut partly = 0;
    for n in 0..2 {
        let mut library = Library::open(&format!("part-way-only-tags-{n}"));
        let paths = ["A/a.flac", "B/b.flac"].map(|name| library.song(name, None));
        let plan = artist_plan(&library.app, &[&paths[0], &paths[1]], "Batch");
        let id = library.apply(&plan).id;
        let (Some(_folder), Some(_file)) = (
            Shut::folder(paths[n].parent().unwrap()),
            Shut::new(&paths[n], 0o444),
        ) else {
            return;
        };
        let failed = undo_fails(&mut library.app, id);
        if field(&paths[1 - n], &TagField::Artist).is_none() {
            partly += 1;
            assert_eq!(failed["renamed"], json!([]), "{failed}");
        }
        assert_eq!(history(&library.app), [id]);
    }
    assert!(partly > 0, "no undo stopped part-way");
}

/// Everything is written, and then the history cannot be: the batch stays, so
/// this is a failed undo too, and it renamed every file.
#[test]
fn an_undo_that_fails_at_the_history_names_every_rename() {
    let mut case = Folders::open("part-way-journal");
    let journal = case.library.base.join("journal.sqlite");
    let other = rusqlite::Connection::open(journal).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let failed = undo_fails(&mut case.library.app, case.id);
    assert_eq!(code(&failed), "error.journal", "{failed}");
    assert_eq!(case.back(), case.all(), "the files are back already");
    assert_eq!(renamed_tracks(&failed), case.all());
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(history(&case.library.app), [case.id]);
    let answer = undo(&mut case.library.app, case.id);
    assert_eq!(renamed_tracks(&answer), Pairs::new());
    case.assert_undone();
}

/// A file that the person put back by hand was not renamed by the undo.
#[cfg(unix)]
#[test]
fn a_file_that_was_back_already_is_not_named() {
    for (n, folder) in FOLDERS.iter().enumerate() {
        let mut case = Folders::open(&format!("part-way-back-{n}"));
        let by_hand = case.files[(n * 2 + 2) % 6].clone();
        std::fs::rename(&by_hand.1, &by_hand.0).unwrap();
        let Some(_shut) = Shut::folder(&case.library.dir.join(folder)) else {
            return;
        };
        let failed = undo_fails(&mut case.library.app, case.id);
        let mut expected = case.back();
        expected.retain(|(_, old)| *old != key(&by_hand.0));
        assert_eq!(renamed_or_none(&failed), expected);
    }
}

/// A batch of every kind, stopped in each of its folders. A copy that the undo
/// removed is not a rename. The next undo leaves what one undo leaves.
#[cfg(unix)]
#[test]
fn a_batch_of_every_kind_can_be_finished_after_it_stopped() {
    let mut mixed = Mixed::open("part-way-mixed");
    let mut partly = 0;
    for folder in ["Tags", "Sorted", "Copies", ""] {
        let id = mixed.apply();
        let locked = mixed.path(folder);
        // The folder of the tags stops only a write that makes a new file.
        let file = match folder {
            "Tags" => Shut::new(&mixed.path(TAGGED), 0o444),
            _ => None,
        };
        let Some(shut) = Shut::folder(&locked) else {
            return;
        };
        let failed = undo_fails(&mut mixed.library.app, id);
        let expected: Pairs = mixed
            .track_renames(&[])
            .into_iter()
            .filter(|(new, _)| !PathBuf::from(new).exists())
            .collect();
        partly += usize::from(!expected.is_empty());
        assert_eq!(renamed_or_none(&failed), expected, "{folder:?}");
        assert_eq!(history(&mixed.library.app)[0], id);
        drop((shut, file));
        let last = renamed_tracks(&undo(&mut mixed.library.app, id));
        assert_eq!(joined(&[expected, last]), mixed.track_renames(&[]));
        assert_tree(&mixed.library.tree(), &mixed.undone, folder);
    }
    assert!(partly >= 2, "{partly}");
}

// ---------------------------------------------------------------------------
// 6. An undo that changed nothing
// ---------------------------------------------------------------------------

#[test]
fn an_undo_that_is_refused_has_no_list() {
    // A later edit, a file at the old name, a missing file, no such batch.
    let mut case = Folders::open("refused-no-list");
    let id = case.id;
    let check = |case: &mut Folders, id: i64, what: &str| {
        let before = case.library.tree();
        let refused = undo_fails(&mut case.library.app, id);
        assert_no_list(&refused);
        assert_tree(&case.library.tree(), &before, what);
        assert_eq!(history(&case.library.app), [case.id]);
        refused
    };
    let no_batch = id + 1000;
    check(&mut case, no_batch, "no such batch");
    for n in [0, 3, 5] {
        let (old, new) = case.files[n].clone();
        let bytes = std::fs::read(&new).unwrap();

        edit_outside(&new, TagField::Artist, "Later");
        let refused = check(&mut case, id, "a later edit");
        assert_eq!(code(&refused), "error.plan.changedSinceApplied");
        std::fs::write(&new, &bytes).unwrap();

        std::fs::write(&old, b"another file").unwrap();
        let refused = check(&mut case, id, "the old name is taken");
        assert_eq!(code(&refused), "error.plan.renameCollision");
        std::fs::remove_file(&old).unwrap();

        std::fs::remove_file(&new).unwrap();
        check(&mut case, id, "a missing file");
        std::fs::write(&new, &bytes).unwrap();
    }
    assert_eq!(
        renamed_tracks(&undo(&mut case.library.app, case.id)),
        case.all()
    );
    case.assert_undone();
}

/// The first and only rename fails, so no file changed.
#[cfg(unix)]
#[test]
fn an_undo_that_failed_at_its_first_file_has_no_list() {
    let mut library = Library::open("refused-first");
    let old = library.song("A/old.flac", None);
    let plan = library.app.preview_rename_file(&old, "new").unwrap();
    let id = library.apply(&plan).id;
    let before = library.tree();
    let Some(_shut) = Shut::folder(old.parent().unwrap()) else {
        return;
    };
    let failed = undo_fails(&mut library.app, id);
    assert_eq!(code(&failed), "error.io");
    assert_no_list(&failed);
    assert_tree(&library.tree(), &before, "nothing changed");
    assert_eq!(history(&library.app), [id]);
}

/// The open folder is one rename: it is done or not.
#[cfg(unix)]
#[test]
fn a_rename_of_the_open_folder_that_fails_has_no_list() {
    let mut library = Library::open("refused-folder");
    library.song("01.flac", None);
    library.song("02.mp3", None);
    let plan = library.app.preview_folder_rename("%title%", &[]).unwrap();
    let id = library.apply(&plan).id;
    let new = library.base.join("Seed Title");
    let before = tree(&new);
    let Some(shut) = Shut::folder(&library.base) else {
        return;
    };
    let failed = undo_fails(&mut library.app, id);
    drop(shut);
    assert_eq!(code(&failed), "error.io");
    assert_no_list(&failed);
    assert_tree(&tree(&new), &before, "nothing changed");
    assert_eq!(library.app.library_root(), new);
    let answer = undo(&mut library.app, id);
    assert_eq!(renamed_tracks(&answer).len(), 2);
    assert!(library.dir.is_dir());
}

// ---------------------------------------------------------------------------
// The other errors
// ---------------------------------------------------------------------------

#[test]
fn an_error_of_an_apply_or_a_redo_has_no_list() {
    let mut library = Library::open("refused-apply");
    let old = library.song("old.flac", None);
    let plan = library.app.preview_rename_file(&old, "new").unwrap();
    let new = library.song("new.flac", None);
    assert_no_list(&answer(library.app.apply(&plan).unwrap_err()));
    std::fs::remove_file(&new).unwrap();
    let id = library.apply(&plan).id;
    undo(&mut library.app, id);
    library.song("new.flac", None);
    let failed = library.app.redo_with(&mut |_| {}).unwrap_err();
    assert_no_list(&answer(failed));
    let plain = serde_json::to_value(ErrorDto::plain("a failure")).unwrap();
    assert_no_list(&plain);
    assert_eq!(plain["text"], "a failure");
}

/// An error without the field is still read, and one with it keeps it.
#[test]
fn the_new_field_of_the_error_may_be_left_out() {
    let message = json!({ "code": "error.io", "args": { "detail": "x" } });
    let error = json!({ "message": message, "text": "I/O error: x" });
    let read: ErrorDto = serde_json::from_value(error).unwrap();
    assert_no_list(&serde_json::to_value(read).unwrap());
    for list in [json!([]), json!([["b", "a"]])] {
        let error = json!({ "message": message, "text": "", "renamed": list });
        let read: ErrorDto = serde_json::from_value(error).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap()["renamed"], list);
    }
}
