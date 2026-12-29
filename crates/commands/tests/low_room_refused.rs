//! #1093, criteria 1 to 4, 8 and 10: a batch, an undo and a redo that write tags are
//! refused before they change anything when a disk has less room than they need. The
//! numbers in the names are the acceptance criteria of the issue.
//!
//! Needed are 16 MiB, plus the size of the largest file that the operation writes
//! tags into, plus the size of all new images that it writes.
//!
//! The tests on disk images are for macOS. On the other systems a file is longer
//! than the room of its disk (see `low_room`), so what it needs is not there.

mod audio_harness;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_harness;
#[path = "../../core/tests/low_room_writes/mod.rs"]
mod low_room_writes;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
use audio_harness::Format;
use low_room::*;
use low_room_harness::*;
use lyrics_fixture::Kind;
use serde_json::Value;
use tagrex_commands::{App, AppError, ErrorDto};
use tagrex_core::journal::{UndoJournal, VecJournal};
#[cfg(target_os = "macos")]
use tagrex_core::model::TagField;
use tagrex_core::model::{NoRoom, TagEngine, TagIoError, ROOM_TO_SPARE};
use tagrex_core::plan::{Executor, PlanError};
#[cfg(target_os = "macos")]
use undo_harness::answer;
use undo_harness::{code, history};

/// The error of an operation that was refused before it changed anything.
#[track_caller]
fn refusal(error: PlanError) -> NoRoom {
    match error {
        PlanError::TagIo(TagIoError::NoRoom(refused)) => refused,
        other => panic!("another error: {other:?}"),
    }
}

#[track_caller]
fn refusal_of<T: std::fmt::Debug>(result: Result<T, AppError>, context: &str) -> NoRoom {
    match result.expect_err(context) {
        AppError::Plan(error) => refusal(error),
        other => panic!("{context}: another error: {other:?}"),
    }
}

/// The refusal names a file on the disk or the disk, and both numbers.
#[track_caller]
fn assert_refusal(refused: &NoRoom, disk: &Path, needed: u64, room: u64) {
    assert_eq!(refused.needed, needed);
    let near = refused.free.abs_diff(room);
    assert!(near < 2 * MIB || !cfg!(target_os = "macos"), "{refused:?}");
    assert!(refused.free < refused.needed, "{refused:?}");
    let named = std::fs::canonicalize(&refused.path).unwrap();
    let disk = std::fs::canonicalize(disk).unwrap();
    assert!(named.starts_with(&disk), "{refused:?}, on {disk:?}");
}

#[test]
fn the_spare_room_is_16_mib() {
    assert_eq!(ROOM_TO_SPARE, 16 * 1024 * 1024);
}

// ---------------------------------------------------------------------------
// On every system: a file that is longer than the room
// ---------------------------------------------------------------------------

struct Long {
    small: Small,
    journal: Journal,
    long: PathBuf,
    other: PathBuf,
    len: u64,
}

impl Long {
    fn new(name: &str) -> Option<Self> {
        let small = Small::new(name);
        let song = low_room_writes::song(Kind::Flac);
        let other = small.dir.join("a.flac");
        let long = small.dir.join("Длинный файл.flac");
        std::fs::write(&other, &song).unwrap();
        std::fs::write(&long, &song).unwrap();
        let len = longer_than_the_room(&long)?;
        Some(Self {
            journal: Journal::new(name),
            small,
            long,
            other,
            len,
        })
    }

    fn open(&self) -> App {
        self.journal.open(&self.small.dir)
    }
}

#[test]
fn c1_c2_a_batch_with_a_file_that_is_longer_than_the_room_is_refused() {
    let Some(case) = Long::new("long-batch") else {
        return;
    };
    let mut app = case.open();
    let paths = [case.other.clone(), case.long.clone()];
    let before = paths.each_ref().map(|path| state(path));
    let plan = edits(&app, &paths, "title", "Новое название");
    let refused = refusal_of(app.apply(&plan), "a batch of two files");
    assert_refusal(
        &refused,
        &case.small.dir,
        ROOM_TO_SPARE + case.len,
        room(&case.long),
    );
    assert_eq!(paths.each_ref().map(|path| state(path)), before);
    assert_eq!(history(&app), [0i64; 0]);
    // The other file has the room that it needs, when the disk has 16 MiB.
    if room(&case.other) > ROOM_TO_SPARE + MIB {
        let plan = edits(&app, &paths[..1], "title", "Новое название");
        app.apply(&plan).unwrap();
        assert_eq!(state(&case.long), before[1]);
    }
}

/// Each sort of change of a FLAC.
#[test]
fn c1_a_write_into_a_file_that_is_longer_than_the_room_changes_nothing() {
    let Some(case) = Long::new("long-writes") else {
        return;
    };
    let before = state(&case.long);
    let mut wrong = Vec::new();
    for write in low_room_writes::writes() {
        if !write.name.starts_with("Flac") || write.action == low_room_writes::Action::NoImages {
            continue;
        }
        let change = write.action.change(&case.long);
        let images = change.cover_change.as_ref().map_or(0, |cover| {
            cover.new.iter().map(|image| image.data.len() as u64).sum()
        });
        let plan = low_room_writes::plan(vec![change]);
        let mut journal = VecJournal::new();
        let roots = std::slice::from_ref(&case.small.dir);
        match Executor::apply(&plan, &mut journal, roots) {
            Err(error) => {
                let refused = refusal(error);
                assert_eq!(refused.needed, ROOM_TO_SPARE + case.len + images);
            }
            Ok(_) => wrong.push(format!("{}: written", write.name)),
        }
        if state(&case.long) != before {
            wrong.push(format!("{}: the file changed", write.name));
            break;
        }
        assert!(journal.batches().unwrap().is_empty());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// 4: a rename and a move write no tags, and so do their undo and redo. A batch can
/// rename the long file and write tags into another one.
#[test]
fn c4_a_file_that_is_longer_than_the_room_can_be_renamed_and_moved() {
    let Some(case) = Long::new("long-rename") else {
        return;
    };
    let mut app = case.open();
    let long = std::slice::from_ref(&case.long);
    let start = std::fs::read(&case.other).unwrap();
    for plan in [
        app.preview_rename_file(&case.long, "Другое имя").unwrap(),
        app.preview_move("Папка/%title%", long, None, false, true)
            .unwrap(),
    ] {
        let target = PathBuf::from(plan.changes[0].rename_to.clone().unwrap());
        let id = app.apply(&plan).unwrap().id;
        assert!(target.is_file() && !case.long.exists());
        app.undo(id).unwrap();
        assert!(!target.exists());
        assert_eq!(std::fs::metadata(&case.long).unwrap().len(), case.len);
        let again = app.redo_with(&mut |_| {}).unwrap().unwrap();
        assert!(target.is_file());
        app.undo(again.id).unwrap();
        assert!(case.long.is_file());
    }
    if room(&case.other) > ROOM_TO_SPARE + MIB {
        let mut plan = edits(&app, std::slice::from_ref(&case.other), "title", "New");
        let rename = app.preview_rename_file(&case.long, "Другое имя").unwrap();
        plan.changes.extend(rename.changes);
        let id = app.apply(&plan).unwrap().id;
        assert!(std::fs::read(&case.other).unwrap() != start);
        app.undo(id).unwrap();
        assert!(case.long.is_file());
    }
}

/// 8: the room of a usual disk is stated, whatever the name of the file.
#[test]
fn c8_the_room_of_the_disk_of_a_file_is_stated() {
    let small = Small::new("stated");
    let long_name = format!("{}.flac", "Ж".repeat(100));
    let mut paths = vec![small.dir.join("a.flac"), small.dir.join(long_name)];
    std::fs::create_dir(small.dir.join("Папка с пробелом")).unwrap();
    paths.push(small.dir.join("Папка с пробелом").join("ё '\u{301}.mp3"));
    for path in &paths {
        std::fs::write(path, b"x").unwrap();
        for path in [path.clone(), std::fs::canonicalize(path).unwrap()] {
            let stated = TagEngine::free_room(&path).unwrap_or_else(|| panic!("none: {path:?}"));
            assert!(stated > 0, "{path:?}");
            if cfg!(target_os = "macos") {
                let near = stated.abs_diff(room(&path));
                assert!(near < MIB, "{stated} for {path:?}, not {}", room(&path));
            }
        }
    }
}

/// 8: a folder of the network. A Windows computer is one for itself.
#[cfg(windows)]
#[test]
fn c8_a_write_into_a_network_folder_works() {
    let small = Small::new("network");
    let local = std::env::temp_dir().join(small.dir.file_name().unwrap());
    let name = local.to_string_lossy().replacen(':', "$", 1);
    let folder = PathBuf::from(format!(r"\\localhost\{name}"));
    if !folder.is_dir() {
        eprintln!("skipped: this user has no network folder");
        return;
    }
    let path = folder.join("Песня.flac");
    std::fs::write(&path, low_room_writes::song(Kind::Flac)).unwrap();
    let journal = Journal::new("network");
    let mut app = journal.open(&folder);
    let plan = edits(&app, std::slice::from_ref(&path), "title", "New");
    let id = app.apply(&plan).unwrap().id;
    app.undo(id).unwrap();
}

// ---------------------------------------------------------------------------
// 10. The message
// ---------------------------------------------------------------------------

#[test]
fn c2_c10_the_interface_gets_a_code_and_the_numbers() {
    let path = PathBuf::from("Музыка").join("Песня.flac");
    let make = || {
        TagIoError::NoRoom(NoRoom {
            path: path.clone(),
            needed: 50 * MIB,
            free: 3 * MIB,
        })
    };
    let stopped = PlanError::UndoIncomplete {
        cause: Box::new(PlanError::TagIo(make())),
        renamed: Vec::new(),
        touched: Vec::new(),
    };
    // The usual message is that of a refusal before the first write. An undo that
    // stopped has changed files, so it has another one.
    let (refused, half_way) = ("error.noRoom", "error.noRoomUndo");
    for (error, expected, what) in [
        (AppError::TagIo(make()), refused, "a write"),
        (AppError::Plan(PlanError::TagIo(make())), refused, "a batch"),
        (AppError::Plan(stopped), half_way, "an undo that stopped"),
    ] {
        let answer = serde_json::to_value(ErrorDto::from(error)).unwrap();
        assert_message(&answer, expected, &path, what);
    }
}

#[track_caller]
fn assert_message(answer: &Value, expected: &str, path: &Path, what: &str) {
    assert_eq!(code(answer), expected, "{what}: {answer}");
    let args = answer["message"]["args"].as_object().unwrap();
    let names: Vec<&String> = args.keys().collect();
    assert_eq!(names, ["free", "needed", "path"], "{what}: {answer}");
    let path = path.to_string_lossy();
    assert_eq!(args["path"], *path, "{what}: {answer}");
    assert_ne!(args["needed"], args["free"], "{what}: {answer}");
    for name in ["needed", "free"] {
        let value = args[name].as_str().unwrap();
        assert!(
            value.contains(|c: char| c.is_ascii_digit()),
            "{what}: {answer}"
        );
    }
    // What a language without this message shows.
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains(&*path), "{what}: {text}");
}

// ---------------------------------------------------------------------------
// On disk images
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod images {
    use super::*;
    use crate::lyrics_harness::{key, Entry};
    use crate::undo_harness::{assert_tree, Shut, Tree};
    use tagrex_core::model::CoverKind;
    use tagrex_core::plan::{CoverChange, FileChange, UndoMode, UndoOptions};

    fn len(path: &Path) -> u64 {
        std::fs::metadata(path).unwrap().len()
    }

    /// A library with a file of 3 MiB between two of 2 MiB.
    struct Songs {
        disk: Disk,
        journal: Journal,
        app: App,
        paths: Vec<PathBuf>,
    }

    impl Songs {
        fn new(fs: Fs, name: &str) -> Self {
            let disk = Disk::new(fs, name);
            let paths = vec![
                disk.file("a.ape", &audio_of(Format::MonkeysAudio, 2 * MIB, 1)),
                disk.file("Песня.wav", &audio_of(Format::Wav, 3 * MIB, 1)),
                disk.file("c.mp3", &audio_of(Format::Mp3, 2 * MIB, 1)),
            ];
            let journal = Journal::new(name);
            let app = journal.open(&disk.dir);
            Self {
                disk,
                journal,
                app,
                paths,
            }
        }

        fn states(&self) -> Vec<(PathBuf, impl PartialEq + std::fmt::Debug)> {
            let paths = files(&self.disk.dir)
                .into_iter()
                .filter(|(_, entry)| matches!(entry, Entry::File(_)))
                .map(|(name, _)| self.disk.dir.join(name));
            paths.map(|path| (path.clone(), state(&path))).collect()
        }
    }

    /// 1: every sort of write in every format, with a room of 10 MiB.
    #[test]
    fn c1_every_write_is_refused_and_leaves_the_file_with_its_times() {
        let disk = Disk::new(Fs::Apfs, "every-write");
        let mut cases = Vec::new();
        for (n, write) in low_room_writes::writes().into_iter().enumerate() {
            let folder = disk.dir.join(n.to_string());
            std::fs::create_dir(&folder).unwrap();
            let path = folder.join(&write.file);
            std::fs::write(&path, &write.bytes).unwrap();
            let change = write.action.change(&path);
            let images: u64 = change
                .cover_change
                .iter()
                .flat_map(|cover| cover.new.iter().map(|image| image.data.len() as u64))
                .sum();
            let needed = ROOM_TO_SPARE + write.bytes.len() as u64 + images;
            cases.push((write, path, low_room_writes::plan(vec![change]), needed));
        }
        let room = disk.leave(10 * MIB);
        let mut wrong = Vec::new();
        for (write, path, plan, needed) in &cases {
            let before = state(path);
            let mut journal = VecJournal::new();
            let roots = std::slice::from_ref(&disk.dir);
            match Executor::apply(plan, &mut journal, roots) {
                Ok(_) => wrong.push(format!("{}: written", write.name)),
                Err(PlanError::TagIo(TagIoError::NoRoom(refused))) => {
                    // An undo of a block can write its images back, and which of
                    // the images of a block are new is not in the issue.
                    if write.action != low_room_writes::Action::NoImages
                        && refused.needed != *needed
                    {
                        wrong.push(format!("{}: {refused:?}, not {needed}", write.name));
                    }
                    assert_refusal(&refused, &disk.mount, refused.needed, room);
                }
                Err(error) => wrong.push(format!("{}: {error}", write.name)),
            }
            if state(path) != before {
                wrong.push(format!("{}: the file or its times changed", write.name));
            }
            assert!(journal.batches().unwrap().is_empty(), "{}", write.name);
        }
        assert!(
            wrong.is_empty(),
            "{} errors:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// 2: the needed room is that of the largest file, not of the first one and not
    /// of all together. This is so on every file system.
    #[test]
    fn c2_a_batch_needs_the_room_of_its_largest_file() {
        for fs in ALL_FS {
            let mut songs = Songs::new(fs, "largest");
            let largest = songs.paths.iter().map(|path| len(path)).max().unwrap();
            assert_eq!(largest, len(&songs.paths[1]));
            let needed = ROOM_TO_SPARE + largest;
            let plan = edits(&songs.app, &songs.paths, "title", "Новое название");

            let room = songs.disk.leave(needed - 3 * MIB / 4);
            let before = songs.states();
            let result = songs.app.apply(&plan);
            let AppError::Plan(error) = result.expect_err("too little room") else {
                panic!("{fs:?}");
            };
            let refused = refusal(error);
            assert_refusal(&refused, &songs.disk.mount, needed, room);
            assert!(songs.states() == before, "{fs:?}: a file changed");
            assert_eq!(history(&songs.app), [0i64; 0], "{fs:?}");

            // What the interface gets.
            let path = refused.path.clone();
            let error = AppError::Plan(PlanError::TagIo(TagIoError::NoRoom(refused)));
            assert_message(&answer(error), "error.noRoom", &path, "a batch");

            // With a little more than the needed room the same plan applies.
            songs.disk.leave(needed + 3 * MIB / 4);
            songs
                .app
                .apply(&plan)
                .unwrap_or_else(|error| panic!("{fs:?}: {error}"));
            assert_eq!(history(&songs.app).len(), 1, "{fs:?}");
        }
    }

    /// The new images count all together, and the other files of the plan do not.
    #[test]
    fn c1_the_new_images_need_room_too() {
        let songs = Songs::new(Fs::Apfs, "images");
        let image = |seed| low_room_writes::image(seed, 2 * MIB as usize, CoverKind::Front);
        let change = |path: &PathBuf, seed| FileChange {
            path: path.clone(),
            cover_change: Some(CoverChange {
                old: Vec::new(),
                new: vec![image(seed)],
            }),
            ..FileChange::default()
        };
        let plan = low_room_writes::plan(vec![
            change(&songs.paths[0], 1),
            FileChange {
                path: songs.paths[1].clone(),
                rename_to: Some(songs.disk.dir.join("Другое имя.wav")),
                ..FileChange::default()
            },
            change(&songs.paths[2], 2),
        ]);
        let largest = len(&songs.paths[0]).max(len(&songs.paths[2]));
        let images = 2 * image(1).data.len() as u64;
        let needed = ROOM_TO_SPARE + largest + images;
        let roots = std::slice::from_ref(&songs.disk.dir);
        let mut journal = VecJournal::new();

        let room = songs.disk.leave(needed - MIB);
        let before = songs.states();
        let refused = refusal(Executor::apply(&plan, &mut journal, roots).unwrap_err());
        assert_refusal(&refused, &songs.disk.mount, needed, room);
        assert!(songs.states() == before);
        assert!(journal.batches().unwrap().is_empty());

        songs.disk.leave(needed + MIB);
        let id = Executor::apply(&plan, &mut journal, roots).unwrap().id;
        songs.disk.leave(ROOM_TO_SPARE);
        let before = songs.states();
        refusal(Executor::undo(&mut journal, id, roots).unwrap_err());
        assert!(songs.states() == before);

        // The files have their images now. A batch that takes them out writes none,
        // and its undo writes them again.
        songs.disk.make_room();
        Executor::undo(&mut journal, id, roots).unwrap();
        assert!(songs.paths[1].is_file());
    }

    /// 3, with 2: an undo and a redo are refused in the same way, and work when
    /// there is room. A new session does not change it, nor what the person says
    /// about later edits.
    #[test]
    fn c3_an_undo_and_a_redo_are_refused_and_work_later() {
        let mut songs = Songs::new(Fs::Apfs, "undo-redo");
        let tree = |songs: &Songs| -> Tree { files(&songs.disk.dir) };
        // The files are what one apply and one undo made of them.
        let mut plan = edits(&songs.app, &songs.paths, "comment", "Новый комментарий");
        for change in &mut plan.changes {
            let path = PathBuf::from(&change.path);
            let name = format!("новое {}", path.file_name().unwrap().to_string_lossy());
            change.rename_to = Some(key(&path.with_file_name(name)));
        }
        let id = songs.app.apply(&plan).unwrap().id;
        songs.app.undo(id).unwrap();
        let original = tree(&songs);
        let id = songs.app.apply(&plan).unwrap().id;
        let applied = tree(&songs);
        assert_ne!(original.keys().next(), applied.keys().next());

        let largest = |songs: &Songs| {
            let sizes = songs.states().into_iter().map(|(path, _)| len(&path));
            sizes.max().unwrap()
        };
        let needed = ROOM_TO_SPARE + largest(&songs);
        let room = songs.disk.leave(needed - MIB);
        let before = songs.states();
        for session in 0..2 {
            for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
                for skip_missing in [false, true] {
                    let options = UndoOptions { mode, skip_missing };
                    let result = songs.app.undo_with_options(id, options, &mut |_| {});
                    let context = format!("{options:?}, session {session}");
                    let refused = refusal_of(result, &context);
                    assert_refusal(&refused, &songs.disk.mount, needed, room);
                    assert!(songs.states() == before, "{context}: a file changed");
                    assert_eq!(history(&songs.app), [id], "{context}");
                    assert_eq!(songs.app.redo_count(), 0, "{context}");
                }
            }
            songs.app = songs.journal.open(&songs.disk.dir);
        }
        songs.disk.make_room();
        songs.app.undo(id).unwrap();
        assert_tree(&tree(&songs), &original, "the undo with room");
        assert_eq!(history(&songs.app), [0i64; 0]);

        let needed = ROOM_TO_SPARE + largest(&songs);
        let room = songs.disk.leave(needed - MIB);
        let before = songs.states();
        for _ in 0..2 {
            let refused = refusal_of(songs.app.redo_with(&mut |_| {}), "a redo");
            assert_refusal(&refused, &songs.disk.mount, needed, room);
            assert!(songs.states() == before, "a redo: a file changed");
            assert_eq!(history(&songs.app), [0i64; 0]);
            assert_eq!(songs.app.redo_count(), 1);
        }
        songs.disk.make_room();
        let again = songs.app.redo_with(&mut |_| {}).unwrap().unwrap();
        assert_tree(&tree(&songs), &applied, "the redo with room");
        assert_eq!(history(&songs.app), [again.id]);
        assert_eq!(songs.app.redo_count(), 0);
    }

    /// 4: with much less room than a write needs, renames and moves work in both directions.
    #[test]
    fn c4_a_rename_and_a_move_need_no_room() {
        for fs in [Fs::Apfs, Fs::ExFat] {
            let mut songs = Songs::new(fs, "renames");
            songs.disk.leave(3 * MIB);
            let before = files(&songs.disk.dir);
            let app = &songs.app;
            for plan in [
                app.preview_rename("%title%-%filename%", &songs.paths).ok(),
                app.preview_move("Папка/%filename%", &songs.paths, None, false, true)
                    .ok(),
                app.preview_rename_file(&songs.paths[1], "Другое имя").ok(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            {
                assert!(!plan.changes.is_empty(), "{plan:?}");
                let id = songs.app.apply(&plan).unwrap().id;
                let applied = files(&songs.disk.dir);
                assert!(applied.keys().ne(before.keys()), "{fs:?}");
                songs.app.undo(id).unwrap();
                assert_tree(&files(&songs.disk.dir), &before, "undone");
                let again = songs.app.redo_with(&mut |_| {}).unwrap().unwrap();
                assert_tree(&files(&songs.disk.dir), &applied, "redone");
                songs.app.undo(again.id).unwrap();
            }
        }
    }

    /// "Each disk counts for itself": a batch over two disks.
    #[test]
    fn c2_each_disk_counts_for_itself() {
        let disk = Disk::new(Fs::Apfs, "two-first");
        let second = Disk::beside_another(Fs::ExFat, "two-second");
        let small = disk.file("a.mp3", &audio_of(Format::Mp3, MIB, 1));
        let large = second.file("b.wav", &audio_of(Format::Wav, 6 * MIB, 1));
        let roots = [disk.dir.clone(), second.dir.clone()];
        let fields = |path: &Path| low_room_writes::Action::Fields.change(path);
        let changes = || vec![fields(&small), fields(&large)];
        let plan = low_room_writes::plan;

        // Enough on each disk for its own file. The first one has not enough for
        // the file of the second one.
        disk.leave(ROOM_TO_SPARE + len(&small) + MIB);
        let mut journal = VecJournal::new();
        let id = Executor::apply(&plan(changes()), &mut journal, &roots)
            .unwrap()
            .id;
        Executor::undo(&mut journal, id, &roots).unwrap();

        // The second disk has too little: the file on the first one stays too.
        let needed = ROOM_TO_SPARE + len(&large);
        let room = second.leave(needed - MIB);
        let states = || [state(&small), state(&large)];
        for turned in [false, true] {
            let mut changes = changes();
            if turned {
                changes.reverse();
            }
            let before = states();
            let error = Executor::apply(&plan(changes), &mut journal, &roots).unwrap_err();
            assert_refusal(&refusal(error), &second.mount, needed, room);
            assert!(states() == before, "a file changed");
            assert!(journal.batches().unwrap().is_empty());
        }
        Executor::apply(&plan(vec![fields(&small)]), &mut journal, &roots).unwrap();
    }

    /// A file of another disk behind a link: the room is that of the file.
    #[test]
    fn c8_the_room_is_that_of_the_disk_of_the_file() {
        let disk = Disk::new(Fs::Apfs, "linked");
        let path = disk.file("a.mp3", &low_room_writes::song(Kind::Mp3));
        let own = Journal::new("linked");
        let link = own.0.join("link.mp3");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        for leave in [5 * MIB, 20 * MIB] {
            let room = disk.leave(leave);
            for path in [&path, &link] {
                let stated = TagEngine::free_room(path).unwrap();
                assert!(stated.abs_diff(room) < MIB, "{stated} for {path:?}");
            }
        }
        // The full disk states only what is really left.
        disk.make_room();
        disk.fill();
        assert!(TagEngine::free_room(&path).unwrap() < 3 * MIB);
    }

    /// A folder that states no size is not a full disk.
    #[test]
    fn c8_a_disk_without_a_size_states_no_room() {
        let home = Path::new("/System/Volumes/Data/home");
        if !home.is_dir() || room(home) != 0 {
            eprintln!("skipped: no such folder here");
            return;
        }
        assert_eq!(TagEngine::free_room(home), None);
    }

    /// 1 with a file that the user cannot write: whatever is said, nothing changes.
    #[test]
    fn c1_a_locked_file_on_a_full_disk_keeps_everything() {
        let mut songs = Songs::new(Fs::Apfs, "locked-file");
        let plan = edits(&songs.app, &songs.paths, "title", "New");
        songs.disk.leave(5 * MIB);
        let Some(_shut) = Shut::new(&songs.paths[1], 0o444) else {
            return;
        };
        let before = songs.states();
        assert!(songs.app.apply(&plan).is_err());
        assert!(songs.states() == before);
        assert_eq!(history(&songs.app), [0i64; 0]);
        let title = TagEngine::read(&songs.paths[2]).unwrap().tags;
        assert_eq!(title[&TagField::Title], "Seed Title");
    }
}
