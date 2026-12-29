//! #1093, criterion 7: the rollback of a batch leaves no file of the app, neither in
//! the folder for temporary files nor beside the audio files, also when a step of it
//! fails. And it needs no such folder: without one, each file has its old bytes again,
//! or those of the batch, as `write_failing_rollback.rs` has it.
//!
//! The folder for temporary files is one for the whole program, so the tests here take
//! turns. The fixtures are in the usual one, and only the batches run with the other.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod failing_calls;
mod low_room_writes;
mod lyrics_fixture;
mod mka_fixture;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use failing_calls::calls::{self, Fault, Then};
use failing_calls::*;
use low_room_writes::*;
use lyrics_fixture::Kind;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{TagBlockKind, TagField};
use tagrex_core::plan::{ChangePlan, Executor, FileChange, PlanError};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Another folder for temporary files, until this is dropped.
struct Temp(Option<OsString>);

impl Temp {
    fn new(path: &Path) -> Self {
        let old = std::env::var_os("TMPDIR");
        std::env::set_var("TMPDIR", path);
        assert_eq!(std::env::temp_dir(), path);
        Self(old)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        match self.0.take() {
            Some(old) => std::env::set_var("TMPDIR", old),
            None => std::env::remove_var("TMPDIR"),
        }
    }
}

/// The names of all that is in `dir`, also in its folders.
fn all_in(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        names.push(path.to_string_lossy().into_owned());
        if path.is_dir() {
            names.extend(all_in(&path));
        }
    }
    names
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}

/// Whether this user cannot write a read-only file. Root can.
fn read_only_works() -> bool {
    let folder = Folder::new("read-only");
    let path = folder.file("a", b"a");
    set_mode(&path, 0o444);
    let works = std::fs::File::options().write(true).open(&path).is_err();
    if !works {
        eprintln!("skipped: this user can write a read-only file");
    }
    works
}

/// A batch of [`Batch`] with its second file first, and the other one read-only.
struct Rollback {
    batch: Batch,
    plan: ChangePlan,
}

/// What a rollback left.
struct Left {
    what: String,
    error: Option<PlanError>,
    bytes: [Vec<u8>; 2],
    names: Vec<String>,
    journal: VecJournal,
}

impl Rollback {
    fn new(write: Write) -> Self {
        let batch = Batch::new(write);
        let locked = Action::Block(TagBlockKind::VorbisComments).change(&batch.first);
        let plan = plan(vec![batch.write.action.change(&batch.path), locked]);
        Self { batch, plan }
    }

    /// Gives also the number of steps.
    fn run(&self, fault: Fault) -> (Left, usize) {
        let batch = &self.batch;
        batch.put(&batch.original);
        set_mode(&batch.first, 0o444);
        let mut journal = VecJournal::new();
        let roots = std::slice::from_ref(&batch.folder.0);
        let (result, calls, _) = calls::with(&batch.path, fault, || {
            Executor::apply(&self.plan, &mut journal, roots)
        });
        set_mode(&batch.first, 0o644);
        let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
        let left = Left {
            what: format!("{}, {fault:?}", batch.write.name),
            error: result.err(),
            bytes: batch.bytes(),
            names: batch.folder.names(),
            journal,
        };
        (left, steps.count())
    }

    /// Without a fault, and with some steps of the rollback that fail: once, and for
    /// some time.
    fn run_all(&self) -> Vec<Left> {
        let (left, all) = self.run(Fault::None);
        let mut lefts = vec![left];
        let steps = some_steps(all.saturating_sub(self.batch.steps).max(1));
        let time = Duration::from_millis(700);
        let faults = steps.into_iter().map(|step| (step, Then::Works));
        for (step, then) in faults.chain([(0, Then::AllFor(time)), (1, Then::AllFor(time))]) {
            let fault = Fault::Step(self.batch.steps + step, then);
            lefts.push(self.run(fault).0);
        }
        lefts
    }

    /// What is beside the file and has not been there.
    fn other_files(&self, left: &Left) -> Option<String> {
        let mut names = [&self.batch.first, &self.batch.path]
            .map(|path| path.file_name().unwrap().to_str().unwrap().to_string());
        names.sort();
        (left.names != names).then(|| format!("{}: other files: {:?}", left.what, left.names))
    }

    fn check_bytes(&self, left: &Left) -> Vec<String> {
        let batch = &self.batch;
        let mut wrong = Vec::new();
        let mut add = |what: String| wrong.push(format!("{}: {what}", left.what));
        let Some(error) = &left.error else {
            add("a success".to_string());
            return wrong;
        };
        batch.put(&left.bytes);
        let undone = batch.is_undone();
        let applied = [batch.original[0].clone(), batch.applied[1].clone()];
        if !undone && !batch.same(&left.bytes, &applied) {
            add(format!(
                "{error}, and the file has {} (as before), {} (as the batch wrote it)",
                difference(&batch.original[1], &left.bytes[1]),
                difference(&batch.applied[1], &left.bytes[1])
            ));
        }
        let incomplete = matches!(error, PlanError::RollbackIncomplete { .. });
        let batches = left.journal.batches().unwrap().len();
        if batches != usize::from(incomplete) || !undone && !incomplete {
            add(format!("{error}, undone: {undone}, {batches} batches"));
        }
        wrong
    }
}

/// `run` for each, all at the same time.
fn at_once<A: Send, B: Send>(all: Vec<A>, run: impl Fn(A) -> B + Sync) -> Vec<B> {
    std::thread::scope(|scope| {
        let start = |one| scope.spawn(|| run(one));
        let threads: Vec<_> = all.into_iter().map(start).collect();
        let done = threads.into_iter().map(|thread| thread.join().unwrap());
        done.collect()
    })
}

/// Roll back each write in every format, with `temp` as the folder for temporary
/// files. Gives other files that are beside the audio files then, and what is wrong
/// with the bytes.
fn roll_back_all(temp: &Path) -> [Vec<String>; 2] {
    let all = at_once(writes(), Rollback::new);
    let lefts = {
        let _temp = Temp::new(temp);
        at_once(all.iter().collect(), Rollback::run_all)
    };
    let [mut files, mut bytes] = [Vec::new(), Vec::new()];
    for (one, lefts) in all.iter().zip(&lefts) {
        for left in lefts {
            files.extend(one.other_files(left));
            bytes.extend(one.check_bytes(left));
        }
    }
    [files, bytes]
}

/// `write_failing_rollback.rs` looks at the bytes for this one.
#[test]
fn c7_a_rollback_leaves_no_file_of_the_app() {
    let _turn = turn();
    if !read_only_works() {
        return;
    }
    let temp = Folder::new("temporary");
    let [mut wrong, _] = roll_back_all(&temp.0);
    let left = all_in(&temp.0);
    if !left.is_empty() {
        wrong.insert(0, format!("temporary files: {left:?}"));
    }
    assert_none(&wrong);
}

/// The folder for temporary files is not there, or nobody can write into it.
#[test]
fn c7_a_rollback_without_a_folder_for_temporary_files_gives_old_or_new_bytes() {
    let _turn = turn();
    if !read_only_works() {
        return;
    }
    let folder = Folder::new("no-temporary");
    let locked = folder.0.join("locked");
    std::fs::create_dir(&locked).unwrap();
    set_mode(&locked, 0o555);
    let mut wrong = roll_back_all(&folder.0.join("missing")).concat();
    wrong.extend(roll_back_all(&locked).concat());
    set_mode(&locked, 0o755);
    assert_none(&wrong);
}

/// A batch that works does not need that folder either, and leaves nothing in it.
#[test]
fn c9_an_apply_and_an_undo_leave_no_file_of_the_app() {
    let _turn = turn();
    let folder = Folder::new("apply-temporary");
    let empty = folder.0.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let mut wrong = Vec::new();
    for temp in [&empty, &folder.0.join("missing")] {
        let all = at_once(writes(), Batch::new);
        let done = {
            let _temp = Temp::new(temp);
            at_once(all.iter().collect(), |batch: &Batch| {
                let mut journal = VecJournal::new();
                let apply = batch.apply(&mut journal);
                let applied = (batch.bytes(), batch.folder.names().len());
                let undo = apply.and_then(|()| batch.undo(&mut journal));
                (undo, applied, (batch.bytes(), batch.folder.names().len()))
            })
        };
        for (batch, (result, applied, undone)) in all.iter().zip(done) {
            let mut add = |what: &str| wrong.push(format!("{}: {what}", batch.write.name));
            if let Err(error) = result {
                add(&error);
            }
            if !batch.same(&applied.0, &batch.applied) {
                add("the apply gives other bytes");
            }
            batch.put(&undone.0);
            if !batch.is_undone() {
                add("the undo gives other bytes");
            }
            if (applied.1, undone.1) != (2, 2) {
                add("other files beside it");
            }
        }
    }
    let left = all_in(&empty);
    if !left.is_empty() {
        wrong.insert(0, format!("temporary files: {left:?}"));
    }
    assert_none(&wrong);
}

/// Files with the same name in several folders do not get the bytes of each other.
#[test]
fn c7_files_with_one_name_get_their_own_bytes_back() {
    let _turn = turn();
    if !read_only_works() {
        return;
    }
    let folder = Folder::new("one-name");
    let roots = std::slice::from_ref(&folder.0);
    let locked = folder.file("locked.flac", &song(Kind::Flac));
    let mut wrong = Vec::new();
    for kind in [Kind::Mp3, Kind::Flac, Kind::M4a] {
        let paths: Vec<PathBuf> = (1..=4)
            .map(|n| {
                let dir = folder.0.join(format!("{kind:?} {n}"));
                std::fs::create_dir(&dir).unwrap();
                let path = dir.join(format!("Песня.{}", kind.extension()));
                std::fs::write(&path, song(kind)).unwrap();
                path
            })
            .collect();
        let read = || -> Vec<Vec<u8>> {
            let read = |path: &PathBuf| std::fs::read(path).unwrap();
            paths.iter().map(read).collect()
        };
        let mut journal = VecJournal::new();
        let artists = paths.iter().zip(1..).map(|(path, n)| FileChange {
            path: path.clone(),
            tag_changes: vec![field(
                TagField::Artist,
                None,
                Some(&format!("Исполнитель {n}")),
            )],
            ..FileChange::default()
        });
        Executor::apply(&plan(artists.collect()), &mut journal, roots).unwrap();
        // The files are what one apply and one undo made of them.
        let changes = || -> Vec<FileChange> {
            let change = |path: &PathBuf| Action::Fields.change(path);
            paths.iter().map(change).collect()
        };
        let mut apply_and_undo = || {
            let id = Executor::apply(&plan(changes()), &mut journal, roots)
                .unwrap()
                .id;
            let applied = read();
            Executor::undo(&mut journal, id, roots).unwrap();
            applied
        };
        apply_and_undo();
        let original = read();
        let applied = apply_and_undo();
        assert!(read() == original);
        assert!((1..4).all(|n| original[n] != original[0]));

        let mut changes = changes();
        changes.push(Action::Block(TagBlockKind::VorbisComments).change(&locked));
        let with_locked = plan(changes);
        let (_, steps, _) = calls::with(&paths[1], Fault::None, || {
            let four = plan(with_locked.changes[..4].to_vec());
            Executor::apply(&four, &mut journal, roots).unwrap()
        });
        let steps = steps.iter().filter(|call| **call != calls::Call::Sync);
        let steps = steps.count();
        for fault in [Fault::None, Fault::Step(steps, Then::Works)] {
            for (path, bytes) in paths.iter().zip(&original) {
                std::fs::write(path, bytes).unwrap();
            }
            set_mode(&locked, 0o444);
            let mut journal = VecJournal::new();
            let (result, ..) = calls::with(&paths[1], fault, || {
                Executor::apply(&with_locked, &mut journal, roots).map(drop)
            });
            set_mode(&locked, 0o644);
            let error = result.unwrap_err();
            let incomplete = matches!(error, PlanError::RollbackIncomplete { .. });
            for (n, now) in read().iter().enumerate() {
                if *now != original[n] && !(incomplete && *now == applied[n]) {
                    wrong.push(format!(
                        "{kind:?}, {fault:?}, file {n}: {error}, and it has {} (as before)",
                        difference(&original[n], now)
                    ));
                }
            }
        }
    }
    assert_none(&wrong);
}
