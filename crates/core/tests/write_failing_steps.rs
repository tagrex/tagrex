//! #1093, criteria 5 and 6 without a full disk: a test makes one system call of a
//! write fail, as a full disk does. Any write to the file, any cut of it and the
//! request to store it can fail, each in turn, once or for a longer time.
//!
//! The calls are those of this test program. It has functions with the names of the
//! system calls, and the linker takes them before those of the system library. They
//! count and fail only the calls for one chosen file, and give all others to the
//! system. This works on macOS and Linux.
//!
//! A request to store a file that does not have to fail does nothing here: a test
//! that asks the real disk thousands of times is slow.
//!
//! The rules are the same for all cases: a write that gives an error leaves the file
//! as it was, and a write that gives none made the file that it makes when nothing
//! fails. TagRex can repeat a step that failed, so an error is not required.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod failing_calls;
mod low_room_writes;
mod lyrics_fixture;
mod mka_fixture;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use failing_calls::calls::{self, Fault, Then};
use failing_calls::*;
use low_room_writes::*;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{TagBlockKind, TagEngine};
use tagrex_core::plan::Executor;

/// Each write and cut of an apply fails in turn, and then `then`.
fn fail_steps(then: &[Then], keep: impl Fn(&Write) -> bool) {
    let failed = AtomicUsize::new(0);
    all_at_once(writes().into_iter().filter(keep).collect(), |write| {
        let mut wrong = Vec::new();
        let batch = Batch::new(write);
        assert!(batch.steps > 0, "{}: no step", batch.write.name);
        for step in some_steps(batch.steps) {
            for then in then {
                let now_failed = batch.apply_with(Fault::Step(step, *then), &mut wrong);
                failed.fetch_add(usize::from(now_failed), Relaxed);
            }
        }
        wrong
    });
    assert!(failed.into_inner() > 0, "no step failed");
}

// ---------------------------------------------------------------------------
// 6. A write that fails in the middle
// ---------------------------------------------------------------------------

#[test]
fn c6_a_write_with_a_step_that_fails_once_leaves_the_file() {
    fail_steps(&[Then::Works], |_| true);
}

/// "Also when the cut of the file fails".
#[test]
fn c6_a_cut_that_fails_after_it_does_not_stop_the_others() {
    fail_steps(&[Then::OneCutFails], |_| true);
}

/// "Or an error passes after a short time". The issue does not say how short.
#[test]
fn c6_an_error_that_passes_leaves_the_file() {
    let short = Then::NothingFor(Duration::from_millis(30));
    fail_steps(&[short], |write| {
        matches!(
            write.action,
            Action::Fields | Action::NoFields | Action::NoImages
        )
    });
}

/// "One step that fails does not stop the others": when no cut works any more, the
/// file can stay too long, but it starts with the bytes that it had.
#[test]
fn c6_without_a_cut_the_old_bytes_are_all_there() {
    let failed = AtomicUsize::new(0);
    all_at_once(writes(), |write| {
        let mut wrong = Vec::new();
        let batch = Batch::new(write);
        for step in some_steps(batch.steps) {
            batch.put(&batch.original);
            let mut journal = VecJournal::new();
            let fault = Fault::Step(step, Then::NoCutWorks);
            let (result, _, now_failed) =
                calls::with(&batch.path, fault, || batch.apply(&mut journal));
            failed.fetch_add(usize::from(now_failed), Relaxed);
            let now = batch.bytes();
            let starts = now[1].starts_with(&batch.original[1]) || batch.is_undone();
            if result.is_err() && !starts {
                let difference = difference(&batch.original[1], &now[1]);
                wrong.push(format!("{}, {fault:?}: {difference}", batch.write.name));
            }
            if result.is_err() && now[0] != batch.original[0] {
                wrong.push(format!("{}, {fault:?}: the other file", batch.write.name));
            }
        }
        wrong
    });
    assert!(failed.into_inner() > 0, "no step failed");
}

/// A step of an undo fails once: the batch stays, and the same undo then works.
#[test]
fn c6_an_undo_with_a_step_that_fails_can_be_repeated() {
    let failed = AtomicUsize::new(0);
    all_at_once(writes(), |write| {
        let mut wrong = Vec::new();
        let batch = Batch::new(write);
        for step in some_steps(batch.steps) {
            for then in [Then::Works, Then::OneCutFails] {
                let fault = Fault::Step(step, then);
                let mut add = |what: &str| {
                    wrong.push(format!("{}, {fault:?}: {what}", batch.write.name));
                };
                batch.put(&batch.original);
                let mut journal = VecJournal::new();
                batch.apply(&mut journal).unwrap();
                let (result, _, now_failed) =
                    calls::with(&batch.path, fault, || batch.undo(&mut journal));
                failed.fetch_add(usize::from(now_failed), Relaxed);
                if let Err(error) = result {
                    if journal.batches().unwrap().len() != 1 {
                        add("the batch is gone");
                        continue;
                    }
                    if let Err(again) = batch.undo(&mut journal) {
                        add(&format!("{error}, and then {again}"));
                        continue;
                    }
                }
                if !batch.is_undone() {
                    add(&difference(&batch.original[1], &batch.bytes()[1]));
                }
                if !journal.batches().unwrap().is_empty() {
                    add("the batch is still there");
                }
            }
        }
        wrong
    });
    assert!(failed.into_inner() > 0, "no step failed");
}

// ---------------------------------------------------------------------------
// 5. Success only after the system stored the data
// ---------------------------------------------------------------------------

/// The system takes the data and cannot store them, as APFS on a full disk.
#[test]
fn c5_an_apply_that_the_system_cannot_store_is_no_success() {
    all_at_once(writes(), |write| {
        let mut wrong = Vec::new();
        let batch = Batch::new(write);
        for always in [true, false] {
            let fault = Fault::Sync { always };
            let asked = batch.apply_with(fault, &mut wrong);
            if !asked {
                wrong.push(format!("{}: nobody asked", batch.write.name));
            }
        }
        // Not one of the two attempts can be a success.
        batch.put(&batch.original);
        let mut journal = VecJournal::new();
        let fault = Fault::Sync { always: true };
        let (result, _, _) = calls::with(&batch.path, fault, || batch.apply(&mut journal));
        if result.is_ok() {
            wrong.push(format!("{}: a success", batch.write.name));
        }
        wrong
    });
}

/// The same for an undo and for a rename with it: the batch stays.
#[test]
fn c5_an_undo_that_the_system_cannot_store_is_no_success() {
    all_at_once(writes(), |write| {
        let mut wrong = Vec::new();
        let batch = Batch::new(write);
        let mut journal = VecJournal::new();
        batch.apply(&mut journal).unwrap();
        let fault = Fault::Sync { always: true };
        let (result, _, _) = calls::with(&batch.path, fault, || batch.undo(&mut journal));
        if result.is_ok() {
            wrong.push(format!("{}: a success", batch.write.name));
        } else if let Err(error) = batch.undo(&mut journal) {
            wrong.push(format!("{}: the next undo: {error}", batch.write.name));
        } else if !batch.is_undone() {
            wrong.push(format!("{}: other bytes", batch.write.name));
        }
        wrong
    });
}

/// 5 and 6: nothing can be stored, also not the old bytes that were written back.
/// TagRex cannot know then that the file is back. So the error says that the file is
/// not back for sure, and the batch stays: its undo works when the disk does.
#[test]
fn c5_c6_a_put_back_that_cannot_be_stored_keeps_the_batch() {
    use tagrex_core::plan::PlanError;

    all_at_once(writes(), |write| {
        let mut wrong = Vec::new();
        let batch = Batch::new(write);
        let mut add = |what: &str| wrong.push(format!("{}: {what}", batch.write.name));
        let plan = plan(vec![
            Action::Block(TagBlockKind::VorbisComments).change(&batch.first),
            batch.write.action.change(&batch.path),
        ]);
        let mut journal = VecJournal::new();
        let roots = std::slice::from_ref(&batch.folder.0);
        let fault = Fault::Sync { always: true };
        let (result, _, _) = calls::with(&batch.path, fault, || {
            Executor::apply(&plan, &mut journal, roots)
        });
        match result {
            Ok(_) => add("a success"),
            Err(PlanError::RollbackIncomplete { first, .. }) => {
                let same = std::fs::canonicalize(&first).unwrap()
                    == std::fs::canonicalize(&batch.path).unwrap();
                if !same {
                    add(&format!("the error names {}", first.display()));
                }
            }
            Err(error) => add(&format!("another error: {error}")),
        }
        if batch.bytes()[0] != batch.original[0] {
            add("the other file is not back");
        }
        if journal.batches().unwrap().len() != 1 {
            add("the batch is gone");
            return wrong;
        }
        if let Err(error) = batch.undo(&mut journal) {
            add(&format!("the undo: {error}"));
        } else if !batch.is_undone() {
            let now = difference(&batch.original[1], &batch.bytes()[1]);
            add(&format!("after the undo {now}"));
        } else if !journal.batches().unwrap().is_empty() {
            add("the batch is still there after its undo");
        }
        wrong
    });
}

/// 8 with 5: not all disks have the strong request of macOS to store a file: the
/// manual page of `fcntl` names HFS, FAT, UDF and APFS, so no network folder. They
/// have the usual one (`fsync`), and a write works there as before. Version 1.20.0
/// makes the strong request itself for an MKA and for the removal of an ID3v1 tag,
/// so these are not here.
#[cfg(target_os = "macos")]
#[test]
fn c8_a_disk_without_the_strong_request_still_takes_a_write() {
    let works_before = |write: &Write| {
        let own = ["Mp3: NoFields", "Mp3: Remove(Id3v1)"].contains(&write.name.as_str());
        !own && !write.name.starts_with("Mka")
    };
    all_at_once(
        writes().into_iter().filter(works_before).collect(),
        |write| {
            let mut wrong = Vec::new();
            let batch = Batch::new(write);
            batch.put(&batch.original);
            let mut journal = VecJournal::new();
            let (result, _, _) =
                calls::with(&batch.path, Fault::NoFullSync, || batch.apply(&mut journal));
            if let Err(error) = result {
                wrong.push(format!("{}: {error}", batch.write.name));
            } else if !batch.same(&batch.bytes(), &batch.applied) {
                wrong.push(format!("{}: other bytes", batch.write.name));
            }
            wrong
        },
    );
}

/// The tools of this file do what they say.
#[test]
fn the_calls_for_one_file_are_seen_and_fail() {
    use std::io::Write as _;

    let folder = Folder::new("tools");
    let path = folder.file("file", b"0123456789");
    let other = folder.file("other", b"");
    let work = |path: &Path| {
        let mut file = std::fs::File::options().write(true).open(path)?;
        file.write_all(b"new")?;
        file.set_len(5)?;
        file.sync_all()
    };
    let (done, calls, failed) = calls::with(&path, Fault::None, || work(&path));
    done.unwrap();
    use calls::Call::*;
    assert_eq!((calls, failed), (vec![Write, Cut, Sync], false));
    assert_eq!(std::fs::read(&path).unwrap(), b"new34");
    for (fault, count) in [
        (Fault::Step(0, Then::Works), 1),
        (Fault::Step(1, Then::Works), 2),
        (Fault::Sync { always: true }, 3),
    ] {
        let (done, calls, failed) = calls::with(&path, fault, || {
            work(&other).unwrap();
            work(&path)
        });
        let error = done.unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENOSPC), "{fault:?}");
        assert_eq!((calls.len(), failed), (count, true), "{fault:?}");
    }
    work(&path).unwrap();
    assert!(TagEngine::read(&path).is_err());
}
