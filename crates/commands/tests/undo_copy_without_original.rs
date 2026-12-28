//! #1080: the undo of a copy never removes the last file. A copy whose original
//! is no longer there stops the undo, and stays when the other files are undone.
//! The numbers in the comments are the acceptance criteria of the issue.
//!
//! What must be on the disk is not read from the undo under test: the files that
//! stay are the ones that the batch left, and the rest is what the undo of the
//! same batch leaves with every original in its place (`undo_harness`).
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
use tagrex_commands::{App, FileChangeDto, PlanDto};
use tagrex_core::model::TagField;
use tagrex_core::plan::{UndoMode, UndoOptions};
use undo_harness::*;

const STRICT: UndoOptions = UndoOptions {
    mode: UndoMode::Strict,
    skip_missing: false,
};
const OTHERS: UndoOptions = UndoOptions {
    mode: UndoMode::Strict,
    skip_missing: true,
};

/// The originals of the copies in `Mixed`.
const SOURCE: &str = "source.flac";
const SOURCE_LRC: &str = "source.lrc";

fn run(app: &mut App, id: i64, options: UndoOptions) -> Result<Value, Value> {
    app.undo_with_options(id, options, &mut |_| {})
        .map(|report| serde_json::to_value(report).unwrap())
        .map_err(answer)
}

/// The undo is refused over `original`, and nothing changed.
#[track_caller]
fn assert_refused(library: &mut Library, id: i64, original: &Path, context: &str) -> Value {
    let before = library.tree();
    let batches = history(&library.app);
    let redo = library.app.redo_count();
    let refused = match run(&mut library.app, id, STRICT) {
        Err(refused) => refused,
        Ok(done) => panic!("{context}: undone: {done}"),
    };
    assert_names_missing(&refused, original);
    let renamed = refused.get("renamed").unwrap_or(&Value::Null);
    assert!(renamed.is_null(), "{context}: nothing changed: {refused}");
    assert_tree(&library.tree(), &before, context);
    assert_eq!(history(&library.app), batches, "{context}");
    assert_eq!(library.app.redo_count(), redo, "{context}");
    refused
}

#[track_caller]
fn undo_others(app: &mut App, id: i64, context: &str) -> Value {
    run(app, id, OTHERS).unwrap_or_else(|refused| panic!("{context}: {refused}"))
}

fn asks_about_all(refused: &Value) -> bool {
    refused["message"]["args"].get("all").is_some()
}

/// A plan that copies each file to its second path, below the library, and sets
/// the artist of the copy. The files next to a track are copied with it.
fn copies(library: &Library, files: &[(&Path, &str)]) -> PlanDto {
    let paths: Vec<&Path> = files.iter().map(|(path, _)| *path).collect();
    let mut plan = artist_plan(&library.app, &paths, "Batch");
    for (path, mask) in files {
        let one = [path.to_path_buf()];
        let moved = library.app.preview_move(mask, &one, None, true, false);
        let copied = moved.unwrap().changes.remove(0);
        assert!(copied.copy);
        let change = plan
            .changes
            .iter_mut()
            .find(|change| change.path == key(path))
            .unwrap();
        *change = FileChangeDto {
            tag_changes: std::mem::take(&mut change.tag_changes),
            ..copied
        };
    }
    plan
}

/// The name of a file in a tree, as this system spells it.
fn native(name: &str) -> String {
    name.replace('/', std::path::MAIN_SEPARATOR_STR)
}

fn artist(path: &Path) -> Option<String> {
    field(path, &TagField::Artist)
}

/// `Mixed` after "Undo the others": without the originals `gone`, and with the
/// copies `stay` as the batch left them.
fn left_by(mixed: &Mixed, gone: &[&str], stay: &[&str]) -> Tree {
    let mut tree = mixed.undone.clone();
    for name in gone {
        tree.remove(&native(name)).unwrap();
    }
    for name in stay {
        tree.insert(native(name), mixed.applied[&native(name)].clone());
        tree.insert("Copies".to_string(), Entry::Folder);
    }
    tree
}

/// Which originals are gone, and which copies stay then (criteria 2 and 6).
const GONE: [(&[&str], &[&str]); 3] = [
    // The lyrics stay with the track, although their original is there.
    (&[SOURCE], &[COPY, COPY_LRC]),
    (&[SOURCE_LRC], &[COPY_LRC]),
    (&[SOURCE, SOURCE_LRC], &[COPY, COPY_LRC]),
];

// ---------------------------------------------------------------------------
// 1 and 3. Refused, and in full when the original is back
// ---------------------------------------------------------------------------

#[test]
fn an_undo_without_the_original_of_a_copy_changes_nothing() {
    let mut mixed = Mixed::open("copy-refused");
    for restart in [false, true] {
        for (gone, _) in GONE {
            let context = format!("{gone:?}, restart: {restart}");
            let id = mixed.apply();
            if restart {
                mixed.library.restart();
            }
            for name in gone {
                std::fs::remove_file(mixed.path(name)).unwrap();
            }
            // The track comes before the file next to it.
            let first = mixed.path(gone[0]);
            let refused = assert_refused(&mut mixed.library, id, &first, &context);
            // The rest of the batch can be undone, so this is not "all".
            assert!(!asks_about_all(&refused), "{refused}");
            assert_refused(&mut mixed.library, id, &first, &context);

            for name in gone {
                let Entry::File(bytes) = &mixed.original[*name] else {
                    panic!("a file");
                };
                std::fs::write(mixed.path(name), bytes).unwrap();
            }
            let done = run(&mut mixed.library.app, id, STRICT).unwrap();
            assert_tree(&mixed.library.tree(), &mixed.undone, &context);
            assert_eq!(done["missing"], json!([]), "{context}");
            assert_eq!(mixed.library.app.redo_count(), 1, "{context}");
        }
    }
}

/// Only the undo that was told to goes on without the original.
#[test]
fn no_mode_removes_the_last_copy() {
    let mut library = Library::open("copy-modes");
    let [a, b] = ["a.flac", "b.flac"].map(|name| library.song(name, None));
    let plan = copies(&library, &[(&a, "Copies/a"), (&b, "Copies/b")]);
    let id = library.apply(&plan).id;
    std::fs::remove_file(&b).unwrap();
    let before = library.tree();
    for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
        let refused = library.app.undo_with_mode(id, mode, &mut |_| {});
        let refused = refused.expect_err(&format!("{mode:?} removes the last copy"));
        assert_names_missing(&answer(refused), &b);
        assert_tree(&library.tree(), &before, "refused");
    }
    let refused = library.app.undo(id).unwrap_err();
    assert_names_missing(&answer(refused), &b);
    assert_tree(&library.tree(), &before, "refused");
}

/// The original went with its folder, or has a third name now.
#[test]
fn an_original_that_was_moved_away_is_not_there() {
    for whole_folder in [false, true] {
        let mut library = Library::open(&format!("copy-moved-{whole_folder}"));
        let source = library.song("Альбом/Песня.mp3", None);
        let plan = copies(&library, &[(&source, "Copies/Song")]);
        let id = library.apply(&plan).id;
        let (from, to) = if whole_folder {
            (source.parent().unwrap(), library.dir.join("Elsewhere"))
        } else {
            (source.as_path(), library.dir.join("Альбом/третий.mp3"))
        };
        std::fs::rename(from, &to).unwrap();
        assert_refused(&mut library, id, &source, "moved away");
        std::fs::rename(&to, from).unwrap();
        run(&mut library.app, id, STRICT).unwrap();
        let left: Vec<String> = library.tree().into_keys().collect();
        assert_eq!(left, ["Альбом", "Альбом/Песня.mp3"].map(native));
    }
}

/// "The first missing file" is the first one of the batch (#1078), whether a
/// file or the original of a copy is gone.
#[test]
fn the_first_of_both_kinds_is_named() {
    for copy_first in [true, false] {
        let mut library = Library::open(&format!("copy-first-{copy_first}"));
        let [source, tagged] = ["source.flac", "tagged.flac"].map(|name| library.song(name, None));
        library.song("other.flac", None);
        let mut plan = copies(&library, &[(&source, "Copies/source")]);
        let tags = artist_plan(&library.app, &[&tagged], "Batch").changes;
        let at = if copy_first { 1 } else { 0 };
        plan.changes.splice(at..at, tags);
        let id = library.apply(&plan).id;
        std::fs::remove_file(&source).unwrap();
        std::fs::remove_file(&tagged).unwrap();
        let first = if copy_first { &source } else { &tagged };
        assert_refused(&mut library, id, first, "both kinds");
        let done = undo_others(&mut library.app, id, "both kinds");
        assert_eq!(sorted_list(&done, "missing"), keys(&[&source, &tagged]));
        assert_eq!(
            artist(&library.dir.join("Copies/source.flac")).as_deref(),
            Some("Batch")
        );
    }
}

// ---------------------------------------------------------------------------
// 2, 6 and 9. "Undo the others"
// ---------------------------------------------------------------------------

#[test]
fn the_others_are_undone_and_the_last_copy_stays() {
    let mut mixed = Mixed::open("copy-others");
    for restart in [false, true] {
        for (gone, stay) in GONE {
            let context = format!("{gone:?}, restart: {restart}");
            let id = mixed.apply();
            for name in gone {
                std::fs::remove_file(mixed.path(name)).unwrap();
            }
            if restart {
                mixed.library.restart();
            }
            let done = undo_others(&mut mixed.library.app, id, &context);
            // The tree has the folder `Copies` too (criterion 9), and not the
            // folder `Sorted`, which the batch created and which is empty.
            let expected = left_by(&mixed, gone, stay);
            assert_tree(&mixed.library.tree(), &expected, &context);
            let originals: Vec<PathBuf> = gone.iter().map(|name| mixed.path(name)).collect();
            let originals: Vec<&Path> = originals.iter().map(PathBuf::as_path).collect();
            assert_eq!(sorted_list(&done, "missing"), keys(&originals), "{context}");
            assert_eq!(renamed_tracks(&done), mixed.track_renames(&[]));
            assert_eq!(done["kept"], json!([]));
            assert_eq!(history(&mixed.library.app), [0i64; 0]);
            assert_eq!(mixed.library.app.redo_count(), 0, "{context}");
        }
    }
}

/// Every format, with every second original gone and then the others. The copy
/// keeps the tags that the batch wrote into it, byte for byte.
#[test]
fn the_last_copy_of_every_format_stays() {
    let mut library = Library::open("copy-formats");
    let names: Vec<(PathBuf, String)> = ALL
        .iter()
        .map(|kind| {
            let ext = kind.extension();
            (
                library.dir.join(format!("song {ext}.{ext}")),
                format!("Copies/{ext}/song {ext}"),
            )
        })
        .collect();
    for odd in [0, 1] {
        for (path, _) in &names {
            put(path, &song_bytes(path, None));
        }
        let _ = std::fs::remove_dir_all(library.dir.join("Copies"));
        let files: Vec<(&Path, &str)> = names
            .iter()
            .map(|(path, mask)| (path.as_path(), mask.as_str()))
            .collect();
        let plan = copies(&library, &files);
        let id = library.apply(&plan).id;
        let mut expected = library.tree();
        let mut gone = Vec::new();
        for (n, (path, _)) in names.iter().enumerate() {
            let ext = key(Path::new(path.extension().unwrap()));
            let name = key(Path::new(path.file_name().unwrap()));
            if n % 2 == odd {
                std::fs::remove_file(path).unwrap();
                expected.remove(&native(&name)).unwrap();
                gone.push(path.as_path());
                let copy = library.dir.join(format!("Copies/{ext}/{name}"));
                assert_eq!(artist(&copy).as_deref(), Some("Batch"));
            } else {
                // The copy goes, and so does the folder that was made for it.
                let copy = format!("Copies/{ext}/{name}");
                expected.remove(&native(&copy)).unwrap();
                expected.remove(&native(&format!("Copies/{ext}"))).unwrap();
            }
        }
        let done = undo_others(&mut library.app, id, "formats");
        assert_tree(&library.tree(), &expected, "formats");
        assert_eq!(sorted_list(&done, "missing"), keys(&gone));
    }
}

/// The copy went to a folder outside the library, which only the batch knows
/// after a restart.
#[test]
fn a_copy_outside_the_library_stays() {
    let mut library = Library::open("copy-outside");
    let [one, two] = ["one.flac", "two.flac"].map(|name| library.song(name, None));
    let outside = library.base.join("outside");
    std::fs::create_dir(&outside).unwrap();
    let mut changes = Vec::new();
    let mut plan = None;
    for (path, mask) in [(&one, "New/one"), (&two, "Other/two")] {
        let source = std::slice::from_ref(path);
        let moved = library
            .app
            .preview_move(mask, source, Some(&outside), true, false)
            .unwrap();
        changes.extend(moved.changes.clone());
        plan = Some(moved);
    }
    let plan = PlanDto {
        changes,
        ..plan.unwrap()
    };
    let id = library.apply(&plan).id;
    let mut expected = tree(&outside);
    std::fs::remove_file(&one).unwrap();
    library.restart();
    assert_refused(&mut library, id, &one, "outside");
    assert_tree(&tree(&outside), &expected, "refused");
    let done = undo_others(&mut library.app, id, "outside");
    assert_eq!(sorted_list(&done, "missing"), keys(&[&one]));
    expected.remove(&native("Other/two.flac")).unwrap();
    expected.remove(&native("Other")).unwrap();
    assert_tree(&tree(&outside), &expected, "the last file");
    assert!(two.is_file());
}

/// The batch leaves the history: the older one can be undone, and what was
/// undone before cannot be redone.
#[test]
fn the_history_goes_on_after_the_copy_that_stays() {
    let mut library = Library::open("copy-history");
    let [source, other] = ["source.flac", "other.flac"].map(|name| library.song(name, None));
    let plan = artist_plan(&library.app, &[&other], "First");
    let first = library.apply(&plan).id;
    let plan = copies(&library, &[(&source, "Copies/a"), (&other, "Copies/b")]);
    let second = library.apply(&plan).id;
    let plan = artist_plan(&library.app, &[&other], "Third");
    let third = library.apply(&plan).id;
    library.app.undo(third).unwrap();
    std::fs::remove_file(&source).unwrap();

    assert_refused(&mut library, second, &source, "one undone before");
    assert_eq!(library.app.redo_count(), 1);
    undo_others(&mut library.app, second, "history");
    assert_eq!(history(&library.app), [first]);
    assert_eq!(library.app.redo_count(), 0);
    assert!(library.app.redo_with(&mut |_| {}).unwrap().is_none());
    let again = run(&mut library.app, second, OTHERS).unwrap_err();
    assert_eq!(code(&again), "error.journal", "no such batch");

    let copy = library.dir.join("Copies/a.flac");
    let bytes = std::fs::read(&copy).unwrap();
    run(&mut library.app, first, STRICT).unwrap();
    assert_eq!(artist(&other), None);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
}

/// A cue sheet and lyrics next to a track, in a folder below another one.
#[test]
fn every_file_next_to_the_track_stays_with_its_copy() {
    for gone in ["flac", "cue", "lrc"] {
        let mut library = Library::open(&format!("copy-sidecars-{gone}"));
        let source = library.song("Песня.flac", None);
        library.file("Песня.lrc", b"[00:01.00]Line\n");
        library.file("Песня.cue", b"FILE \"a\" WAVE\n");
        library.song("other.flac", None);
        let plan = copies(&library, &[(&source, "Copies/CD 1/Song")]);
        assert_eq!(plan.changes[0].sidecar_renames.len(), 2);
        let id = library.apply(&plan).id;
        let mut expected = library.tree();
        let original = source.with_extension(gone);
        std::fs::remove_file(&original).unwrap();
        expected.remove(&native(&format!("Песня.{gone}"))).unwrap();
        if gone != "flac" {
            // Only this file is the last one.
            for ext in ["flac", "cue", "lrc"].iter().filter(|ext| **ext != gone) {
                expected
                    .remove(&native(&format!("Copies/CD 1/Song.{ext}")))
                    .unwrap();
            }
        }
        let refused = assert_refused(&mut library, id, &original, gone);
        assert_eq!(asks_about_all(&refused), gone == "flac", "{refused}");
        let done = undo_others(&mut library.app, id, gone);
        assert_tree(&library.tree(), &expected, gone);
        assert_eq!(sorted_list(&done, "missing"), keys(&[&original]));
    }
}

// ---------------------------------------------------------------------------
// 4. What is at the path of the original
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn a_folder_or_a_link_to_the_copy_is_not_the_original() {
    use std::os::unix::fs::symlink;
    type Replace = fn(&Path, &Path);
    let cases: [(&str, Replace); 7] = [
        ("a folder", |path, _| std::fs::create_dir(path).unwrap()),
        ("a broken link", |path, _| {
            symlink("nothing here.flac", path).unwrap()
        }),
        ("a link to itself", |path, _| symlink(path, path).unwrap()),
        ("a link to a folder", |path, copy| {
            symlink(copy.parent().unwrap(), path).unwrap()
        }),
        ("a link to the copy", |path, copy| {
            symlink(copy, path).unwrap()
        }),
        ("a relative link to the copy", |path, copy| {
            let name = Path::new("../Copies").join(copy.file_name().unwrap());
            symlink(name, path).unwrap()
        }),
        ("a link to a link to the copy", |path, copy| {
            let between = path.with_file_name("between.flac");
            symlink(copy, &between).unwrap();
            symlink(between, path).unwrap()
        }),
    ];
    for (n, (what, replace)) in cases.into_iter().enumerate() {
        // The track, and then the lyrics next to it.
        for lyrics in [false, true] {
            let context = format!("{what}, lyrics: {lyrics}");
            let mut library = Library::open(&format!("copy-not-original-{n}-{lyrics}"));
            let source = library.song("In/source.flac", None);
            library.file("In/source.lrc", b"[00:01.00]Line\n");
            let other = library.song("In/other.flac", None);
            let plan = copies(
                &library,
                &[(&source, "Copies/source"), (&other, "Copies/other")],
            );
            let id = library.apply(&plan).id;
            let ext = if lyrics { "lrc" } else { "flac" };
            let original = source.with_extension(ext);
            let copy = library.dir.join("Copies/source").with_extension(ext);
            std::fs::remove_file(&original).unwrap();
            replace(&original, &copy);
            let mut expected = library.tree();
            assert_refused(&mut library, id, &original, &context);

            let done = undo_others(&mut library.app, id, &context);
            expected.remove(&native("Copies/other.flac")).unwrap();
            if lyrics {
                expected.remove(&native("Copies/source.flac")).unwrap();
            }
            assert_tree(&library.tree(), &expected, &context);
            assert_eq!(sorted_list(&done, "missing"), keys(&[&original]));
        }
    }
}

/// The folder of the original is a link to the folder of the copy now: the path
/// of the original leads to the copy, although no link has its name.
#[cfg(unix)]
#[test]
fn a_folder_that_links_to_the_copies_does_not_hold_the_original() {
    let mut library = Library::open("copy-linked-folder");
    let source = library.song("In/song.flac", None);
    let other = library.song("other.flac", None);
    let plan = copies(
        &library,
        &[(&source, "Copies/song"), (&other, "Rest/other")],
    );
    let id = library.apply(&plan).id;
    let folder = source.parent().unwrap();
    std::fs::remove_dir_all(folder).unwrap();
    std::os::unix::fs::symlink(library.dir.join("Copies"), folder).unwrap();
    let copy = library.dir.join("Copies/song.flac");
    let bytes = std::fs::read(&copy).unwrap();
    assert_refused(&mut library, id, &source, "a linked folder");
    let done = undo_others(&mut library.app, id, "a linked folder");
    assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
    assert!(!library.dir.join("Rest").exists());
}

/// A link that leads to another file than the copy is not in the list of the
/// criterion: the person moved the original and left a link to it.
#[cfg(unix)]
#[test]
fn a_link_to_the_moved_original_is_the_original() {
    let mut library = Library::open("copy-link-elsewhere");
    let source = library.song("source.flac", None);
    let plan = copies(&library, &[(&source, "Copies/source")]);
    let id = library.apply(&plan).id;
    let moved = library.dir.join("Archive/source.flac");
    std::fs::create_dir(moved.parent().unwrap()).unwrap();
    std::fs::rename(&source, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &source).unwrap();
    let mut expected = library.tree();
    expected.remove(&native("Copies/source.flac")).unwrap();
    expected.remove(&native("Copies")).unwrap();
    let done = run(&mut library.app, id, STRICT).unwrap();
    assert_tree(&library.tree(), &expected, "a link");
    assert_eq!(done["missing"], json!([]));
}

// ---------------------------------------------------------------------------
// 5, 7 and 10. The state of the copy and of the original
// ---------------------------------------------------------------------------

#[test]
fn a_copy_that_is_gone_does_not_need_its_original() {
    let mut mixed = Mixed::open("copy-both-gone");
    // The originals and copies that are gone. In the last case the copy of the
    // track does not stay, so the lyrics go with it: their original is there.
    let cases: [&[&str]; 3] = [
        &[SOURCE, SOURCE_LRC, COPY, COPY_LRC],
        &[SOURCE_LRC, COPY_LRC],
        &[SOURCE, COPY],
    ];
    for options in [STRICT, OTHERS] {
        for gone in cases {
            let context = format!("{gone:?} {options:?}");
            let id = mixed.apply();
            for name in gone {
                std::fs::remove_file(mixed.path(name)).unwrap();
            }
            let done = run(&mut mixed.library.app, id, options)
                .unwrap_or_else(|refused| panic!("{context}: {refused}"));
            let originals: Vec<&str> = gone
                .iter()
                .copied()
                .filter(|name| !name.starts_with("Copies"))
                .collect();
            let expected = left_by(&mixed, &originals, &[]);
            assert_tree(&mixed.library.tree(), &expected, &context);
            assert_eq!(done["missing"], json!([]), "{context}");
            assert_eq!(history(&mixed.library.app), [0i64; 0]);
        }
    }
}

/// The track is gone in both places, and of its lyrics only the copy is there.
#[test]
fn the_lyrics_are_named_when_their_track_is_gone_everywhere() {
    let mut mixed = Mixed::open("copy-only-lyrics");
    let id = mixed.apply();
    for name in [SOURCE, SOURCE_LRC, COPY] {
        std::fs::remove_file(mixed.path(name)).unwrap();
    }
    let lyrics = mixed.path(SOURCE_LRC);
    assert_refused(&mut mixed.library, id, &lyrics, "only the lyrics");
    let done = undo_others(&mut mixed.library.app, id, "only the lyrics");
    let expected = left_by(&mixed, &[SOURCE, SOURCE_LRC], &[COPY_LRC]);
    assert_tree(&mixed.library.tree(), &expected, "only the lyrics");
    assert_eq!(sorted_list(&done, "missing"), keys(&[&lyrics]));
}

/// The copy that stays was edited after the batch, and the lyrics next to it.
/// There is one question, and the later edit stays.
#[test]
fn a_later_edit_of_the_copy_that_stays_does_not_matter() {
    for (track, lyrics) in [(true, false), (false, true), (true, true)] {
        for restart in [false, true] {
            let context = format!("track {track}, lyrics {lyrics}, restart {restart}");
            let mut library = Library::open("copy-edited");
            let source = library.song("source.flac", None);
            library.file("source.lrc", b"[00:01.00]Line\n");
            let other = library.song("other.flac", None);
            let plan = copies(
                &library,
                &[(&source, "Copies/source"), (&other, "Rest/other")],
            );
            let id = library.apply(&plan).id;
            std::fs::remove_file(&source).unwrap();
            if track {
                let copy = library.dir.join("Copies/source.flac");
                edit_outside(&copy, TagField::Artist, "A later and longer artist");
            }
            if lyrics {
                library.file("Copies/source.lrc", b"[00:01.00]A later line\n");
            }
            if restart {
                library.restart();
            }
            let mut expected = library.tree();
            assert_refused(&mut library, id, &source, &context);
            let done = undo_others(&mut library.app, id, &context);
            expected.remove(&native("Rest/other.flac")).unwrap();
            expected.remove(&native("Rest")).unwrap();
            assert_tree(&library.tree(), &expected, &context);
            assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
            assert_eq!(done["kept"], json!([]), "{context}");
        }
    }
}

/// An original that was edited, or that cannot be written, is there.
#[test]
fn an_original_that_was_edited_is_still_there() {
    let mut library = Library::open("copy-original-edited");
    let source = library.song("source.flac", None);
    library.file("source.lrc", b"[00:01.00]Line\n");
    let plan = copies(&library, &[(&source, "Copies/source")]);
    let id = library.apply(&plan).id;
    edit_outside(&source, TagField::Artist, "A later and longer artist");
    library.file("source.lrc", b"[00:01.00]A later line\n");
    let mut permissions = std::fs::metadata(&source).unwrap().permissions();
    let before = permissions.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&source, permissions).unwrap();
    let mut expected = library.tree();
    let done = run(&mut library.app, id, STRICT);
    std::fs::set_permissions(&source, before).unwrap();
    let done = done.unwrap();
    for name in ["Copies/source.flac", "Copies/source.lrc", "Copies"] {
        expected.remove(&native(name)).unwrap();
    }
    assert_tree(&library.tree(), &expected, "edited");
    assert_eq!(done["missing"], json!([]));
    assert_eq!(library.app.redo_count(), 1);
}

// ---------------------------------------------------------------------------
// 8. Nothing to do at all
// ---------------------------------------------------------------------------

/// Two songs are copied and a third one gets an artist. `gone` are deleted after
/// the batch; `all` says if nothing is left that an undo could do.
#[test]
fn all_is_said_only_when_there_is_nothing_to_do() {
    let (a, b, tags) = ("a.flac", "b.flac", "tags.flac");
    let (copy_a, copy_b) = ("Copies/a.flac", "Copies/b.flac");
    let cases: [(&[&str], &[&str], bool); 8] = [
        // The files of the batch, what is gone, and "all".
        (&[a], &[a], true),
        (&[a, b], &[a, b], true),
        (&[a, b], &[a], false),
        (&[a, b], &[a, copy_b], true),
        (&[a, b], &[a, b, copy_b], true),
        (&[a, tags], &[a], false),
        (&[a, tags], &[a, tags], true),
        (&[a, tags], &[a, copy_a, tags], true),
    ];
    for (n, (names, gone, all)) in cases.into_iter().enumerate() {
        let context = format!("{names:?} without {gone:?}");
        let mut library = Library::open(&format!("copy-all-{n}"));
        library.song("not in the batch.flac", None);
        for name in names {
            library.song(name, None);
        }
        let path = |name: &str| library.dir.join(name);
        let (first, second) = (path(a), path(b));
        let mut files = vec![(first.as_path(), "Copies/a")];
        if names.contains(&b) {
            files.push((second.as_path(), "Copies/b"));
        }
        let mut plan = copies(&library, &files);
        if names.contains(&tags) {
            let more = artist_plan(&library.app, &[&path(tags)], "Batch");
            plan.changes.extend(more.changes);
        }
        for name in gone {
            assert!(names.contains(name) || name.starts_with("Copies"));
        }
        // The first file of the batch that the undo misses.
        let named = path(if gone.contains(&copy_a) { tags } else { a });
        // No copy stays in the folder of the batch then, and it may go.
        let folder = if gone.contains(&copy_a) { "Copies" } else { "" };
        let gone: Vec<PathBuf> = gone.iter().map(|name| path(name)).collect();
        let id = library.apply(&plan).id;
        for path in &gone {
            std::fs::remove_file(path).unwrap();
        }
        let refused = assert_refused(&mut library, id, &named, &context);
        assert_eq!(asks_about_all(&refused), all, "{context}: {refused}");
        if all {
            assert_eq!(refused["message"]["args"]["all"], "true");
            // The other answer takes the batch off the history, and no file.
            let before = library.tree();
            undo_others(&mut library.app, id, &context);
            assert_tree_but(&library.tree(), &before, folder, &context);
            assert_eq!(history(&library.app), [0i64; 0], "{context}");
            assert_eq!(library.app.redo_count(), 0, "{context}");
        }
    }
}

// ---------------------------------------------------------------------------
// With the other question, and with an undo that stops part-way
// ---------------------------------------------------------------------------

/// The original of a copy is gone, and another file was edited later.
#[test]
fn a_later_edit_of_another_file_is_a_second_question() {
    for mode in [UndoMode::KeepChanged, UndoMode::Overwrite] {
        let mut library = Library::open(&format!("copy-two-questions-{mode:?}"));
        let [source, tagged] = ["source.flac", "tagged.flac"].map(|name| library.song(name, None));
        let mut plan = copies(&library, &[(&source, "Copies/source")]);
        let more = artist_plan(&library.app, &[&tagged], "Batch");
        plan.changes.extend(more.changes);
        let id = library.apply(&plan).id;
        std::fs::remove_file(&source).unwrap();
        edit_outside(&tagged, TagField::Artist, "Later");
        let copy = library.dir.join("Copies/source.flac");
        let bytes = std::fs::read(&copy).unwrap();

        assert_refused(&mut library, id, &source, "the first question");
        let before = library.tree();
        let refused = run(&mut library.app, id, OTHERS).unwrap_err();
        assert_eq!(code(&refused), "error.plan.changedSinceApplied");
        assert_eq!(refused["message"]["args"]["path"], key(&tagged));
        assert_tree(&library.tree(), &before, "the second question");
        let options = UndoOptions {
            mode,
            skip_missing: true,
        };
        let done = run(&mut library.app, id, options).unwrap();
        assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
        let keeps = mode == UndoMode::KeepChanged;
        assert_eq!(done["kept"].as_array().unwrap().len(), usize::from(keeps));
        assert_eq!(artist(&tagged).as_deref(), keeps.then_some("Later"));
        assert_eq!(std::fs::read(&copy).unwrap(), bytes);
    }
}

/// "Undo the others" stops at a folder that does not let its files go. The copy
/// is there after both attempts.
#[cfg(unix)]
#[test]
fn the_copy_stays_through_an_undo_that_stopped() {
    let mut mixed = Mixed::open("copy-part-way");
    let id = mixed.apply();
    std::fs::remove_file(mixed.path(SOURCE)).unwrap();
    let Some(shut) = Shut::folder(&mixed.path("Sorted")) else {
        return;
    };
    let failed = run(&mut mixed.library.app, id, OTHERS).unwrap_err();
    assert_eq!(code(&failed), "error.io", "{failed}");
    assert_eq!(history(&mixed.library.app)[0], id);
    let now = mixed.library.tree();
    for name in [COPY, COPY_LRC] {
        assert_eq!(now.get(name), mixed.applied.get(name), "{name}");
    }
    drop(shut);
    let done = undo_others(&mut mixed.library.app, id, "the second attempt");
    let expected = left_by(&mixed, &[SOURCE], &[COPY, COPY_LRC]);
    assert_tree(&mixed.library.tree(), &expected, "finished");
    let source = mixed.path(SOURCE);
    assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
}
