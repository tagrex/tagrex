//! #1093, "Needed": a change of one file with a bit less and a bit more room than it
//! needs, on a disk image. Shared by the tests whose names start with
//! `low_room_needed`.
//!
//! The crate root must have `mod low_room_harness;` with the modules that it names,
//! `mod low_room_rollback_cases;` and `mod low_room_writes;`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use crate::low_room::*;
use crate::low_room_harness::{difference, Journal};
use crate::low_room_rollback_cases::image_data;
use crate::low_room_writes::{plan, Action};
use tagrex_core::journal::{BatchId, UndoJournal, VecJournal};
use tagrex_core::model::{CoverArt, CoverKind, TagEngine, TagIoError};
use tagrex_core::plan::{ChangePlan, CoverChange, Executor, FileChange, PlanError};

pub const SPARE: u64 = 16 * MIB;

pub fn len(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

/// The room that a file of this size takes with this number of counts. Without files
/// that share blocks (HFS+, exFAT, FAT) it is one count.
pub fn counted(fs: Fs, size: u64, counts: u64) -> u64 {
    let more = if fs == Fs::Apfs { counts - 1 } else { 0 };
    size + more * (size + MIB + size / 16)
}

/// Another image of 1 MiB.
pub fn other_image(path: &Path) -> CoverChange {
    CoverChange {
        old: TagEngine::read_covers(path).unwrap(),
        new: vec![CoverArt {
            mime: "image/jpeg".to_string(),
            data: image_data(9, MIB),
            kind: CoverKind::Front,
            description: String::new(),
        }],
    }
}

/// New fields and another image of 1 MiB.
pub fn fields_and_image(path: &Path) -> FileChange {
    FileChange {
        cover_change: Some(other_image(path)),
        ..Action::Fields.change(path)
    }
}

/// The needed room that a refusal names.
pub fn refused<T>(result: Result<T, PlanError>) -> Result<u64, String> {
    match result {
        Ok(_) => Err("no error".to_string()),
        Err(PlanError::TagIo(TagIoError::NoRoom(refused))) => Ok(refused.needed),
        Err(error) => Err(format!("another error: {error}")),
    }
}

pub fn apply(
    plan: &ChangePlan,
    journal: &mut VecJournal,
    dir: &PathBuf,
) -> Result<BatchId, PlanError> {
    Executor::apply(plan, journal, std::slice::from_ref(dir)).map(|batch| batch.id)
}

pub fn undo(journal: &mut VecJournal, id: BatchId, dir: &PathBuf) -> Result<(), PlanError> {
    Executor::undo(journal, id, std::slice::from_ref(dir)).map(drop)
}

/// A file, one change of it, and what is known of the room that it needs.
pub struct Edge<'a> {
    pub name: String,
    pub file: String,
    pub bytes: Vec<u8>,
    pub change: &'a dyn Fn(&Path) -> FileChange,
    /// The counts of the apply and of its undo, which write one image of 1 MiB each.
    /// Without them the number of the refusal is taken: it must be enough too.
    pub counts: Option<[u64; 2]>,
}

/// The file has a clone, where the disk has clones. With a bit less room than needed
/// an apply and an undo change nothing, and with a bit more they work to the end.
pub fn at_the_edge(disk: &Disk, edge: Edge, wrong: &mut Vec<String>) {
    let mut add = |what: String| wrong.push(format!("{:?}, {}: {what}", disk.fs, edge.name));

    // The good bytes, from the disk of the computer. The file is what one apply and
    // one undo made of it.
    let own = Journal::new("needed");
    let own_dir = std::fs::canonicalize(&own.0).unwrap();
    let path = own_dir.join(&edge.file);
    std::fs::write(&path, &edge.bytes).unwrap();
    let mut journal = VecJournal::new();
    let mut good = Vec::new();
    for _ in 0..2 {
        let plan = plan(vec![(edge.change)(&path)]);
        let id = apply(&plan, &mut journal, &own_dir).unwrap();
        let applied = std::fs::read(&path).unwrap();
        undo(&mut journal, id, &own_dir).unwrap();
        good = vec![std::fs::read(&path).unwrap(), applied];
    }
    let [original, applied] = &good[..] else {
        unreachable!()
    };

    disk.make_room();
    for name in disk.names() {
        std::fs::remove_file(disk.dir.join(name)).unwrap();
    }
    let path = disk.file(&edge.file, original);
    let clone_now = || {
        let _ = std::fs::remove_file(disk.dir.join("clone"));
        (disk.fs == Fs::Apfs).then(|| disk.clone_of(&path, "clone"))
    };
    let change = plan(vec![(edge.change)(&path)]);
    let mut journal = VecJournal::new();
    let mut batch = None;
    for (n, what, before, after) in [
        (0, "the apply", original, applied),
        (1, "the undo", applied, original),
    ] {
        disk.make_room();
        let clone = clone_now();
        let mut run = || match batch {
            None => apply(&change, &mut journal, &disk.dir).map(|id| batch = Some(id)),
            Some(id) => undo(&mut journal, id, &disk.dir),
        };
        let expected = edge
            .counts
            .map(|counts| SPARE + counted(disk.fs, before.len() as u64, counts[n]) + MIB);

        let room = disk.leave(expected.map_or(10 * MIB, |needed| needed - 3 * MIB / 4));
        assert!(expected.is_none_or(|needed| room < needed));
        let state_before = state(&path);
        let stated = refused(run());
        if state(&path) != state_before || std::fs::read(&path).unwrap() != **before {
            add(format!(
                "{what} was refused, and the file changed: {stated:?}"
            ));
            return;
        }
        let needed = match (stated, expected) {
            (Err(error), _) => {
                add(format!("{what} with {room} bytes: {error}"));
                return;
            }
            (Ok(stated), Some(needed)) if stated != needed => {
                add(format!("{what} needs {stated} bytes, not {needed}"));
                needed
            }
            (Ok(stated), _) => stated,
        };

        let room = disk.leave(needed + 3 * MIB / 4);
        assert!(room >= needed);
        if let Err(error) = run() {
            add(format!("{what} with {room} of {needed} bytes: {error}"));
            return;
        }
        for when in ["", " and a reconnect"] {
            let now = std::fs::read(&path).unwrap();
            if now != **after {
                add(format!("after {what}{when}: {}", difference(after, &now)));
            }
            if when.is_empty() {
                disk.reconnect();
            }
        }
        if clone.is_some_and(|clone| std::fs::read(clone).unwrap() != **before) {
            add(format!("{what} changed the clone"));
        }
    }
    if !journal.batches().unwrap().is_empty() {
        add("a batch in the history after its undo".to_string());
    }
}
