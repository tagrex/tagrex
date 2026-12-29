//! #1093, criteria 2 and 3: the room gets too small while an undo runs. It stops, and
//! some files are undone already. So the message is another one than that of an undo
//! that was refused before it changed anything.
//!
//! The room is that of a disk image, which only macOS makes without administrator
//! rights.
#![cfg(target_os = "macos")]

mod audio_harness;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use audio_harness::Format;
use low_room::*;
use low_room_harness::*;
use lyrics_harness::key;
use serde_json::Value;
use tagrex_commands::{App, PlanDto};
use undo_harness::{answer, assert_tree, code, history, Tree};

/// Less than the 16 MiB that every write needs, and more than any file here has.
const TOO_LITTLE: u64 = 10 * MIB;

struct Songs {
    disk: Disk,
    /// Removed after the test.
    _journal: Journal,
    app: App,
    plan: PlanDto,
    original: Tree,
}

impl Songs {
    /// Four files and a batch for them. The files are what one apply and one undo of
    /// it made.
    fn new(fs: Fs, name: &str, renames: bool) -> Self {
        let disk = Disk::new(fs, name);
        let paths: Vec<PathBuf> = [
            ("a.flac", Format::Flac),
            ("b.m4a", Format::M4a),
            ("c.mp3", Format::Mp3),
            ("Песня.wav", Format::Wav),
        ]
        .into_iter()
        .map(|(name, format)| disk.file(name, &audio_of(format, MIB / 2, 1)))
        .collect();
        let journal = Journal::new(name);
        let mut app = journal.open(&disk.dir);
        let mut plan = edits(&app, &paths, "comment", "Новый комментарий");
        if renames {
            for change in &mut plan.changes {
                let path = PathBuf::from(&change.path);
                let name = format!("новое {}", path.file_name().unwrap().to_string_lossy());
                change.rename_to = Some(key(&path.with_file_name(name)));
            }
        }
        let id = app.apply(&plan).unwrap().id;
        app.undo(id).unwrap();
        let original = files(&disk.dir);
        Self {
            disk,
            _journal: journal,
            app,
            plan,
            original,
        }
    }
}

/// The message has this code, names a file on the disk or the disk, and has the
/// needed and the free room.
#[track_caller]
fn assert_message(answer: &Value, expected: &str, disk: &Path, context: &str) {
    assert_eq!(code(answer), expected, "{context}: {answer}");
    let args = answer["message"]["args"].as_object().unwrap();
    let names: Vec<&String> = args.keys().collect();
    assert_eq!(names, ["free", "needed", "path"], "{context}: {answer}");
    let path = args["path"].as_str().unwrap();
    let disk = std::fs::canonicalize(disk).unwrap();
    assert!(Path::new(path).starts_with(disk), "{context}: {answer}");
    for name in ["needed", "free"] {
        let value = args[name].as_str().unwrap();
        let has_digits = value.contains(|c: char| c.is_ascii_digit());
        assert!(has_digits, "{context}: {answer}");
    }
    assert_ne!(args["needed"], args["free"], "{context}: {answer}");
    // What a language without this message shows.
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains(path), "{context}: {text}");
}

#[test]
fn c2_c3_an_undo_that_stops_half_way_says_so_and_can_be_repeated() {
    for renames in [false, true] {
        let mut songs = Songs::new(Fs::Apfs, "undo-stops", renames);
        let count = songs.plan.changes.len();
        for at in [1, count - 1] {
            let context = format!("renames: {renames}, before file {at}");
            songs.disk.make_room();
            let id = songs.app.apply(&songs.plan).unwrap().id;
            let applied = files(&songs.disk.dir);

            let (mut stopped, disk) = (false, &songs.disk);
            let result = songs.app.undo_with(id, &mut |progress| {
                // The writes are the last steps of the undo, one for each file.
                if !stopped && progress.done + count == progress.total + at {
                    stopped = true;
                    disk.leave(TOO_LITTLE);
                }
            });
            assert!(stopped, "{context}: the undo did not get there");
            let answer = answer(result.map(drop).expect_err(&context));
            let now = files(&songs.disk.dir);
            assert!(now != applied, "{context}: no file was undone");
            assert!(now != songs.original, "{context}: all files were undone");
            assert_message(&answer, "error.noRoomUndo", &songs.disk.mount, &context);
            assert_eq!(history(&songs.app), [id], "{context}");
            assert_eq!(songs.app.redo_count(), 0, "{context}");

            songs.disk.make_room();
            if let Err(error) = songs.app.undo(id) {
                panic!("{context}, the undo with room: {error}");
            }
            assert_tree(&files(&songs.disk.dir), &songs.original, &context);
            assert_eq!(history(&songs.app), [0i64; 0], "{context}");
        }
    }
}

/// An undo and a redo that are refused before their first write, and a redo that stops
/// and puts all files back, left all files as they were: they have the usual message.
///
/// A redo on APFS that stops after its first file is not one of them, see the next test.
#[test]
fn c2_c3_what_changed_nothing_has_the_usual_message() {
    for fs in [Fs::Apfs, Fs::HfsPlus] {
        let mut songs = Songs::new(fs, "redo-stops", false);
        let count = songs.plan.changes.len();
        let id = songs.app.apply(&songs.plan).unwrap().id;
        let applied = files(&songs.disk.dir);
        songs.disk.leave(TOO_LITTLE);
        let context = format!("{fs:?}, a refused undo");
        let error = answer(songs.app.undo(id).map(drop).unwrap_err());
        assert_message(&error, "error.noRoom", &songs.disk.mount, &context);
        assert_tree(&files(&songs.disk.dir), &applied, &context);
        assert_eq!(history(&songs.app), [id], "{context}");

        songs.disk.make_room();
        songs.app.undo(id).unwrap();
        // `None` is before the check of the redo. HFS+ has no files that share their
        // blocks, so the files that were written come back there (criterion 7).
        let stops: &[Option<usize>] = match fs {
            Fs::Apfs => &[None, Some(0)],
            _ => &[None, Some(0), Some(2)],
        };
        for &at in stops {
            let context = format!("{fs:?}, a redo, too little room before file {at:?}");
            if at.is_none() {
                songs.disk.leave(TOO_LITTLE);
            } else {
                songs.disk.make_room();
            }
            let (mut stopped, disk) = (false, &songs.disk);
            let result = songs.app.redo_with(&mut |progress| {
                if !stopped && at.is_some_and(|at| progress.done == count + at) {
                    stopped = true;
                    disk.leave(TOO_LITTLE);
                }
            });
            assert_eq!(stopped, at.is_some(), "{context}");
            let error = answer(result.map(drop).expect_err(&context));
            assert_message(&error, "error.noRoom", &songs.disk.mount, &context);
            assert_tree(&files(&songs.disk.dir), &songs.original, &context);
            assert_eq!(history(&songs.app), [0i64; 0], "{context}");
            assert_eq!(songs.app.redo_count(), 1, "{context}");
        }

        songs.disk.make_room();
        songs.app.redo_with(&mut |_| {}).unwrap().unwrap();
        let context = format!("{fs:?}, the redo with room");
        assert_tree(&files(&songs.disk.dir), &applied, &context);
    }
}

/// Criterion 7 for a redo, which writes like an apply: on APFS, with less room than
/// 16 MiB and 6 times the size of a file, the files that it wrote are not touched. The
/// message says so, the batch is in the history, and its undo gives the old bytes.
#[test]
fn c7_a_redo_on_apfs_that_stops_half_way_keeps_its_complete_files() {
    let mut songs = Songs::new(Fs::Apfs, "redo-half-way", false);
    let changes = &songs.plan.changes;
    let count = changes.len();
    let names: Vec<String> = changes
        .iter()
        .map(|change| {
            let name = Path::new(&change.path).file_name().unwrap();
            name.to_string_lossy().into_owned()
        })
        .collect();
    let id = songs.app.apply(&songs.plan).unwrap().id;
    let applied = files(&songs.disk.dir);
    songs.app.undo(id).unwrap();
    for at in [1, 2, count - 1] {
        let context = format!("before file {at}");
        songs.disk.make_room();
        let (mut stopped, disk) = (false, &songs.disk);
        let result = songs.app.redo_with(&mut |progress| {
            if !stopped && progress.done == count + at {
                stopped = true;
                disk.leave(TOO_LITTLE);
            }
        });
        assert!(stopped, "{context}: the redo did not get there");
        let error = answer(result.map(drop).expect_err(&context));
        let expected = "error.plan.rollbackIncomplete";
        assert_eq!(code(&error), expected, "{context}: {error}");
        let mut half = songs.original.clone();
        for name in &names[..at] {
            half.insert(name.clone(), applied[name].clone());
        }
        assert_tree(&files(&songs.disk.dir), &half, &context);
        songs.disk.reconnect();
        let after = format!("{context}, after a reconnect");
        assert_tree(&files(&songs.disk.dir), &half, &after);

        let batches = history(&songs.app);
        assert_eq!(batches.len(), 1, "{context}");
        songs.disk.make_room();
        songs.app.undo(batches[0]).unwrap();
        let after = format!("{context}, the undo with room");
        assert_tree(&files(&songs.disk.dir), &songs.original, &after);
        assert_eq!(history(&songs.app), [0i64; 0], "{context}");
    }
    songs.app.redo_with(&mut |_| {}).unwrap().unwrap();
    assert_tree(&files(&songs.disk.dir), &applied, "the redo with room");
}
