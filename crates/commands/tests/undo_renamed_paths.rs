//! #1075: the answers of `undo` and `redo` name the files that the step
//! renamed, as pairs `[from, to]`: the path before and after this step. The
//! numbers in the test comments are the acceptance criteria of the issue; the
//! table that keeps its order (3, 4 and 6) is tested with the interface.
//!
//! The answers are read as the interface gets them, as JSON.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::{Path, PathBuf};

use lyrics_fixture::ALL;
use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::{App, BatchDto, PlanDto, UndoReportDto};
use tagrex_core::model::{TagEngine, TagField};
use tagrex_core::plan::UndoMode;

type Pairs = Vec<(String, String)>;

/// The list `renamed` of an answer, sorted: the issue gives it no order. A file
/// that is named twice is still there twice.
fn renamed(answer: &Value) -> Pairs {
    let list = answer
        .get("renamed")
        .unwrap_or_else(|| panic!("the answer has no `renamed`: {answer}"));
    let mut pairs: Pairs = serde_json::from_value(list.clone())
        .unwrap_or_else(|err| panic!("`renamed` is not a list of pairs of paths: {err}: {list}"));
    pairs.sort();
    pairs
}

/// The same for an answer that may leave an empty list out, as `touched` does.
fn renamed_if_any(answer: &Value) -> Pairs {
    if answer.get("renamed").is_none() {
        return Vec::new();
    }
    renamed(answer)
}

fn undo(app: &mut App, id: i64) -> Value {
    serde_json::to_value(app.undo(id).unwrap()).unwrap()
}

fn undo_mode(app: &mut App, id: i64, mode: UndoMode) -> Value {
    serde_json::to_value(app.undo_with_mode(id, mode, &mut |_| {}).unwrap()).unwrap()
}

/// Redo, and give the id of the new batch with the answer.
fn redo(app: &mut App) -> (i64, Value) {
    let batch = app
        .redo_with(&mut |_| {})
        .unwrap()
        .expect("a batch to redo");
    (batch.id, serde_json::to_value(&batch).unwrap())
}

fn pairs(list: &[(&Path, &Path)]) -> Pairs {
    let mut pairs: Pairs = list.iter().map(|(from, to)| (key(from), key(to))).collect();
    pairs.sort();
    pairs
}

fn turned(list: &Pairs) -> Pairs {
    let mut pairs: Pairs = list
        .iter()
        .map(|(from, to)| (to.clone(), from.clone()))
        .collect();
    pairs.sort();
    pairs
}

/// The renames a plan proposes, `[old name, new name]`.
fn planned(plan: &PlanDto) -> Pairs {
    let mut pairs: Pairs = plan
        .changes
        .iter()
        .map(|change| (change.path.clone(), change.rename_to.clone().unwrap()))
        .collect();
    pairs.sort();
    pairs
}

fn listed(app: &App) -> Vec<String> {
    let mut paths: Vec<String> = app.list_tracks().into_iter().map(|row| row.path).collect();
    paths.sort();
    paths
}

/// Apply `plan`, then undo, redo and undo again. Each answer has to name what
/// the plan renamed (`old -> new`), in the direction of the step, under the
/// paths that the table lists before and after it.
fn there_and_back(app: &mut App, plan: &PlanDto, old_to_new: &Pairs) {
    let check = |app: &App, answer: &Value, before: &[String], expected: &Pairs, step: &str| {
        assert_eq!(&renamed(answer), expected, "{step}");
        let after = listed(app);
        for (from, to) in expected {
            assert!(before.contains(from), "{step}: {from} was not listed");
            assert!(after.contains(to), "{step}: {to} is not listed");
            assert!(!after.contains(from), "{step}: {from} is still listed");
        }
    };
    let new_to_old = turned(old_to_new);
    let mut id = app.apply(plan).unwrap().id;
    for round in 1..=2 {
        let before = listed(app);
        let answer = undo(app, id);
        check(app, &answer, &before, &new_to_old, &format!("undo {round}"));
        if round == 2 {
            break;
        }
        let before = listed(app);
        let (again, answer) = redo(app);
        check(app, &answer, &before, old_to_new, "redo");
        id = again;
    }
}

/// A plan that sets the artist of `paths`, which an apply leaves in place.
fn artist_plan(app: &App, paths: &[&Path], artist: &str) -> PlanDto {
    let edits: Vec<_> = paths
        .iter()
        .map(|path| edit(path, "artist", artist))
        .collect();
    app.preview_tag_edits(&edits).unwrap()
}

/// Edit a file as another program does.
fn edit_outside(path: &Path, field: TagField, value: &str) {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(field, value.to_string());
    TagEngine::write(&file).unwrap();
}

// ---------------------------------------------------------------------------
// 1. What was renamed, and in which direction
// ---------------------------------------------------------------------------

#[test]
fn an_undo_and_a_redo_name_the_renamed_files_of_every_format() {
    let mut library = Library::open("renamed-formats");
    let mut expected = Pairs::new();
    let mut paths = Vec::new();
    for kind in ALL {
        let ext = kind.extension();
        let path = library.song(&format!("old {ext}.{ext}"), None);
        expected.push((
            key(&path),
            key(&library.dir.join(format!("Seed Title.{ext}"))),
        ));
        paths.push(path);
    }
    expected.sort();
    let plan = library.app.preview_rename("%title%", &paths).unwrap();
    there_and_back(&mut library.app, &plan, &expected);
}

/// The list has the paths as the table has them, letter for letter.
#[test]
fn names_that_are_not_ascii_or_long_are_given_as_they_are() {
    let mut library = Library::open("renamed-names");
    let long = "д".repeat(120);
    for (old, new) in [
        ("01.flac", "Кино - Группа крови"),
        ("Ёлка.mp3", "Björk — Jóga ✨"),
        ("e\u{301}te\u{301}.flac", "plain"),
        ("long.flac", long.as_str()),
        ("quote's \"x\".flac", "back"),
    ] {
        if cfg!(windows) && old.contains('"') {
            continue;
        }
        library.song(old, None);
        // The name as the disk gives it back, which is what the table has.
        let [path] = &listed(&library.app)[..] else {
            panic!("one file");
        };
        let path = PathBuf::from(path);
        let plan = library.app.preview_rename_file(&path, new).unwrap();
        let expected = planned(&plan);
        assert_eq!(expected.len(), 1);
        assert_eq!(expected[0].0, key(&path));
        there_and_back(&mut library.app, &plan, &expected);
        std::fs::remove_file(&path).unwrap();
    }
}

/// On a disk that folds the case both names reach the file at any time, so
/// "does the old name exist" does not say if the step renamed it.
#[test]
fn a_change_of_case_only_is_a_rename() {
    let mut library = Library::open("renamed-case");
    let path = library.song("track one.flac", None);
    let plan = library.app.preview_rename_file(&path, "Track One").unwrap();
    let new = library.dir.join("Track One.flac");
    there_and_back(&mut library.app, &plan, &pairs(&[(&path, &new)]));
}

/// The library is open through a link: the table has the paths by that name.
#[cfg(unix)]
#[test]
fn a_library_behind_a_link_gets_the_paths_of_its_table() {
    let library = Library::open("renamed-link");
    library.song("old.flac", None);
    let link = library.base.join("link");
    std::os::unix::fs::symlink(&library.dir, &link).unwrap();
    let mut app = App::open(link.clone(), &library.base.join("journal.sqlite")).unwrap();
    let old = link.join("old.flac");
    assert_eq!(listed(&app), [key(&old)]);
    let plan = app
        .preview_rename("%title%", std::slice::from_ref(&old))
        .unwrap();
    let new = link.join("Seed Title.flac");
    there_and_back(&mut app, &plan, &pairs(&[(&old, &new)]));
}

#[test]
fn a_move_into_another_folder_is_named_with_the_whole_path() {
    let mut library = Library::open("renamed-move");
    let one = library.song("Incoming/one.flac", None);
    let two = library.song("Incoming/CD 2/two.mp3", None);
    let paths = [one.clone(), two.clone()];
    let plan = library
        .app
        .preview_move("Sorted/%title%", &paths, None, false, true)
        .unwrap();
    let expected = pairs(&[
        (&one, &library.dir.join("Sorted").join("Seed Title.flac")),
        (&two, &library.dir.join("Sorted").join("Seed Title.mp3")),
    ]);
    there_and_back(&mut library.app, &plan, &expected);
}

/// The destination is not in the open folder, so the table does not list the
/// file there. The step still renamed it.
#[test]
fn a_move_out_of_the_library_is_named_too() {
    let mut library = Library::open("renamed-outside");
    let old = library.song("one.flac", None);
    let outside = library.base.join("outside");
    std::fs::create_dir(&outside).unwrap();
    let plan = library
        .app
        .preview_move(
            "%title%",
            std::slice::from_ref(&old),
            Some(&outside),
            false,
            false,
        )
        .unwrap();
    let new = outside.join("Seed Title.flac");
    let id = library.apply(&plan).id;
    assert!(new.is_file() && !old.exists());
    assert_eq!(renamed(&undo(&mut library.app, id)), pairs(&[(&new, &old)]));
    let (id, answer) = redo(&mut library.app);
    assert_eq!(renamed(&answer), pairs(&[(&old, &new)]));
    assert_eq!(renamed(&undo(&mut library.app, id)), pairs(&[(&new, &old)]));
    assert!(old.is_file() && !new.exists());
}

/// Two renames of one file, one after the other: each step names its own two
/// paths and not the ends of the chain.
#[test]
fn each_step_of_a_stack_names_its_own_paths() {
    let mut library = Library::open("renamed-stack");
    let a = library.song("a.flac", None);
    let b = library.dir.join("b.flac");
    let c = library.dir.join("c.flac");
    let plan = library.app.preview_rename_file(&a, "b").unwrap();
    let first = library.apply(&plan).id;
    let plan = library.app.preview_rename_file(&b, "c").unwrap();
    let second = library.apply(&plan).id;

    let app = &mut library.app;
    assert_eq!(renamed(&undo(app, second)), pairs(&[(&c, &b)]));
    assert_eq!(renamed(&undo(app, first)), pairs(&[(&b, &a)]));
    assert_eq!(renamed(&redo(app).1), pairs(&[(&a, &b)]));
    assert_eq!(renamed(&redo(app).1), pairs(&[(&b, &c)]));
    assert!(c.is_file());
}

/// The undo of a batch from an earlier session reads the pairs in the journal.
#[test]
fn an_undo_after_a_restart_names_the_files() {
    let mut library = Library::open("renamed-restart");
    let old = library.song("old.flac", None);
    let new = library.dir.join("new.flac");
    let plan = library.app.preview_rename_file(&old, "new").unwrap();
    let id = library.apply(&plan).id;
    library.restart();
    let mut progress = 0;
    let answer = library
        .app
        .undo_with(id, &mut |_| progress += 1)
        .map(|report| serde_json::to_value(report).unwrap())
        .unwrap();
    assert_eq!(renamed(&answer), pairs(&[(&new, &old)]));
    assert!(progress > 0);
}

// ---------------------------------------------------------------------------
// 2. What was not renamed
// ---------------------------------------------------------------------------

/// One batch with a rename, a rename with a tag change, a tag change alone and
/// a rename onto the same name.
#[test]
fn a_file_that_keeps_its_name_is_not_in_the_list() {
    let mut library = Library::open("renamed-mixed");
    let plain = library.song("plain.flac", None);
    let both = library.song("both.mp3", None);
    let tagged = library.song("tagged.flac", None);
    let same = library.song("same.m4a", None);
    let before = [&plain, &both, &tagged, &same].map(|path| field(path, &TagField::Title));

    let mut plan = artist_plan(&library.app, &[&both, &tagged, &same], "New Artist");
    for change in &mut plan.changes {
        if change.path == key(&both) {
            change.rename_to = Some(key(&library.dir.join("both new.mp3")));
        } else if change.path == key(&same) {
            change.rename_to = Some(change.path.clone());
        }
    }
    let rename = library
        .app
        .preview_rename_file(&plain, "plain new")
        .unwrap();
    plan.changes.extend(rename.changes);
    assert_eq!(plan.changes.len(), 4);

    let expected = pairs(&[
        (&plain, &library.dir.join("plain new.flac")),
        (&both, &library.dir.join("both new.mp3")),
    ]);
    there_and_back(&mut library.app, &plan, &expected);
    let after = [&plain, &both, &tagged, &same].map(|path| field(path, &TagField::Title));
    assert_eq!(after, before);
    for path in [&plain, &both, &tagged, &same] {
        assert_eq!(field(path, &TagField::Artist), None, "{}", path.display());
    }
}

#[test]
fn a_batch_of_tag_changes_has_an_empty_list() {
    let mut library = Library::open("renamed-tags-only");
    let path = library.song("one.flac", None);
    let plan = artist_plan(&library.app, &[&path], "New Artist");
    let id = library.apply(&plan).id;
    let answer = undo(&mut library.app, id);
    assert_eq!(renamed(&answer), Pairs::new());
    assert_eq!(answer["touched"], json!([key(&path)]));
    let (_, answer) = redo(&mut library.app);
    assert_eq!(renamed_if_any(&answer), Pairs::new());
    assert_eq!(answer["touched"], json!([key(&path)]));
}

/// The undo of a copy removes the copy, and the redo makes it: no file has a
/// new path. The rename in the same batch is in the list.
#[test]
fn a_copy_is_not_in_the_list() {
    let mut library = Library::open("renamed-copy");
    let copied = library.song("copied.flac", None);
    let moved = library.song("moved.mp3", None);
    let copy = library
        .app
        .preview_move(
            "Copies/%title%",
            std::slice::from_ref(&copied),
            None,
            true,
            false,
        )
        .unwrap();
    assert!(copy.changes[0].copy);
    let made = library.dir.join("Copies").join("Seed Title.flac");

    // Alone.
    let id = library.apply(&copy).id;
    assert!(made.is_file() && copied.is_file());
    assert_eq!(renamed(&undo(&mut library.app, id)), Pairs::new());
    assert!(!made.exists());
    let (id, answer) = redo(&mut library.app);
    assert_eq!(renamed_if_any(&answer), Pairs::new());
    assert!(made.is_file());
    undo(&mut library.app, id);

    // Together with a rename.
    let mut plan = library
        .app
        .preview_rename_file(&moved, "moved new")
        .unwrap();
    plan.changes.extend(copy.changes);
    let new = library.dir.join("moved new.mp3");
    let id = library.apply(&plan).id;
    assert_eq!(
        renamed(&undo(&mut library.app, id)),
        pairs(&[(&new, &moved)])
    );
    assert!(!made.exists() && copied.is_file());
    let (_, answer) = redo(&mut library.app);
    assert_eq!(renamed(&answer), pairs(&[(&moved, &new)]));
    assert!(made.is_file() && copied.is_file());
}

/// A lyrics file goes with its track. The track is named once; if the lyrics
/// file is named too is not said in the issue, so this does not hold it.
#[test]
fn a_track_with_a_file_next_to_it_is_named_once() {
    let mut library = Library::open("renamed-sidecar");
    let old = library.song("old.flac", None);
    let lrc = library.file("old.lrc", b"[00:01.00]Line\n");
    let plan = library.app.preview_rename_file(&old, "new").unwrap();
    let new = library.dir.join("new.flac");
    let audio = |answer: &Value| -> Pairs {
        renamed(answer)
            .into_iter()
            .filter(|(from, _)| from.ends_with(".flac"))
            .collect()
    };
    let id = library.apply(&plan).id;
    assert!(!lrc.exists(), "the lyrics file went along");
    assert_eq!(audio(&undo(&mut library.app, id)), pairs(&[(&new, &old)]));
    assert!(lrc.exists());
    assert_eq!(audio(&redo(&mut library.app).1), pairs(&[(&old, &new)]));
}

// ---------------------------------------------------------------------------
// An undo after a file changed
// ---------------------------------------------------------------------------

/// One applied batch that renames `edited`, `back` and `plain`, sets the artist
/// of all of them, and sets the artist of `tagged`, which keeps its name. Then
/// the person renames `back` to its old name by hand.
struct Changed {
    library: Library,
    id: i64,
    edited: [PathBuf; 2],
    back: [PathBuf; 2],
    plain: [PathBuf; 2],
}

impl Changed {
    fn new(name: &str) -> Self {
        let mut library = Library::open(name);
        let names = ["edited", "back", "plain"].map(|name| {
            [
                library.song(&format!("{name}.flac"), None),
                library.dir.join(format!("{name} new.flac")),
            ]
        });
        let tagged = library.song("tagged.flac", None);
        let paths: Vec<&Path> = names
            .iter()
            .map(|[old, _]| old.as_path())
            .chain([tagged.as_path()])
            .collect();
        let mut plan = artist_plan(&library.app, &paths, "Batch");
        for change in &mut plan.changes {
            if let Some([_, new]) = names.iter().find(|[old, _]| key(old) == change.path) {
                change.rename_to = Some(key(new));
            }
        }
        let id = library.apply(&plan).id;
        let [edited, back, plain] = names;
        std::fs::rename(&back[1], &back[0]).unwrap();
        Self {
            library,
            id,
            edited,
            back,
            plain,
        }
    }

    fn edit(&self) {
        edit_outside(&self.edited[1], TagField::Artist, "Later");
    }

    /// The undo renamed two files; `back` was at its old name before it.
    fn expected(&self) -> Pairs {
        pairs(&[
            (&self.edited[1], &self.edited[0]),
            (&self.plain[1], &self.plain[0]),
        ])
    }

    /// Each file has its old name.
    fn assert_undone(&self) {
        for [old, new] in [&self.edited, &self.back, &self.plain] {
            assert!(old.is_file() && !new.exists(), "{}", old.display());
        }
    }

    /// A redo renames all three, `back` too.
    fn assert_redo(&mut self) {
        let (_, answer) = redo(&mut self.library.app);
        let expected =
            [&self.edited, &self.back, &self.plain].map(|[old, new]| (key(old), key(new)));
        let mut expected = expected.to_vec();
        expected.sort();
        assert_eq!(renamed(&answer), expected);
    }
}

#[test]
fn an_undo_does_not_name_a_file_that_was_back_already() {
    let mut changed = Changed::new("renamed-strict");
    let answer = undo_mode(&mut changed.library.app, changed.id, UndoMode::Strict);
    assert_eq!(renamed(&answer), changed.expected());
    changed.assert_undone();
    changed.assert_redo();
}

#[test]
fn a_strict_undo_that_is_refused_renames_nothing() {
    let mut changed = Changed::new("renamed-refused");
    changed.edit();
    let before = changed.library.tree();
    let refused = changed
        .library
        .app
        .undo_with_mode(changed.id, UndoMode::Strict, &mut |_| {});
    assert!(refused.is_err());
    assert_eq!(changed.library.tree(), before);
    // The batch is still there, and the answer to the question names the files.
    let answer = undo_mode(&mut changed.library.app, changed.id, UndoMode::Overwrite);
    assert_eq!(renamed(&answer), changed.expected());
}

/// The file with the newer value keeps the value, but not the new name.
#[test]
fn an_undo_that_keeps_a_newer_value_names_the_files_it_renamed() {
    let mut changed = Changed::new("renamed-keep");
    changed.edit();
    let answer = undo_mode(&mut changed.library.app, changed.id, UndoMode::KeepChanged);
    assert_eq!(renamed(&answer), changed.expected());
    assert_eq!(
        answer["kept"],
        json!([{ "path": key(&changed.edited[0]), "field": "artist" }])
    );
    changed.assert_undone();
    assert_eq!(
        field(&changed.edited[0], &TagField::Artist).as_deref(),
        Some("Later")
    );
}

#[test]
fn an_undo_that_overwrites_a_newer_value_names_the_files_it_renamed() {
    let mut changed = Changed::new("renamed-overwrite");
    changed.edit();
    let answer = undo_mode(&mut changed.library.app, changed.id, UndoMode::Overwrite);
    assert_eq!(renamed(&answer), changed.expected());
    assert_eq!(answer["kept"], json!([]));
    changed.assert_undone();
    assert_eq!(field(&changed.edited[0], &TagField::Artist), None);
    changed.assert_redo();
}

/// Another file has the old name now: the undo is refused. With that file gone
/// it runs, and names the rename.
#[test]
fn an_undo_that_failed_names_the_files_when_it_runs_again() {
    let mut library = Library::open("renamed-again");
    let old = library.song("old.flac", None);
    let new = library.dir.join("new.flac");
    let plan = library.app.preview_rename_file(&old, "new").unwrap();
    let id = library.apply(&plan).id;
    library.song("old.flac", None);
    let before = library.tree();
    assert!(library.app.undo(id).is_err());
    assert_eq!(library.tree(), before);
    std::fs::remove_file(&old).unwrap();
    assert_eq!(renamed(&undo(&mut library.app, id)), pairs(&[(&new, &old)]));
}

// ---------------------------------------------------------------------------
// 5. The open folder
// ---------------------------------------------------------------------------

/// Three files in the open folder, one of them in a folder below, and the plan
/// that gives the open folder the name `Seed Title`.
fn folder_rename(library: &Library) -> (PathBuf, PlanDto, Pairs) {
    let new = library.base.join("Seed Title");
    let mut expected = Pairs::new();
    for parts in [&["01.flac"][..], &["02.mp3"], &["CD 2", "Песня.flac"]] {
        let below: PathBuf = parts.iter().collect();
        library.song(&key(&below), None);
        expected.push((key(&library.dir.join(&below)), key(&new.join(&below))));
    }
    expected.sort();
    let plan = library.app.preview_folder_rename("%title%", &[]).unwrap();
    (new, plan, expected)
}

/// The files of the folder are named, each one with its whole path. The folder
/// is not a file and is not in the list.
#[test]
fn a_rename_of_the_open_folder_names_its_files() {
    let mut library = Library::open("renamed-folder");
    let (new, plan, expected) = folder_rename(&library);
    there_and_back(&mut library.app, &plan, &expected);
    assert_eq!(library.app.library_root(), library.dir);
    assert!(!new.exists());
}

#[test]
fn a_rename_of_the_open_folder_is_named_after_a_restart() {
    let mut library = Library::open("renamed-folder-restart");
    let (new, plan, expected) = folder_rename(&library);
    let id = library.apply(&plan).id;
    let mut app = App::open(new, &library.base.join("journal.sqlite")).unwrap();
    assert_eq!(renamed(&undo(&mut app, id)), turned(&expected));
    assert_eq!(app.library_root(), library.dir);
}

/// The person gave the folder its old name in the file manager, and opened it
/// there. The undo has nothing to rename.
#[test]
fn a_folder_that_was_back_already_is_not_named() {
    let mut library = Library::open("renamed-folder-back");
    let (new, plan, _) = folder_rename(&library);
    let id = library.apply(&plan).id;
    std::fs::rename(&new, &library.dir).unwrap();
    library.restart();
    assert_eq!(renamed(&undo(&mut library.app, id)), Pairs::new());
    assert!(library.dir.is_dir() && !new.exists());
}

// ---------------------------------------------------------------------------
// The other answers
// ---------------------------------------------------------------------------

/// The table follows an apply by its plan, and the history is a list of what
/// can be undone: neither changes. `touched` keeps both names of a file.
#[test]
fn an_apply_and_the_history_answer_as_before() {
    let mut library = Library::open("renamed-history");
    let old = library.song("old.flac", None);
    let new = library.dir.join("new.flac");
    let plan = library.app.preview_rename_file(&old, "new").unwrap();
    let applied = serde_json::to_value(library.apply(&plan)).unwrap();
    for name in ["id", "description", "message", "notes", "applied_at"] {
        assert!(applied.get(name).is_some(), "{name}: {applied}");
    }
    assert_eq!(applied["description"], json!(plan.description));

    let id = applied["id"].as_i64().unwrap();
    let answer = undo(&mut library.app, id);
    assert_eq!(answer["touched"], json!([key(&old), key(&new)]));
    assert_eq!(answer["kept"], json!([]));
    let (id, answer) = redo(&mut library.app);
    assert_eq!(answer["touched"], json!([key(&old), key(&new)]));
    assert_eq!(answer["description"], applied["description"]);

    let history = serde_json::to_value(library.app.history().unwrap()).unwrap();
    let [entry] = &history.as_array().unwrap()[..] else {
        panic!("one batch: {history}");
    };
    assert_eq!(entry["id"], json!(id));
    assert_eq!(entry["description"], applied["description"]);
    assert_eq!(entry["message"], applied["message"]);
    assert_eq!(renamed_if_any(entry), Pairs::new());
}

/// An answer without the field is still read, and one with it keeps it.
#[test]
fn the_new_field_may_be_left_out() {
    let report = json!({ "kept": [], "touched": ["a"] });
    let read: UndoReportDto = serde_json::from_value(report).unwrap();
    assert_eq!(read.touched, ["a"]);
    let batch = json!({ "id": 4, "description": "rename", "applied_at": 1 });
    let read: BatchDto = serde_json::from_value(batch).unwrap();
    assert_eq!(read.id, 4);

    let report = json!({ "kept": [], "renamed": [["b", "a"]] });
    let read: UndoReportDto = serde_json::from_value(report).unwrap();
    let written = serde_json::to_value(read).unwrap();
    assert_eq!(written["renamed"], json!([["b", "a"]]));
    let batch = json!({
        "id": 4, "description": "rename", "applied_at": 1, "renamed": [["a", "b"]]
    });
    let read: BatchDto = serde_json::from_value(batch).unwrap();
    let written = serde_json::to_value(read).unwrap();
    assert_eq!(written["renamed"], json!([["a", "b"]]));
}
