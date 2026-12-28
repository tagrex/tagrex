//! #1078: "Undo the others", an undo that leaves missing files out. The numbers
//! in the comments are the acceptance criteria of the issue. What must be on the
//! disk after it is what the undo of the same batch leaves with every file in
//! its place, without the missing files (`undo_harness`).
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use lyrics_fixture::ALL;
use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::{App, UndoReportDto};
use tagrex_core::model::{TagEngine, TagField};
use tagrex_core::plan::{UndoMode, UndoOptions};
use undo_harness::*;

const OTHERS: UndoOptions = UndoOptions {
    mode: UndoMode::Strict,
    skip_missing: true,
};

fn run(app: &mut App, id: i64, options: UndoOptions) -> Result<Value, Value> {
    app.undo_with_options(id, options, &mut |_| {})
        .map(|report| serde_json::to_value(report).unwrap())
        .map_err(answer)
}

#[track_caller]
fn undo_others(app: &mut App, id: i64) -> Value {
    run(app, id, OTHERS).unwrap()
}

/// A renamed file with an artist, made by one batch for each of `names`.
fn renamed(library: &mut Library, names: &[&str]) -> (Vec<(PathBuf, PathBuf)>, i64) {
    let files: Vec<(PathBuf, PathBuf)> = names
        .iter()
        .map(|name| {
            let old = library.song(name, None);
            let new = old.with_file_name(format!("new {}", old.file_name().unwrap().display()));
            (old, new)
        })
        .collect();
    let plan = renames_with_artist(&library.app, &files, "Batch");
    let id = library.apply(&plan).id;
    (files, id)
}

// ---------------------------------------------------------------------------
// 3, 4, 7 and 8. The other files, and what the answer names
// ---------------------------------------------------------------------------

#[test]
fn every_other_file_is_undone_whichever_are_missing() {
    let mut mixed = Mixed::open("others-each");
    let all: Vec<&str> = [TAGGED, BOTH, SORTED, TRACK, LRC, TXT, COVER, COPY, COPY_LRC].to_vec();
    let mut cases: Vec<Vec<&str>> = all.iter().map(|name| vec![*name]).collect();
    cases.extend([
        vec![],
        vec![TRACK, LRC],
        vec![LRC, TXT],
        vec![TAGGED, COVER, COPY],
        vec![BOTH, SORTED, COPY, COPY_LRC],
        all.clone(),
    ]);
    for gone in cases {
        let id = mixed.apply();
        for name in &gone {
            std::fs::remove_file(mixed.path(name)).unwrap();
        }
        let answer = undo_others(&mut mixed.library.app, id);
        let expected = mixed.undone_without(&gone);
        // The issue does not say if the old folder of a missing file comes back.
        let folder = if gone.contains(&SORTED) { "Inbox" } else { "" };
        let after = mixed.library.tree();
        assert_tree_but(&after, &expected, folder, &format!("without {gone:?}"));

        let missing = mixed.missing(&gone);
        assert_eq!(sorted_list(&answer, "missing"), missing);
        assert_eq!(renamed_tracks(&answer), mixed.track_renames(&gone));
        assert_eq!(answer["kept"], json!([]));
        // The batch is done with, and can be redone only when it is whole.
        assert_eq!(history(&mixed.library.app), [0i64; 0]);
        let redo = usize::from(missing.is_empty());
        assert_eq!(mixed.library.app.redo_count(), redo, "without {gone:?}");
        let again = run(&mut mixed.library.app, id, OTHERS).unwrap_err();
        assert_eq!(code(&again), "error.journal", "no such batch");
    }
}

/// Every format, with every second file missing and then the others.
#[test]
fn the_others_of_every_format_are_undone() {
    let mut library = Library::open("others-formats");
    let names: Vec<String> = ALL
        .iter()
        .map(|kind| format!("song {0}.{0}", kind.extension()))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for odd in [0, 1] {
        let (files, id) = renamed(&mut library, &names);
        let gone = |n: usize| n % 2 == odd;
        let mut missing = Vec::new();
        for (_, (_, new)) in files.iter().enumerate().filter(|(n, _)| gone(*n)) {
            std::fs::remove_file(new).unwrap();
            missing.push(key(new));
        }
        missing.sort();
        let answer = undo_others(&mut library.app, id);
        assert_eq!(sorted_list(&answer, "missing"), missing);
        for (n, (old, new)) in files.iter().enumerate() {
            assert!(!new.exists(), "{}", new.display());
            assert_eq!(old.exists(), !gone(n), "{}", old.display());
            if !gone(n) {
                assert_eq!(field(old, &TagField::Artist), None);
                let title = field(old, &TagField::Title);
                assert_eq!(title.as_deref(), Some("Seed Title"));
            }
        }
    }
}

/// The track is there and its lyrics file is not, and the other way round.
#[test]
fn a_track_and_the_file_next_to_it_do_not_stop_each_other() {
    for gone in ["flac", "lrc"] {
        let mut library = Library::open(&format!("others-sidecar-{gone}"));
        let old = library.song("Песня.flac", Some("Words"));
        library.file("Песня.lrc", b"[00:01.00]Line\n");
        let plan = library.app.preview_rename_file(&old, "Song").unwrap();
        let id = library.apply(&plan).id;
        let missing = library.dir.join(format!("Song.{gone}"));
        std::fs::remove_file(&missing).unwrap();

        let refused = answer(library.app.undo(id).unwrap_err());
        assert_names_missing(&refused, &missing);
        let answer = undo_others(&mut library.app, id);
        assert_eq!(sorted_list(&answer, "missing"), [key(&missing)]);
        let other = if gone == "flac" { "lrc" } else { "flac" };
        let left: Vec<String> = library.tree().into_keys().collect();
        assert_eq!(left, [format!("Песня.{other}")]);
    }
}

/// A file that is back at its old path is undone there and is not missing, with
/// a file beside it that is.
#[test]
fn a_file_that_is_back_already_is_undone_beside_a_missing_one() {
    let mut mixed = Mixed::open("others-back");
    let id = mixed.apply();
    std::fs::rename(mixed.path(BOTH), mixed.path("both.mp3")).unwrap();
    std::fs::rename(mixed.path(LRC), mixed.path("Песня.lrc")).unwrap();
    std::fs::remove_file(mixed.path(TXT)).unwrap();
    std::fs::remove_file(mixed.path(COPY)).unwrap();
    let answer = undo_others(&mut mixed.library.app, id);
    assert_tree(&mixed.library.tree(), &mixed.undone_without(&[TXT]), "back");
    assert_eq!(sorted_list(&answer, "missing"), [key(&mixed.path(TXT))]);
    assert_eq!(renamed_tracks(&answer), mixed.track_renames(&[BOTH]));
}

/// A file that another program renamed keeps its new name and its tags: the
/// undo does not guess that it is the one of the batch.
#[test]
fn a_file_with_a_third_name_stays_as_it_is() {
    let mut mixed = Mixed::open("others-third-name");
    let id = mixed.apply();
    let bytes = std::fs::read(mixed.path(BOTH)).unwrap();
    std::fs::rename(mixed.path(BOTH), mixed.path("Sorted/third.mp3")).unwrap();
    undo_others(&mut mixed.library.app, id);
    let mut expected = mixed.undone_without(&[BOTH]);
    // The folder that the batch made is not empty, so it stays too.
    let folder = Path::new("Sorted");
    expected.insert(key(folder), Entry::Folder);
    expected.insert(key(&folder.join("third.mp3")), Entry::File(bytes));
    assert_tree(&mixed.library.tree(), &expected, "a third name");
}

/// The old name of the missing file belongs to another file now. That one is not
/// of the batch, and nothing may write to it or replace it.
#[test]
fn another_file_at_the_old_name_of_a_missing_one_is_not_touched() {
    let mut library = Library::open("others-taken");
    let old = library.song("old.flac", None);
    let other = library.song("other.flac", None);
    let mut plan = library.app.preview_rename_file(&old, "new").unwrap();
    let more = library
        .app
        .preview_rename_file(&other, "other new")
        .unwrap();
    plan.changes.extend(more.changes);
    let id = library.apply(&plan).id;
    std::fs::remove_file(library.dir.join("new.flac")).unwrap();
    std::fs::write(&old, b"the only copy of something else").unwrap();
    // The issue does not say if this is "back at its old path" or an error.
    let done = run(&mut library.app, id, OTHERS).is_ok();
    assert_eq!(
        std::fs::read(&old).unwrap(),
        b"the only copy of something else"
    );
    assert_eq!(other.is_file(), done, "the other file");
}

#[test]
fn the_others_are_undone_after_a_restart() {
    let mut mixed = Mixed::open("others-restart");
    let id = mixed.apply();
    std::fs::remove_file(mixed.path(TRACK)).unwrap();
    std::fs::remove_dir_all(mixed.path("Sorted")).unwrap();
    mixed.library.restart();
    let answer = undo_others(&mut mixed.library.app, id);
    let expected = mixed.undone_without(&[TRACK, SORTED]);
    assert_tree_but(&mixed.library.tree(), &expected, "Inbox", "after a restart");
    let missing = mixed.missing(&[TRACK, SORTED]);
    assert_eq!(sorted_list(&answer, "missing"), missing);
}

#[test]
fn a_report_without_the_new_list_is_still_read() {
    let read: UndoReportDto = serde_json::from_value(json!({ "kept": [] })).unwrap();
    assert!(read.missing.is_empty());
}

// ---------------------------------------------------------------------------
// 2 and 3. The history
// ---------------------------------------------------------------------------

/// Three batches: artist of a, b and c; new names for a and b; artist of c.
/// `b` is deleted after them.
#[test]
fn older_batches_can_be_undone_after_the_one_with_the_missing_file() {
    let mut library = Library::open("others-older");
    let [a, b, c] = ["a.flac", "b.mp3", "c.m4a"].map(|name| library.song(name, None));
    let plan = artist_plan(&library.app, &[&a, &b, &c], "First");
    let first = library.apply(&plan).id;
    let mut plan = library.app.preview_rename_file(&a, "a new").unwrap();
    let more = library.app.preview_rename_file(&b, "b new").unwrap();
    plan.changes.extend(more.changes);
    let second = library.apply(&plan).id;
    let plan = artist_plan(&library.app, &[&c], "Third");
    let third = library.apply(&plan).id;
    let new = library.dir.join("b new.mp3");
    let bytes = std::fs::read(&new).unwrap();
    std::fs::remove_file(&new).unwrap();

    let app = &mut library.app;
    // The newest batch does not have the file, and its undo is whole.
    app.undo(third).unwrap();
    assert_eq!(app.redo_count(), 1);
    assert_names_missing(&answer(app.undo(second).unwrap_err()), &new);
    assert_eq!(history(app), [second, first]);
    assert_eq!(app.redo_count(), 1, "a refusal changes nothing");
    let answered = undo_others(app, second);
    assert_eq!(sorted_list(&answered, "missing"), [key(&new)]);
    assert_eq!(history(app), [first]);
    // Criterion 6, as after an undo that kept newer values: nothing to redo,
    // not even the batch that was undone before.
    assert_eq!(app.redo_count(), 0);
    assert!(app.redo_with(&mut |_| {}).unwrap().is_none());

    // The older batch left the file at its first name, and it is not there.
    assert_names_missing(&answer(app.undo(first).unwrap_err()), &b);
    // The file comes back where the second batch left it. It is not at the
    // place of the older batch, which does not touch it.
    std::fs::write(&new, &bytes).unwrap();
    let answered = undo_others(app, first);
    assert_eq!(sorted_list(&answered, "missing"), [key(&b)]);
    assert_eq!(history(app), [0i64; 0]);
    assert_eq!(std::fs::read(&new).unwrap(), bytes);
    assert!(!b.exists());
    for path in [&a, &c] {
        assert_eq!(field(path, &TagField::Artist), None, "{}", path.display());
    }
}

/// An older batch without the missing file is undone in full, and can be redone.
#[test]
fn an_older_batch_of_other_files_is_whole() {
    let mut library = Library::open("others-stack");
    let (kept, first) = renamed(&mut library, &["kept.flac"]);
    let (gone, second) = renamed(&mut library, &["gone.flac"]);
    std::fs::remove_file(&gone[0].1).unwrap();
    undo_others(&mut library.app, second);
    let answer = serde_json::to_value(library.app.undo(first).unwrap()).unwrap();
    assert_eq!(sorted_list(&answer, "missing"), [""; 0]);
    assert!(kept[0].0.is_file());
    assert_eq!(library.app.redo_count(), 1);
    library.app.redo_with(&mut |_| {}).unwrap().unwrap();
    assert!(kept[0].1.is_file());
}

/// "Do not undo", and the file comes back: the same undo works in full.
#[test]
fn a_refusal_leaves_the_whole_undo_for_later() {
    let mut mixed = Mixed::open("others-later");
    for skip_missing in [false, true] {
        let id = mixed.apply();
        let bytes = std::fs::read(mixed.path(TRACK)).unwrap();
        std::fs::remove_file(mixed.path(TRACK)).unwrap();
        let before = mixed.library.tree();
        let strict = run(&mut mixed.library.app, id, UndoOptions::default());
        assert_names_missing(&strict.unwrap_err(), &mixed.path(TRACK));
        assert_tree(&mixed.library.tree(), &before, "refused");
        std::fs::write(mixed.path(TRACK), bytes).unwrap();
        let options = UndoOptions {
            skip_missing,
            ..UndoOptions::default()
        };
        let answer = run(&mut mixed.library.app, id, options).unwrap();
        assert_tree(&mixed.library.tree(), &mixed.undone, "in full");
        assert_eq!(answer["missing"], json!([]));
        assert_eq!(mixed.library.app.redo_count(), 1);
    }
}

// ---------------------------------------------------------------------------
// 5. A missing file and a later edit
// ---------------------------------------------------------------------------

/// Ask as the interface does: undo, and add one answer for each question. Each
/// question comes once and changes nothing.
fn ask(library: &mut Library, id: i64, mode: UndoMode) -> (Value, Vec<String>) {
    let mut options = UndoOptions::default();
    let mut questions = Vec::new();
    loop {
        let before = library.tree();
        let refused = match run(&mut library.app, id, options) {
            Ok(answer) => return (answer, questions),
            Err(refused) => refused,
        };
        assert_tree(&library.tree(), &before, &format!("asks {questions:?}"));
        assert_eq!(history(&library.app), [id]);
        let question = code(&refused).to_string();
        assert!(!questions.contains(&question), "asked twice: {question}");
        match question.as_str() {
            "error.plan.fileMissing" => options.skip_missing = true,
            "error.plan.changedSinceApplied" => options.mode = mode,
            _ => panic!("{refused}"),
        }
        questions.push(question);
    }
}

#[test]
fn a_missing_file_and_a_later_edit_are_two_questions() {
    for mode in [UndoMode::KeepChanged, UndoMode::Overwrite] {
        // The missing file comes first in the batch, and last.
        for (gone, edited) in [(0, 2), (2, 0)] {
            let mut library = Library::open(&format!("others-edited-{mode:?}-{gone}"));
            let (files, id) = renamed(&mut library, &["a.flac", "b.mp3", "c.m4a"]);
            let (gone, edited) = (&files[gone], &files[edited]);
            std::fs::remove_file(&gone.1).unwrap();
            edit_outside(&edited.1, TagField::Artist, "Later");

            // The other answer alone does not leave the missing file out.
            let before = library.tree();
            let options = UndoOptions {
                mode,
                skip_missing: false,
            };
            let refused = run(&mut library.app, id, options).unwrap_err();
            assert_names_missing(&refused, &gone.1);
            let refused = run(&mut library.app, id, OTHERS).unwrap_err();
            assert_eq!(code(&refused), "error.plan.changedSinceApplied");
            assert_eq!(refused["message"]["args"]["path"], key(&edited.1));
            assert_tree(&library.tree(), &before, "one answer");

            let (answer, questions) = ask(&mut library, id, mode);
            assert_eq!(questions.len(), 2, "{questions:?}");
            assert_eq!(sorted_list(&answer, "missing"), [key(&gone.1)]);
            let keeps = mode == UndoMode::KeepChanged;
            let kept = json!([{ "path": key(&edited.0), "field": "artist" }]);
            assert_eq!(answer["kept"], if keeps { kept } else { json!([]) });
            for (old, new) in &files {
                assert!(!new.exists());
                assert_eq!(old.exists(), *old != gone.0, "{}", old.display());
            }
            let artist = |path: &Path| field(path, &TagField::Artist);
            assert_eq!(artist(&edited.0).as_deref(), keeps.then_some("Later"));
            assert_eq!(artist(&files[1].0), None);
            assert_eq!(library.app.redo_count(), 0);
            assert_eq!(history(&library.app), [0i64; 0]);
        }
    }
}

/// The folder that the batch removed does not come back with a refusal, also
/// when the second question is the one that refuses.
#[test]
fn neither_question_changes_the_folders() {
    let mut mixed = Mixed::open("others-folders");
    let id = mixed.apply();
    std::fs::remove_file(mixed.path(TRACK)).unwrap();
    edit_outside(&mixed.path(TAGGED), TagField::Artist, "Later");
    let before = mixed.library.tree();
    assert!(!before.contains_key("Inbox"));
    let app = &mut mixed.library.app;
    let first = run(app, id, UndoOptions::default()).unwrap_err();
    assert_eq!(code(&first), "error.plan.fileMissing");
    assert_tree(&mixed.library.tree(), &before, "the first question");
    let second = run(&mut mixed.library.app, id, OTHERS).unwrap_err();
    assert_eq!(code(&second), "error.plan.changedSinceApplied");
    assert_tree(&mixed.library.tree(), &before, "the second question");
}

/// The file with the later edit is the missing one: there is one question.
#[test]
fn an_edited_file_that_is_missing_is_one_question() {
    let mut library = Library::open("others-edited-gone");
    let (files, id) = renamed(&mut library, &["a.flac", "b.flac"]);
    edit_outside(&files[0].1, TagField::Artist, "Later");
    std::fs::remove_file(&files[0].1).unwrap();
    let (answer, questions) = ask(&mut library, id, UndoMode::KeepChanged);
    assert_eq!(questions, ["error.plan.fileMissing"]);
    assert_eq!(answer["kept"], json!([]), "nothing was kept in a lost file");
    assert_eq!(sorted_list(&answer, "missing"), [key(&files[0].1)]);
    assert!(files[1].0.is_file() && !files[0].0.exists());
}

/// The images of a file count as an edit too, and the lyrics file is missing.
#[test]
fn a_later_cover_beside_a_missing_lyrics_file_is_kept() {
    let mut mixed = Mixed::open("others-cover");
    let id = mixed.apply();
    std::fs::remove_file(mixed.path(LRC)).unwrap();
    let track = mixed.path(TRACK);
    let mut covers = TagEngine::read_covers(&track).unwrap();
    covers[0].description = "Another description".to_string();
    TagEngine::write_covers(&track, &covers).unwrap();
    let (answer, questions) = ask(&mut mixed.library, id, UndoMode::KeepChanged);
    assert_eq!(questions.len(), 2, "{questions:?}");
    let old = mixed.path("Песня.flac");
    assert_eq!(
        answer["kept"],
        json!([{ "path": key(&old), "field": "cover" }])
    );
    assert_eq!(sorted_list(&answer, "missing"), [key(&mixed.path(LRC))]);
    let now = TagEngine::read_covers(&old).unwrap();
    assert_eq!(now, covers);
}

// ---------------------------------------------------------------------------
// 10 and 11. What the answer does not leave out
// ---------------------------------------------------------------------------

#[test]
fn a_renamed_folder_that_is_gone_is_refused_with_the_answer_too() {
    let mut library = Library::open("others-open-folder");
    library.song("01.flac", None);
    let plan = library.app.preview_folder_rename("%title%", &[]).unwrap();
    let id = library.apply(&plan).id;
    let new = library.base.join("Seed Title");
    let elsewhere = library.base.join("Elsewhere");
    std::fs::rename(&new, &elsewhere).unwrap();
    let refused = run(&mut library.app, id, OTHERS).unwrap_err();
    assert_ne!(code(&refused), "error.plan.fileMissing");
    assert!(!new.exists() && !library.dir.exists());
    std::fs::rename(&elsewhere, &new).unwrap();
    // The batch is still there. A file missing in the folder is not named: the
    // step is the folder.
    let answer = undo_others(&mut library.app, id);
    assert_eq!(sorted_list(&answer, "missing"), [""; 0]);
    assert!(library.dir.join("01.flac").is_file());
}

/// One file is missing, and another one is there but cannot be reached.
#[cfg(unix)]
#[test]
fn a_file_without_permission_is_never_left_out() {
    let mut mixed = Mixed::open("others-permission");
    for name in [TAGGED, SORTED] {
        for gone in [None, Some(COVER)] {
            let id = mixed.apply();
            if let Some(gone) = gone {
                std::fs::remove_file(mixed.path(gone)).unwrap();
            }
            let before = mixed.library.tree();
            let path = mixed.path(name);
            let Some(shut) = Shut::new(path.parent().unwrap(), 0o000) else {
                return;
            };
            let refused = run(&mut mixed.library.app, id, OTHERS).unwrap_err();
            drop(shut);
            assert_eq!(code(&refused), "error.io", "{refused}");
            assert_tree_but(&mixed.library.tree(), &before, "Inbox", name);
            assert_eq!(history(&mixed.library.app)[0], id);
        }
    }
}

/// It is never named as missing. "Undo the untouched" leaves it as it is and names
/// it in `kept`: its audio is not the audio that it had after the batch (#1083,
/// criteria 1 and 2). The other answers refuse.
#[test]
fn a_damaged_file_is_never_left_out() {
    let mut library = Library::open("others-damaged");
    let (files, id) = renamed(&mut library, &["a.flac", "b.mp3", "c.flac"]);
    std::fs::remove_file(&files[0].1).unwrap();
    std::fs::write(&files[2].1, b"not audio").unwrap();
    let before = library.tree();
    let options = |mode| UndoOptions {
        mode,
        skip_missing: true,
    };
    for mode in [UndoMode::Strict, UndoMode::Overwrite] {
        let refused = run(&mut library.app, id, options(mode)).unwrap_err();
        assert_ne!(code(&refused), "error.plan.fileMissing");
        assert_tree(&library.tree(), &before, "refused");
        assert_eq!(history(&library.app), [id]);
    }

    let answer = run(&mut library.app, id, options(UndoMode::KeepChanged)).unwrap();
    assert_eq!(sorted_list(&answer, "missing"), [key(&files[0].1)]);
    let (damaged, other) = (&files[2].0, &files[1].0);
    assert_eq!(
        answer["kept"],
        json!([{ "path": key(damaged), "field": "artist" }])
    );
    // Both have their old names back, and nothing is written into the damaged one.
    let left: Vec<String> = library.tree().into_keys().collect();
    assert_eq!(left, ["b.mp3", "c.flac"]);
    assert_eq!(std::fs::read(damaged).unwrap(), b"not audio");
    assert_eq!(field(other, &TagField::Artist), None);
    assert_eq!(history(&library.app), [0i64; 0]);
    assert_eq!(library.app.redo_count(), 0);
}

// ---------------------------------------------------------------------------
// With #1076: an undo of the others that stopped part-way
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn an_undo_of_the_others_that_stopped_can_be_finished() {
    let mut mixed = Mixed::open("others-part-way");
    for folder in ["Sorted", "Copies"] {
        let id = mixed.apply();
        std::fs::remove_file(mixed.path(LRC)).unwrap();
        std::fs::remove_file(mixed.path(TAGGED)).unwrap();
        let gone = [LRC, TAGGED];
        let Some(shut) = Shut::folder(&mixed.path(folder)) else {
            return;
        };
        let failed = run(&mut mixed.library.app, id, OTHERS).unwrap_err();
        assert_eq!(code(&failed), "error.io");
        assert_eq!(history(&mixed.library.app)[0], id);
        let mut first = renamed_tracks(&failed);
        let on_disk = mixed.track_renames(&gone).into_iter();
        let on_disk: Pairs = on_disk
            .filter(|(new, _)| !Path::new(new).exists())
            .collect();
        assert_eq!(first, on_disk);
        drop(shut);

        let answer = undo_others(&mut mixed.library.app, id);
        first.extend(renamed_tracks(&answer));
        first.sort();
        assert_eq!(first, mixed.track_renames(&gone));
        assert_eq!(sorted_list(&answer, "missing"), mixed.missing(&gone));
        assert_tree(
            &mixed.library.tree(),
            &mixed.undone_without(&gone),
            "finished",
        );
    }
}
