//! The cases of #1093 on a disk image for `low_room_apfs.rs` and `low_room_disks.rs`.
//!
//! A write starts only when there is room for the file and 16 MiB more, so a disk
//! that is simply full stops no write in the middle. These things do, each time:
//!
//! - A text that is longer than the room. The needed room is stated without it.
//! - A disk that another program fills after the check of a batch: the test does
//!   this between two files.
//! - The file size limit of the process, see `write_limit`.
//!
//! On APFS a write into a complete file can damage it when the room is small. So a
//! rollback does not touch the files that the batch wrote then (criterion 7): they
//! have exactly the bytes of the batch, the error says so, the batch stays, and its
//! undo gives the old bytes when there is room. The files here have about 1 MiB, so
//! this is so below 22 MiB. The other file systems put every file back.
//!
//! An APFS disk that is full to the last block takes no cut of a file at all, not
//! after seconds, and no rename and no new file either. So a file of an undo that
//! stops there can have all its old bytes and more behind them.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::audio_harness::{file, short, Format, Tags, FORMATS};
use crate::low_room::*;
use crate::low_room_harness::*;
use crate::lyrics_harness::{differing, key, Entry};
use crate::undo_harness::{assert_tree, history, Shut, Tree};
use tagrex_commands::{App, AppError, PlanDto};
use tagrex_core::journal::VecJournal;
use tagrex_core::model::{CoverArt, CoverKind, TagEngine, TagField};
use tagrex_core::plan::{ChangePlan, CoverChange, Executor};

/// The room that a write needs besides the size of the file (#1093).
const SPARE: u64 = 16 * MIB;

/// Whether the error is the one of a full disk.
fn is_full(error: &dyn std::error::Error) -> bool {
    let full = std::io::Error::from_raw_os_error(libc::ENOSPC).to_string();
    let mut next = Some(error);
    while let Some(error) = next {
        if error.to_string().contains(&full) {
            return true;
        }
        next = error.source();
    }
    false
}

// ---------------------------------------------------------------------------
// The library of a test
// ---------------------------------------------------------------------------

/// The formats of the batches: those of the table in the issue, and two more, in
/// the order in which a batch writes them. An MKA is not here, because its images get
/// new numbers with each write.
pub const IN_BATCH: [Format; 7] = [
    Format::Aiff,
    Format::Flac,
    Format::M4a,
    Format::MonkeysAudio,
    Format::Mp3,
    Format::Opus,
    Format::Wav,
];

/// A library with one file of each format on a disk, and a plan that makes each
/// file longer. The files are what one apply and one undo made of them, see
/// `settled`.
pub struct Batch {
    pub fs: Fs,
    /// Whether each file shares its blocks with a clone when a case starts.
    pub clones: bool,
    pub disk: Disk,
    pub journal: Journal,
    pub app: App,
    pub plan: PlanDto,
    pub original: Tree,
    pub applied: Tree,
    pub wrong: Vec<String>,
}

pub fn bytes_of(entry: &Entry) -> &[u8] {
    match entry {
        Entry::File(bytes) => bytes,
        other => panic!("{other:?}"),
    }
}

/// The plan of the batch. It writes the files in the order of `IN_BATCH`.
fn long_comments(app: &App, paths: &[PathBuf]) -> PlanDto {
    let value = "Длинный комментарий ".repeat(400);
    let plan = edits(app, paths, "comment", value.trim_end());
    let order: Vec<&String> = plan.changes.iter().map(|change| &change.path).collect();
    let expected: Vec<String> = paths.iter().map(|path| key(path)).collect();
    assert_eq!(order, expected.iter().collect::<Vec<_>>());
    plan
}

/// The files before the batch and with it, made once on the disk of the computer.
fn originals() -> &'static (Tree, Tree) {
    static MADE: std::sync::OnceLock<(Tree, Tree)> = std::sync::OnceLock::new();
    MADE.get_or_init(|| {
        let folder = Journal::new("originals");
        let dir = std::fs::canonicalize(&folder.0).unwrap().join("library");
        std::fs::create_dir(&dir).unwrap();
        let paths = IN_BATCH.map(|format| {
            let path = dir.join(format.file_name());
            std::fs::write(&path, audio_of(format, MIB, 1)).unwrap();
            path
        });
        let mut app = folder.open(&dir);
        let mut apply_and_undo = || {
            let plan = long_comments(&app, &paths);
            let id = app.apply(&plan).unwrap().id;
            let applied = files(&dir);
            app.undo(id).unwrap();
            (files(&dir), applied)
        };
        let (original, _) = apply_and_undo();
        let (again, applied) = apply_and_undo();
        assert_tree(&again, &original, "an undo gives the same bytes");
        (original, applied)
    })
}

fn without_clones(mut tree: Tree) -> Tree {
    tree.retain(|name, _| !name.starts_with("copy "));
    tree
}

impl Batch {
    pub fn new(fs: Fs, clones: bool) -> Self {
        let (original, applied) = originals();
        let name = format!("{fs:?}-{clones}");
        let disk = Disk::new(fs, &name);
        let paths = IN_BATCH.map(|format| {
            let name = format.file_name();
            disk.file(&name, bytes_of(&original[&name]))
        });
        let journal = Journal::new(&name);
        let app = journal.open(&disk.dir);
        let plan = long_comments(&app, &paths);
        let mut batch = Self {
            fs,
            clones,
            disk,
            journal,
            app,
            plan,
            original: original.clone(),
            applied: applied.clone(),
            wrong: Vec::new(),
        };
        batch.start();
        batch
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.disk.dir.join(name)
    }

    /// The state in which each case starts: the original files, with clones if the
    /// test is about them, an empty history and all the room.
    pub fn start(&mut self) {
        self.disk.make_room();
        for (name, entry) in &self.original {
            let path = self.path(name);
            if std::fs::read(&path).unwrap() != bytes_of(entry) {
                std::fs::write(&path, bytes_of(entry)).unwrap();
            }
            if self.clones {
                let clone = format!("copy {name}");
                let _ = std::fs::remove_file(self.path(&clone));
                self.disk.clone_of(&path, &clone);
            }
        }
        if !history(&self.app).is_empty() {
            let _ = std::fs::remove_file(self.journal.0.join("journal.sqlite"));
            self.app = self.journal.open(&self.disk.dir);
        }
    }

    pub fn add(&mut self, context: &str, what: &str) {
        let clones = if self.clones { " with clones" } else { "" };
        self.wrong
            .push(format!("{:?}{clones}, {context}: {what}", self.fs));
    }

    /// The files are those of `expected`, and no clone changed.
    pub fn check(&mut self, expected: &Tree, context: &str) {
        let mut wrong = Vec::new();
        let mut now = files(&self.disk.dir);
        now.retain(|name, entry| match name.strip_prefix("copy ") {
            Some(of) => {
                if *entry != self.original[of] {
                    wrong.push(format!("the clone {name} changed"));
                }
                false
            }
            None => true,
        });
        for name in differing(expected, &now) {
            wrong.push(match (expected.get(&name), now.get(&name)) {
                (Some(before), Some(now)) => {
                    let difference = difference(bytes_of(before), bytes_of(now));
                    format!("{name} has {difference}")
                }
                (None, _) => format!("{name} is new"),
                (_, None) => format!("{name} is gone"),
            });
        }
        for what in wrong {
            self.add(context, &what);
        }
    }

    pub fn check_original(&mut self, context: &str) {
        let original = self.original.clone();
        self.check(&original, context);
    }

    pub fn apply_and_at(&mut self, at: usize, then: impl FnMut(&Disk)) -> Result<i64, AppError> {
        self.apply_and_cancel_at(at, false, then)
    }

    pub fn apply_and_cancel_at(
        &mut self,
        at: usize,
        stop: bool,
        mut then: impl FnMut(&Disk),
    ) -> Result<i64, AppError> {
        let cancel = AtomicBool::new(false);
        let disk = &self.disk;
        apply_and_at(&mut self.app, &self.plan, at, &cancel, || {
            then(disk);
            cancel.store(stop, Ordering::SeqCst);
        })
    }
}

// ---------------------------------------------------------------------------
// The cases
// ---------------------------------------------------------------------------

/// The formats that take a text of any length. A comment block of a FLAC has at
/// most 16 MiB, which is always there, and TagRex does not write a longer one into
/// an MKA.
const LONG_TEXT: [Format; 6] = [
    Format::Mp3,
    Format::Aiff,
    Format::Wav,
    Format::M4a,
    Format::Opus,
    Format::MonkeysAudio,
];

/// 6: the room is there for the check, so the write starts, and then its text does
/// not fit on the disk. (Not on APFS, see the head of this file.)
///
/// The macOS driver of exFAT can read bytes back that it does not store: after a cut
/// to nothing and a write that fails, a file that was put back is another one after
/// a reconnect. So the reconnect counts here.
pub fn a_text_that_does_not_fit(batch: &mut Batch) {
    batch.start();
    for format in LONG_TEXT {
        let context = format!("6, a text that does not fit, {format:?}");
        let name = format.file_name();
        let path = batch.path(&name);
        // Also after an attempt that failed: a write into a clone gives it blocks of
        // its own.
        let room = batch.disk.leave(SPARE + 5 * MIB / 2);
        let mut song = TagEngine::read(&path).unwrap();
        let text = "Words of a comment. ".repeat((room + 5 * MIB) as usize / 20);
        song.tags.insert(TagField::Comment, text);
        match TagEngine::write(&song) {
            Ok(()) => batch.add(&context, "no error"),
            Err(error) if is_full(&error) => {}
            Err(error) => batch.add(&context, &format!("another error: {error}")),
        }
        let now = std::fs::read(&path).unwrap();
        let before = bytes_of(&batch.original[&name]).to_vec();
        if now != before {
            batch.add(&context, &difference(&before, &now));
            batch.disk.make_room();
            std::fs::write(&path, &before).unwrap();
        }
    }
    batch.check_original("6, after all the texts");
    batch.disk.reconnect();
    batch.check_original("6, after all the texts and a reconnect");
}

/// The undo of the batch that a rollback on APFS left in the history, with room.
fn undo_with_room(batch: &mut Batch, context: &str) {
    batch.disk.make_room();
    let history = history(&batch.app);
    let [id] = history[..] else {
        return batch.add(context, &format!("{} batches to undo", history.len()));
    };
    match batch.app.undo(id) {
        Err(error) => batch.add(context, &format!("the undo with room: {error}")),
        Ok(_) => {
            batch.disk.reconnect();
            batch.check_original(&format!("{context}, after the undo with room"));
        }
    }
}

/// What `result` has to leave: the end of an apply that stopped before the write of
/// file `at`, with less room than criterion 7 asks for on APFS. Gives the code of the
/// error.
///
/// On APFS the files before `at` have the bytes of the batch, and the others were not
/// written. On the other file systems all files are as before.
pub fn check_after_little_room(
    batch: &mut Batch,
    at: usize,
    result: Result<i64, AppError>,
    context: &str,
) -> Option<String> {
    let kept = if batch.fs == Fs::Apfs { at } else { 0 };
    let mut expected = batch.original.clone();
    for format in &IN_BATCH[..kept] {
        let name = format.file_name();
        expected.insert(name.clone(), batch.applied[&name].clone());
    }
    batch.check(&expected, context);
    let code = match result {
        Ok(_) => {
            batch.add(context, "no error");
            return None;
        }
        Err(error) => code_of(error),
    };
    batch.disk.reconnect();
    batch.check(&expected, &format!("{context}, after a reconnect"));
    if (code == "error.plan.rollbackIncomplete") != (kept > 0) {
        batch.add(
            context,
            &format!("{kept} files are not put back, but: {code}"),
        );
    }
    if kept > 0 {
        undo_with_room(batch, context);
    } else if !history(&batch.app).is_empty() {
        batch.add(context, "a batch in the history");
    }
    Some(code)
}

/// The same, when the room can be small or not at the time of the rollback: each file
/// is as before, or it has the bytes of the batch and the error says so.
fn check_after_some_room(batch: &mut Batch, result: Result<i64, AppError>, context: &str) {
    let code = match result {
        Ok(_) => {
            let applied = batch.applied.clone();
            return batch.check(&applied, context);
        }
        Err(error) => code_of(error),
    };
    let incomplete = batch.fs == Fs::Apfs && code == "error.plan.rollbackIncomplete";
    let mut expected = batch.original.clone();
    if incomplete {
        for (name, now) in without_clones(files(&batch.disk.dir)) {
            if now == batch.applied[&name] {
                expected.insert(name, now);
            }
        }
        if expected == batch.original {
            batch.add(context, &format!("all files are put back, but: {code}"));
        }
    }
    batch.check(&expected, context);
    batch.disk.reconnect();
    batch.check(&expected, &format!("{context}, after a reconnect"));
    if incomplete {
        undo_with_room(batch, context);
    } else if !history(&batch.app).is_empty() {
        batch.add(context, "a batch in the history");
    }
}

/// 6 and 7: another program takes all the room before the write of file `at` of the
/// batch. Whatever the batch says then, no file is damaged.
pub fn a_disk_that_gets_full(batch: &mut Batch, at: &[usize]) {
    for at in at {
        batch.start();
        let context = format!("6 and 7, full before the file {:?}", IN_BATCH[*at]);
        let result = batch.apply_and_at(*at, Disk::fill);
        check_after_little_room(batch, *at, result, &context);
    }
}

/// 6 and 7: another program leaves less room than one file has, so a write into a
/// clone, which gets blocks of its own, stops in the middle.
pub fn a_disk_with_less_room_than_a_file(batch: &mut Batch, at: &[usize]) {
    for at in at {
        // 1.3 MB is what APFS states when nothing more can be written.
        for room in [2 * MIB, 9 * MIB / 4] {
            batch.start();
            let context = format!("6 and 7, {room} bytes before the file {:?}", IN_BATCH[*at]);
            let result = batch.apply_and_at(*at, |disk| {
                disk.leave(room);
            });
            check_after_little_room(batch, *at, result, &context);
        }
    }
}

/// 6, "an error passes after a short time": the disk is full when the write of a
/// file starts, and gets room again after some milliseconds.
pub fn room_that_comes_back(batch: &mut Batch) {
    for (at, wait) in [(0, 5), (4, 1), (6, 20)] {
        batch.start();
        let context = format!("6, room after {wait} ms, {:?}", IN_BATCH[at]);
        let mut other = None;
        let result = batch.apply_and_at(at, |disk| {
            disk.fill();
            let filler = disk.mount.join("filler");
            other = Some(std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                let _ = std::fs::remove_file(filler);
            }));
        });
        other.unwrap().join().unwrap();
        check_after_some_room(batch, result, &context);
    }
}

/// 7: the batch stops when the room is smaller than needed. The batch is cancelled,
/// which is rolled back like an error.
pub fn a_batch_that_stops(batch: &mut Batch) {
    batch.start();
    let at = IN_BATCH.len() - 2;
    let result = batch.apply_and_cancel_at(at, true, |disk| {
        disk.leave(4 * MIB);
    });
    let context = "7, a batch that stops with 4 MB of room";
    let code = check_after_little_room(batch, at, result, context);
    // The next file can be refused before the batch sees the cancel.
    let usual = ["error.plan.cancelled", "error.noRoom"];
    if batch.fs != Fs::Apfs && code.is_some_and(|code| !usual.contains(&code.as_str())) {
        batch.add(context, "another error");
    }
}

/// 7 with an error of a file: the last one is locked.
pub fn a_batch_with_a_locked_file(batch: &mut Batch) {
    batch.start();
    let at = IN_BATCH.len() - 1;
    let last = batch.path(&IN_BATCH[at].file_name());
    let Some(shut) = Shut::new(&last, 0o444) else {
        return;
    };
    let result = batch.apply_and_at(at, |disk| {
        disk.leave(4 * MIB);
    });
    drop(shut);
    check_after_little_room(batch, at, result, "7, a locked file with 4 MB of room");
}

/// 3 and 6: the disk gets full during an undo. Each file is as before the undo or as
/// after it, the batch stays when the undo failed, and the same undo then works.
pub fn an_undo_on_a_disk_that_gets_full(batch: &mut Batch, at: usize) {
    batch.start();
    let context = format!("3 and 6, an undo, full before file {at}");
    let id = batch.app.apply(&batch.plan).unwrap().id;
    let mut full = false;
    let disk = &batch.disk;
    let result = batch.app.undo_with(id, &mut |progress| {
        // The writes are the last steps of the undo, one for each file.
        if !full && progress.done + IN_BATCH.len() == progress.total + at {
            full = true;
            disk.fill();
        }
    });
    assert!(full, "{context}: the undo did not get there");
    let failed = result.is_err();
    for (name, entry) in without_clones(files(&batch.disk.dir)) {
        let original = bytes_of(&batch.original[&name]);
        let undone = match failed && batch.fs == Fs::Apfs {
            true => bytes_of(&entry).starts_with(original),
            false => bytes_of(&entry) == original,
        };
        if !undone && entry != batch.applied[&name] {
            batch.add(&context, &format!("{name} is damaged"));
        }
    }
    batch.disk.make_room();
    if failed {
        if history(&batch.app) != [id] {
            batch.add(&context, "the batch is not in the history");
        }
        if let Err(error) = batch.app.undo(id) {
            batch.add(&context, &format!("the next undo: {error}"));
        }
    }
    batch.check_original(&context);
}

/// 5 and 9, with enough room: the files have the bytes that the same write makes on
/// the disk of the computer, and still have them after the disk was connected again.
/// So have the files that share blocks with them.
pub fn what_a_success_stored(batch: &mut Batch) {
    batch.start();
    let context = "5 and 9, a success";
    let own = Journal::new("own-disk");
    let own_dir = std::fs::canonicalize(&own.0).unwrap();
    let mut plans = [
        (batch.disk.dir.join("5"), Vec::new()),
        (own_dir.join("5"), Vec::new()),
    ];
    let mut clones = Tree::new();
    for (dir, changes) in &mut plans {
        std::fs::create_dir(&dir).unwrap();
        for format in FORMATS {
            let bytes = file(format, &short(format), &Tags::plain());
            let path = dir.join(format.file_name());
            std::fs::write(&path, &bytes).unwrap();
            if batch.clones && dir.starts_with(&batch.disk.dir) {
                let clone = format!("5/copy {}", format.file_name());
                batch.disk.clone_of(&path, &clone);
                clones.insert(clone, Entry::File(bytes));
            }
            let mut change = comment(&path, 3000).changes.remove(0);
            change.cover_change = Some(CoverChange {
                old: Vec::new(),
                new: vec![CoverArt {
                    mime: "image/jpeg".to_string(),
                    data: crate::mka_fixture::jpeg_of_len(1, 50_000),
                    kind: CoverKind::Front,
                    description: String::new(),
                }],
            });
            changes.push(change);
        }
        let plan = ChangePlan {
            changes: std::mem::take(changes),
            ..ChangePlan::default()
        };
        let mut journal = VecJournal::new();
        Executor::apply(&plan, &mut journal, std::slice::from_ref(dir)).unwrap();
    }
    let on_disk = plans[0].0.clone();
    let read = |dir: &Path| {
        let mut tree = files(dir);
        tree.retain(|name, _| !name.starts_with("copy "));
        tree
    };
    let written = read(&on_disk);
    let mut differ = differing(&read(&plans[1].0), &written);
    // The image in an MKA gets a new number with each write.
    differ.retain(|name| *name != Format::Mka.file_name());
    if !differ.is_empty() {
        batch.add(context, &format!("other bytes than before: {differ:?}"));
    }
    batch.disk.reconnect();
    let differ = differing(&written, &read(&on_disk));
    if !differ.is_empty() {
        batch.add(context, &format!("not stored: {differ:?}"));
    }
    for (name, entry) in &clones {
        if std::fs::read(batch.path(name)).unwrap() != bytes_of(entry) {
            batch.add(context, &format!("{name} changed"));
        }
    }
    std::fs::remove_dir_all(on_disk).unwrap();
}

// ---------------------------------------------------------------------------
// The tests
// ---------------------------------------------------------------------------
