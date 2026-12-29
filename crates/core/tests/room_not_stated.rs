//! #1093, criterion 8: when the system does not state the room of a disk, a write
//! works as before.
//!
//! The system calls for the room are those of this test program, see
//! `write_failing_steps.rs`: they give an error, or numbers that say nothing, as
//! some network folders do. They do so for the whole program, so every test here is
//! about such a disk.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod low_room_writes;
mod lyrics_fixture;
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use low_room_writes::*;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::TagEngine;
use tagrex_core::plan::Executor;

const AN_ERROR: usize = 0;
/// A disk of no size at all, with no free room.
const NOTHING: usize = 1;
/// More than a number of 64 bits can hold, in bytes.
const TOO_MUCH: usize = 2;

static ANSWER: AtomicUsize = AtomicUsize::new(AN_ERROR);
static ASKED: AtomicUsize = AtomicUsize::new(0);

mod calls {
    use super::*;
    use libc::{c_char, c_int};

    /// Write the answer into the structure of the call.
    macro_rules! answer {
        ($into:expr) => {{
            ASKED.fetch_add(1, Ordering::SeqCst);
            let answer = ANSWER.load(Ordering::SeqCst);
            if answer == AN_ERROR {
                #[cfg(target_os = "macos")]
                let place = libc::__error();
                #[cfg(target_os = "linux")]
                let place = libc::__errno_location();
                *place = libc::ENOSYS;
                return -1;
            }
            let into = &mut *$into;
            *into = std::mem::zeroed();
            into.f_bsize = 1 << 20;
            if answer == TOO_MUCH {
                into.f_blocks = !0;
                into.f_bfree = !0;
                into.f_bavail = !0;
            }
            into
        }};
    }

    macro_rules! call {
        ($name:ident, $first:ty, statfs $type:ty) => {
            #[no_mangle]
            unsafe extern "C" fn $name(_: $first, into: *mut $type) -> c_int {
                let _ = answer!(into);
                0
            }
        };
        ($name:ident, $first:ty, statvfs $type:ty) => {
            #[no_mangle]
            unsafe extern "C" fn $name(_: $first, into: *mut $type) -> c_int {
                let into = answer!(into);
                into.f_frsize = 1 << 20;
                0
            }
        };
    }

    call!(statvfs, *const c_char, statvfs libc::statvfs);
    call!(fstatvfs, c_int, statvfs libc::statvfs);
    call!(statfs, *const c_char, statfs libc::statfs);
    call!(fstatfs, c_int, statfs libc::statfs);
    #[cfg(target_os = "linux")]
    call!(statvfs64, *const c_char, statvfs libc::statvfs64);
    #[cfg(target_os = "linux")]
    call!(fstatvfs64, c_int, statvfs libc::statvfs64);
    #[cfg(target_os = "linux")]
    call!(statfs64, *const c_char, statfs libc::statfs64);
    #[cfg(target_os = "linux")]
    call!(fstatfs64, c_int, statfs libc::statfs64);
}

static TURN: Mutex<()> = Mutex::new(());

fn with_answer(answer: usize) -> MutexGuard<'static, ()> {
    let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ANSWER.store(answer, Ordering::SeqCst);
    turn
}

fn apply_and_undo_all() {
    let folder: PathBuf = mka_fixture::temp_path("no-room-stated", "all");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    let mut wrong = Vec::new();
    for write in writes() {
        let path = folder.join(&write.file);
        std::fs::write(&path, &write.bytes).unwrap();
        let mut journal = VecJournal::new();
        let roots = std::slice::from_ref(&folder);
        let plan = plan(vec![write.action.change(&path)]);
        match Executor::apply(&plan, &mut journal, roots) {
            Err(error) => wrong.push(format!("{}: {error}", write.name)),
            Ok(batch) => {
                assert!(std::fs::read(&path).unwrap() != write.bytes);
                if let Err(error) = Executor::undo(&mut journal, batch.id, roots) {
                    wrong.push(format!("{}, undo: {error}", write.name));
                } else {
                    assert!(journal.batches().unwrap().is_empty());
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&folder);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn c8_a_write_works_when_the_system_gives_an_error() {
    let _turn = with_answer(AN_ERROR);
    apply_and_undo_all();
}

#[test]
fn c8_a_write_works_on_a_disk_that_states_no_size() {
    let _turn = with_answer(NOTHING);
    apply_and_undo_all();
}

#[test]
fn c8_a_write_works_on_a_disk_that_states_too_much() {
    let _turn = with_answer(TOO_MUCH);
    apply_and_undo_all();
}

/// The tests above say something only when TagRex asks with one of these calls.
#[test]
fn c8_no_room_is_stated_here() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    for answer in [AN_ERROR, NOTHING] {
        let _turn = with_answer(answer);
        let asked = ASKED.load(Ordering::SeqCst);
        let room = TagEngine::free_room(&path);
        if ASKED.load(Ordering::SeqCst) == asked {
            eprintln!("skipped: TagRex asks the system in another way");
            return;
        }
        assert_eq!(room, None, "answer {answer}");
    }
}
