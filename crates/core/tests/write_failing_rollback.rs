//! #1093, criteria 6 and 7: errors while a batch is rolled back. The way to make the
//! system calls fail is that of `write_failing_steps.rs`.
//!
//! A file that the batch has written completely has, after the rollback, its old bytes
//! again or exactly the bytes that the batch gave it. In the second case the error is
//! `RollbackIncomplete`, the batch stays, and its undo gives the old bytes when the
//! disk works again.
//!
//! The last file of each batch here cannot be written, because it is read-only. So the
//! batch stops there, after it wrote the others.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod failing_calls;
mod low_room_writes;
mod lyrics_fixture;
mod mka_fixture;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use failing_calls::calls::{self, Fault, Then};
use failing_calls::*;
use low_room_writes::*;
use lyrics_fixture::{ape_tag, id3_frame, id3_tag, id3v1, mpeg_audio, text_utf16, Kind};
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{TagBlockKind, TagEngine, TagField};
use tagrex_core::plan::{Executor, FileChange, PlanError};

/// A file that nobody can write, until this is dropped.
struct Locked<'a>(&'a Path);

impl<'a> Locked<'a> {
    /// `None` for a user who can write each file (root).
    fn new(path: &'a Path) -> Option<Self> {
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o444)).unwrap();
        let locked = Self(path);
        let opened = std::fs::File::options().write(true).open(path);
        opened.is_err().then_some(locked)
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.0, PermissionsExt::from_mode(0o644));
    }
}

fn locked_change(path: &Path) -> FileChange {
    Action::Block(TagBlockKind::VorbisComments).change(path)
}

/// What the error and the journal have to say, when some files still have the bytes of
/// the batch (`kept`), or none.
fn check_answer(error: &PlanError, batches: usize, kept: bool) -> Option<String> {
    let incomplete = matches!(error, PlanError::RollbackIncomplete { .. });
    if kept && !incomplete {
        return Some(format!("a file has the bytes of the batch, but: {error}"));
    }
    (batches != usize::from(incomplete)).then(|| format!("{batches} batches, but: {error}"))
}

// ---------------------------------------------------------------------------
// One file and an error that passes
// ---------------------------------------------------------------------------

/// One step of the rollback fails, and nothing works for 700 ms after it.
#[test]
fn c6_c7_an_error_that_passes_in_a_rollback_gives_old_or_new_bytes() {
    all_at_once(writes(), |write| {
        let batch = Batch::new(write);
        let mut wrong = Vec::new();
        // The second file of `Batch` has the faults and comes first here.
        let plan = plan(vec![
            batch.write.action.change(&batch.path),
            locked_change(&batch.first),
        ]);
        let roots = std::slice::from_ref(&batch.folder.0);
        let run = |fault: Fault| {
            batch.put(&batch.original);
            let mut journal = VecJournal::new();
            let locked = Locked::new(&batch.first)?;
            let (result, calls, failed) = calls::with(&batch.path, fault, || {
                Executor::apply(&plan, &mut journal, roots).map(drop)
            });
            drop(locked);
            let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
            Some((result, steps.count(), failed, journal))
        };
        let Some((result, all, ..)) = run(Fault::None) else {
            eprintln!("skipped: this user can write a read-only file");
            return wrong;
        };
        let mut add = |what: String| wrong.push(format!("{}: {what}", batch.write.name));
        if result.is_ok() || all <= batch.steps {
            add(format!("no rollback: {result:?}, {all} steps"));
            return wrong;
        }
        if !batch.is_undone() {
            add("a rollback without a fault gives other bytes".to_string());
        }
        for step in some_steps(all - batch.steps) {
            let then = Then::AllFor(Duration::from_millis(700));
            let fault = Fault::Step(batch.steps + step, then);
            let mut add = |what: String| add(format!("step {step} of the rollback: {what}"));
            let (result, _, failed, mut journal) = run(fault).unwrap();
            if !failed {
                add("no call failed".to_string());
            }
            let Err(error) = result else {
                add("a success".to_string());
                continue;
            };
            let now = batch.bytes();
            let undone = batch.is_undone();
            let kept = batch.same(&now, &[now[0].clone(), batch.applied[1].clone()]);
            if now[0] != batch.original[0] {
                add("the read-only file has other bytes".to_string());
            }
            if !undone && !kept {
                add(format!(
                    "{error}, and the file has {} (as before), {} (as the batch wrote it)",
                    difference(&batch.original[1], &now[1]),
                    difference(&batch.applied[1], &now[1])
                ));
            }
            let batches = journal.batches().unwrap().len();
            if let Some(what) = check_answer(&error, batches, !undone) {
                add(what);
            }
            if batches == 0 {
                continue;
            }
            if let Err(again) = batch.undo(&mut journal) {
                add(format!("{error}, and its undo: {again}"));
            } else if !batch.is_undone() {
                let now = batch.bytes();
                add(format!(
                    "after the undo {}",
                    difference(&batch.original[1], &now[1])
                ));
            }
        }
        wrong
    });
}

// ---------------------------------------------------------------------------
// One file with three tags, and a step that fails once
// ---------------------------------------------------------------------------

/// The title, the artist and the comment of a tag. Empty ones are not in it.
type Values = [&'static str; 3];

const THREE_TAGS: [TagBlockKind; 3] = [TagBlockKind::Id3v2, TagBlockKind::Ape, TagBlockKind::Id3v1];

/// An MP3 with these values in its ID3v2, its APE and its ID3v1 tag.
fn mp3_with_three_tags([v2, ape, v1]: [Values; 3]) -> Vec<u8> {
    let frames: Vec<_> = [b"TIT2", b"TPE1", b"COMM"]
        .into_iter()
        .zip(v2)
        .filter(|(_, value)| !value.is_empty())
        .map(|(id, value)| {
            let mut body = text_utf16(value);
            if id == b"COMM" {
                // The language, and an empty description in UTF-16.
                let start = b"eng\xFF\xFE\0\0";
                body.splice(1..1, start.iter().copied());
            }
            id3_frame(4, id, &body)
        })
        .collect();
    let items: Vec<_> = ["Title", "Artist", "Comment"]
        .into_iter()
        .zip(ape)
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (key.to_string(), value.as_bytes().to_vec(), 0))
        .collect();
    let mut last = id3v1(v1[0], v1[1]);
    last[97..97 + v1[2].len()].copy_from_slice(v1[2].as_bytes());
    [id3_tag(4, &frames), mpeg_audio(), ape_tag(&items), last].concat()
}

/// What is not as in `mp3_with_three_tags(values)`: a value of a tag, or the audio.
fn other_values(path: &Path, values: [Values; 3]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (kind, expected) in THREE_TAGS.into_iter().zip(values) {
        let block = TagEngine::read_block(path, kind);
        let Ok(Some(block)) = block else {
            wrong.push(format!("{}: {block:?}", kind.name()));
            continue;
        };
        for (field, expected) in [TagField::Title, TagField::Artist, TagField::Comment]
            .into_iter()
            .zip(expected)
        {
            let now = block.tags.get(&field).map_or("", String::as_str);
            if now != expected {
                let now: String = now.chars().take(40).collect();
                let name = kind.name();
                wrong.push(format!("{name}, {field:?}: {now:?}, not {expected:?}"));
            }
        }
    }
    let audio = mpeg_audio();
    let bytes = std::fs::read(path).unwrap();
    if !bytes.windows(audio.len()).any(|part| part == audio) {
        wrong.push("not all of the audio".to_string());
    }
    wrong
}

/// Each step of the rollback fails once, and everything works again after it. When the
/// message does not say that something is not back, each tag has its own old values.
#[test]
fn c6_c7_a_step_that_fails_once_leaves_no_new_value_in_one_of_three_tags() {
    let cases = [
        // Each tag with values of its own.
        [
            ["Первое название", "Первый артист", "Первый комментарий"],
            ["Second title", "Second artist", "Second comment"],
            ["Third title", "Third artist", "Third comment"],
        ],
        // The batch adds the comment to each tag, so its undo has to remove it.
        [
            ["Первое название", "Первый артист", ""],
            ["Second title", "Second artist", ""],
            ["Third title", "Third artist", ""],
        ],
        // The same values in all tags.
        [["Title", "Artist", "Comment"]; 3],
        // One tag has not what the others have.
        [
            ["", "Первый артист", "Первый комментарий"],
            ["Second title", "", ""],
            ["Third title", "", "Third comment"],
        ],
    ];
    let folder = Folder::new("three-tags");
    let next = folder.file("locked.flac", &song(Kind::Flac));
    let next_bytes = std::fs::read(&next).unwrap();
    let roots = std::slice::from_ref(&folder.0);
    let mut wrong = Vec::new();
    let mut incomplete = 0;
    for (n, values) in cases.into_iter().enumerate() {
        let bytes = mp3_with_three_tags(values);
        let path = folder.file(&format!("Песня {n}.mp3"), &bytes);
        assert_eq!(other_values(&path, values), Vec::<String>::new());
        let change = Action::Fields.change(&path);
        let steps = |calls: Vec<calls::Call>| {
            let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
            steps.count()
        };
        // A batch that works, for its bytes and the number of its steps.
        let alone = plan(vec![change.clone()]);
        let (done, calls, _) = calls::with(&path, Fault::None, || {
            Executor::apply(&alone, &mut VecJournal::new(), roots).map(drop)
        });
        done.unwrap();
        let of_apply = steps(calls);
        let applied = std::fs::read(&path).unwrap();
        // Each tag gets the new title. (An ID3v1 tag has no Cyrillic letters then.)
        for (kind, [old, ..]) in THREE_TAGS.into_iter().zip(values) {
            let block = TagEngine::read_block(&path, kind).unwrap().unwrap();
            let title = block.tags.get(&TagField::Title).unwrap();
            assert_ne!(title, old, "{}", kind.name());
        }

        let plan = plan(vec![change, locked_change(&next)]);
        let run = |fault: Fault| {
            std::fs::write(&path, &bytes).unwrap();
            std::fs::write(&next, &next_bytes).unwrap();
            let mut journal = VecJournal::new();
            let locked = Locked::new(&next)?;
            let (result, calls, failed) = calls::with(&path, fault, || {
                Executor::apply(&plan, &mut journal, roots).map(drop)
            });
            drop(locked);
            Some((result, steps(calls), failed, journal))
        };
        let Some((_, all, ..)) = run(Fault::None) else {
            eprintln!("skipped: this user can write a read-only file");
            return;
        };
        assert!(all > of_apply, "a rollback writes");
        // The first one is without a fault.
        for step in std::iter::once(None).chain((0..all - of_apply).map(Some)) {
            let fault = step.map_or(Fault::None, |step| {
                Fault::Step(of_apply + step, Then::Works)
            });
            let mut add = |what: String| wrong.push(format!("file {n}, step {step:?}: {what}"));
            let (result, _, failed, mut journal) = run(fault).unwrap();
            if failed != step.is_some() {
                add(format!("a call failed: {failed}"));
            }
            let Err(error) = result else {
                add("a success".to_string());
                continue;
            };
            let other = other_values(&path, values);
            let kept = std::fs::read(&path).unwrap() == applied;
            if !other.is_empty() && !kept {
                add(format!("{error}, and the file has {other:?}"));
            }
            let batches = journal.batches().unwrap();
            if let Some(what) = check_answer(&error, batches.len(), !other.is_empty()) {
                add(what);
            }
            if std::fs::read(&next).unwrap() != next_bytes {
                add("the read-only file has other bytes".to_string());
            }
            let Some(batch) = batches.first() else {
                continue;
            };
            incomplete += 1;
            if step.is_none() {
                add(format!("without a fault: {error}"));
            }
            if let Err(again) = Executor::undo(&mut journal, batch.id, roots) {
                add(format!("the undo: {again}"));
            }
            let other = other_values(&path, values);
            if !other.is_empty() {
                add(format!("after the undo the file has {other:?}"));
            }
        }
    }
    println!("{incomplete} rollbacks were not complete");
    assert_none(&wrong);
}

// ---------------------------------------------------------------------------
// Many files and a dead disk
// ---------------------------------------------------------------------------

/// Files of all formats, `count` in number, and a last one that is read-only. When
/// that one stops the batch, nothing works any more for the others. Gives the time of
/// the apply, or `None` for a user who can write each file.
fn time_of_a_rollback_on_a_dead_disk(count: usize, wrong: &mut Vec<String>) -> Option<Duration> {
    let folder = Folder::new(&format!("dead-rollback-{count}"));
    let kinds = |write: &Write| matches!(write.action, Action::Fields | Action::Images);
    let some: Vec<Write> = writes().into_iter().filter(kinds).collect();
    let files: Vec<(&Write, PathBuf)> = (0..count)
        .map(|n| {
            let write = &some[n % some.len()];
            (
                write,
                folder.file(&format!("{n:02} {}", write.file), &write.bytes),
            )
        })
        .collect();
    let locked = folder.file("locked.flac", &song(Kind::Flac));
    let roots = std::slice::from_ref(&folder.0);
    let read = || -> Vec<Vec<u8>> {
        let paths = files.iter().map(|(_, path)| path);
        paths.map(|path| std::fs::read(path).unwrap()).collect()
    };
    let changes = || -> Vec<FileChange> {
        let changes = files.iter().map(|(write, path)| write.action.change(path));
        changes.collect()
    };

    // The files are what one apply and one undo made of them, as in `Batch`.
    let mut journal = VecJournal::new();
    let id = Executor::apply(&plan(changes()), &mut journal, roots)
        .unwrap()
        .id;
    Executor::undo(&mut journal, id, roots).unwrap();
    let original = read();
    let good = changes();
    let faults: Vec<_> = files
        .iter()
        .map(|(_, path)| (path.as_path(), Fault::None))
        .collect();
    let (id, steps) = calls::with_each(&faults, || {
        Executor::apply(&plan(good.clone()), &mut journal, roots)
            .unwrap()
            .id
    });
    let applied = read();
    Executor::undo(&mut journal, id, roots).unwrap();
    for ((_, path), bytes) in files.iter().zip(&original) {
        std::fs::write(path, bytes).unwrap();
    }

    let mut changes = good;
    changes.push(locked_change(&locked));
    let lock = Locked::new(&locked)?;
    // From the first step after those of the apply on.
    let faults: Vec<_> = files
        .iter()
        .zip(&steps)
        .map(|((_, path), (steps, _))| (path.as_path(), Fault::Step(*steps, Then::Nothing)))
        .collect();
    let started = Instant::now();
    let (result, calls) = calls::with_each(&faults, || {
        Executor::apply(&plan(changes), &mut journal, roots).map(drop)
    });
    let time = started.elapsed();
    drop(lock);

    let mut add = |what: String| wrong.push(format!("{count} files: {what}"));
    if !calls.iter().any(|(_, failed)| *failed) {
        add("no call failed".to_string());
    }
    let Err(error) = result else {
        add("a success".to_string());
        return Some(time);
    };
    let is = |n: usize, now: &[u8], one: &[u8]| {
        let (write, _) = files[n];
        // The images of an MKA get new numbers with each write, of 8 bytes each.
        let differ = now.iter().zip(one).filter(|(a, b)| a != b).count();
        now.len() == one.len() && differ <= if write.file.ends_with("mka") { 16 } else { 0 }
    };
    let now = read();
    let mut kept = 0;
    for (n, now) in now.iter().enumerate() {
        if is(n, now, &original[n]) {
            continue;
        }
        kept += 1;
        if !is(n, now, &applied[n]) {
            add(format!(
                "file {n}, {}: {} (as before), {} (as the batch wrote it)",
                files[n].0.name,
                difference(&original[n], now),
                difference(&applied[n], now)
            ));
        }
    }
    let batches = journal.batches().unwrap();
    if let Some(what) = check_answer(&error, batches.len(), kept > 0) {
        add(what);
    }
    if let Some(batch) = batches.first() {
        if let Err(error) = Executor::undo(&mut journal, batch.id, roots) {
            add(format!("the undo: {error}"));
        }
        let now = read();
        for n in 0..count {
            if !is(n, &now[n], &original[n]) {
                let difference = difference(&original[n], &now[n]);
                add(format!(
                    "file {n}, {}, after the undo {difference}",
                    files[n].0.name
                ));
            }
        }
    }
    println!("{count} files: {time:?}, {kept} have the bytes of the batch");
    Some(time)
}

#[test]
fn c6_c7_a_dead_disk_does_not_hold_up_the_rollback_of_many_files() {
    let mut wrong = Vec::new();
    let mut times = Vec::new();
    for count in [30, 60] {
        let Some(time) = time_of_a_rollback_on_a_dead_disk(count, &mut wrong) else {
            eprintln!("skipped: this user can write a read-only file");
            return;
        };
        if time > Duration::from_secs(30) {
            wrong.push(format!("{count} files take {time:?}"));
        }
        times.push(time);
    }
    // One file more must not wait for a time of its own.
    if times[1] > times[0] + Duration::from_secs(5) {
        wrong.push(format!(
            "the time grows with the number of files: {times:?}"
        ));
    }
    assert_none(&wrong);
}
