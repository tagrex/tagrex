//! #1093, criteria 6 and 7 on a nearly full APFS image: a batch writes two files, both
//! get a clone, the room falls, and the third file is refused, or it is read-only. So
//! the batch is rolled back. Shared by the tests whose names start with
//! `low_room_rollback`.
//!
//! With less room than 16 MiB and 6 times the size of a file with its old images,
//! that file is not touched: it has exactly the bytes of the batch. With more room it
//! has its old bytes again. Each [`Case`] knows from the room what has to be.
//!
//! The crate root must have `mod low_room_harness;` and the modules that it names.
#![allow(dead_code)]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::audio_harness::Format;
use crate::low_room::*;
use crate::low_room_harness::*;
use crate::undo_harness::{history, Shut};
use base64::Engine;
use tagrex_commands::{App, CoverArtDto, PlanDto};
use tagrex_core::model::{CoverArt, CoverKind, TagEngine};

/// The change of a batch, for its files as they are now.
pub type Change = fn(&App, &[PathBuf]) -> PlanDto;

/// Three files that differ, and one change of them.
pub struct Case {
    pub name: String,
    files: [String; 3],
    pub original: [Vec<u8>; 3],
    pub applied: [Vec<u8>; 3],
    change: Change,
    /// Whether the third file is read-only. It stops the batch with any room then.
    pub locked: bool,
}

fn plan_of(change: Change, app: &App, paths: &[PathBuf]) -> PlanDto {
    let plan = change(app, paths);
    let changes = plan.changes.iter();
    let order: Vec<_> = changes.map(|change| PathBuf::from(&change.path)).collect();
    assert_eq!(order, paths, "the order of the writes");
    plan
}

impl Case {
    /// `bytes` gives the file with a number from 1 to 3. The good bytes are made on
    /// the disk of the computer. The files are what one apply and one undo made of
    /// those of `bytes`.
    pub fn new(
        name: String,
        format: Format,
        change: Change,
        bytes: impl Fn(u32) -> Vec<u8>,
    ) -> Self {
        let own = Journal::new(&format!("good-{format:?}"));
        let dir = std::fs::canonicalize(&own.0).unwrap().join("library");
        std::fs::create_dir(&dir).unwrap();
        let files = [1, 2, 3].map(|n| format!("{n} {}", format.file_name()));
        let paths = files.each_ref().map(|name| dir.join(name));
        for (path, n) in paths.iter().zip(1..) {
            std::fs::write(path, bytes(n)).unwrap();
        }
        let read = || paths.each_ref().map(|path| std::fs::read(path).unwrap());
        let mut app = own.open(&dir);
        let mut apply_and_undo = || {
            let plan = plan_of(change, &app, &paths);
            let id = app.apply(&plan).unwrap().id;
            let applied = read();
            app.undo(id).unwrap();
            [read(), applied]
        };
        let [first, _] = apply_and_undo();
        let [original, applied] = apply_and_undo();
        assert!(original == first, "{name}: an undo gives the same bytes");
        assert!(original != applied, "{name}: nothing is written");
        Self {
            name,
            files,
            original,
            applied,
            change,
            locked: false,
        }
    }

    pub fn with_a_locked_file(self) -> Self {
        Self {
            locked: true,
            ..self
        }
    }

    /// Whether file `n` keeps the bytes of the batch when it is rolled back with this
    /// room. `None` near the limit: the disk states its room with some hundred KB more
    /// or less, and each file that comes back takes some of it.
    pub fn keeps(&self, n: usize, room: u64) -> Option<bool> {
        let both = |n: usize| (self.original[n].len() + self.applied[n].len()) as u64;
        // The old images are a part of the original file. One that lost them is
        // smaller, and one that has new ones is larger.
        let least = 16 * MIB + 6 * self.original[n].len() as u64;
        let most = 16 * MIB + 6 * both(n);
        if room + MIB < least {
            Some(true)
        } else if room > most + both(0) + both(1) + MIB {
            Some(false)
        } else {
            None
        }
    }

    /// Roll the batch back with about `room` bytes of room, and add what is wrong
    /// then. Gives the number of files that keep the bytes of the batch.
    ///
    /// `temp` is a folder on the disk that is the one for temporary files during the
    /// batch. No other test of the program may run then.
    pub fn roll_back(
        &self,
        disk: &Disk,
        room: u64,
        temp: Option<&Path>,
        wrong: &mut Vec<String>,
    ) -> usize {
        let context = format!("{}, {} KB of room", self.name, room / 1024);
        let mut add = |what: String| wrong.push(format!("{context}: {what}"));
        let (original, applied) = (&self.original, &self.applied);
        disk.make_room();
        for name in disk.names() {
            std::fs::remove_file(disk.dir.join(name)).unwrap();
        }
        let paths = [0, 1, 2].map(|n| disk.file(&self.files[n], &original[n]));
        let journal = Journal::new("rollback");
        let mut app = journal.open(&disk.dir);
        let plan = plan_of(self.change, &app, &paths);
        let read = |paths: &[PathBuf]| -> Vec<Vec<u8>> {
            let read = |path: &PathBuf| std::fs::read(path).unwrap();
            paths.iter().map(read).collect()
        };

        let shut = self.locked.then(|| Shut::new(&paths[2], 0o444));
        if matches!(shut, Some(None)) {
            // This user can write each file.
            return 0;
        }
        // Before the write of the third file.
        let stated = Cell::new(0);
        let mut clones = Vec::new();
        let old_temp = std::env::var_os("TMPDIR");
        if let Some(temp) = temp {
            std::env::set_var("TMPDIR", temp);
        }
        let result = apply_and_at(&mut app, &plan, 2, &AtomicBool::new(false), || {
            for (path, n) in paths.iter().zip(1..=2) {
                assert!(
                    std::fs::read(path).unwrap() == applied[n - 1],
                    "{context}: file {n} is not written yet"
                );
                clones.push(disk.clone_of(path, &format!("clone {n}")));
            }
            stated.set(disk.leave(room));
        });
        drop(shut);
        if temp.is_some() {
            match old_temp {
                Some(old) => std::env::set_var("TMPDIR", old),
                None => std::env::remove_var("TMPDIR"),
            }
        }
        let code = match result {
            Err(error) => code_of(error),
            Ok(_) => {
                add("no error".to_string());
                return 0;
            }
        };
        let mut names = self.files.to_vec();
        names.extend(["clone 1".to_string(), "clone 2".to_string()]);
        if disk.names() != names {
            add(format!("other files: {:?}", disk.names()));
        }
        if let Some(temp) = temp {
            let left: Vec<_> = std::fs::read_dir(temp).unwrap().collect();
            if !left.is_empty() {
                add(format!("temporary files: {left:?}"));
            }
        }
        let check = |when: &str, add: &mut dyn FnMut(String)| -> usize {
            let mut kept = 0;
            for (n, now) in read(&paths).iter().enumerate() {
                if *now == original[n] {
                    continue;
                }
                kept += 1;
                // The batch did not write the third file.
                if n == 2 || *now != applied[n] {
                    add(format!(
                        "{when}, file {}: {} (as before), {} (as the batch wrote it)",
                        n + 1,
                        difference(&original[n], now),
                        difference(&applied[n], now)
                    ));
                }
            }
            for n in 0..2 {
                let now = std::fs::read(&paths[n]).unwrap();
                let keeps = self.keeps(n, stated.get());
                if keeps.is_some_and(|keeps| keeps == (now == original[n])) {
                    let what = if keeps == Some(true) {
                        "put back"
                    } else {
                        "not put back"
                    };
                    let (n, stated) = (n + 1, stated.get());
                    add(format!(
                        "{when}, file {n} is {what} with {stated} bytes of room"
                    ));
                }
            }
            for (clone, n) in read(&clones).iter().zip(0..) {
                if *clone != applied[n] {
                    add(format!("{when}, the clone of file {} changed", n + 1));
                }
            }
            kept
        };
        check("after the error", &mut add);
        // What the system still had in memory is gone then.
        disk.reconnect();
        let kept = check("after a reconnect", &mut add);
        let incomplete = code == "error.plan.rollbackIncomplete";
        if (kept > 0) != incomplete {
            add(format!(
                "{kept} files have the bytes of the batch, but: {code}"
            ));
        }
        if !incomplete && !self.locked && code != "error.noRoom" {
            add(format!("another error: {code}"));
        }
        let batches = history(&app);
        if batches.len() != usize::from(incomplete) {
            add(format!(
                "{} batches in the history, but: {code}",
                batches.len()
            ));
        }
        disk.make_room();
        if let Some(id) = batches.first() {
            if let Err(error) = app.undo(*id) {
                add(format!("the undo: {error}"));
            }
            for when in ["after the undo", "after the undo and a reconnect"] {
                for (n, now) in read(&paths).iter().enumerate() {
                    if *now != original[n] {
                        let difference = difference(&original[n], now);
                        add(format!("{when}, file {}: {difference}", n + 1));
                    }
                }
                if when == "after the undo" {
                    disk.reconnect();
                }
            }
        }
        kept
    }
}

pub fn long_comments(app: &App, paths: &[PathBuf]) -> PlanDto {
    let value = "Длинный комментарий ".repeat(400);
    edits(app, paths, "comment", value.trim_end())
}

pub fn no_images(app: &App, paths: &[PathBuf]) -> PlanDto {
    app.preview_cover_remove(paths).unwrap()
}

/// Files of about `bytes` that get a long comment.
pub fn comments(format: Format, bytes: u64) -> Case {
    let name = format!("{format:?} of {} KB", bytes / 1024);
    Case::new(name, format, long_comments, |n| audio_of(format, bytes, n))
}

/// Bytes that look like an image. No part is like another one, so a block at a wrong
/// place shows.
pub fn image_data(seed: u32, len: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    let mut data = vec![0xFF, 0xD8];
    data.extend((0..len - 4).map(|_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 24) as u8 & 0x7F
    }));
    data.extend([0xFF, 0xD9]);
    data
}

/// A file with about `bytes` of audio and a cover of `cover` bytes.
pub fn with_cover(format: Format, bytes: u64, cover: u64, n: u32) -> Vec<u8> {
    let file = format!("{n}-{}", format.file_name());
    let audio = audio_of(format, bytes, n);
    let path = crate::mka_fixture::write_temp("rollback-cover", &file, &audio);
    let image = CoverArt {
        mime: "image/jpeg".to_string(),
        data: image_data(n, cover),
        kind: CoverKind::Front,
        description: String::new(),
    };
    TagEngine::write_covers(&path, &[image]).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    bytes
}

/// A long comment and another cover of 1 MiB, in one change of each file.
pub fn fields_and_images(app: &App, paths: &[PathBuf]) -> PlanDto {
    let cover = CoverArtDto {
        mime: "image/jpeg".to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(image_data(9, MIB)),
        kind: "front".to_string(),
        description: String::new(),
    };
    let mut plan = long_comments(app, paths);
    let covers = app
        .preview_cover_set(paths, std::slice::from_ref(&cover))
        .unwrap();
    for (change, other) in plan.changes.iter_mut().zip(covers.changes) {
        assert_eq!(change.path, other.path);
        let new = &other.cover_change.as_ref().unwrap().new;
        assert!(*new == [cover.clone()], "the cover is written as it is");
        change.cover_change = other.cover_change;
    }
    plan
}

/// Files of about `bytes` and a cover of `cover` bytes, which the batch removes.
pub fn covers_removed(format: Format, bytes: u64, cover: u64) -> Case {
    let (size, shown) = (bytes / 1024, cover / 1024);
    let name = format!("{format:?} of {size} KB without its cover of {shown} KB");
    let case = Case::new(name, format, no_images, |n| {
        with_cover(format, bytes, cover, n)
    });
    for (original, applied) in case.original.iter().zip(&case.applied) {
        // An M4A keeps its length: the room of the image becomes free room in it.
        let shorter = original.len().saturating_sub(applied.len()) as u64;
        assert!(
            shorter >= cover || format == Format::M4a,
            "{}: {shorter} bytes shorter",
            case.name
        );
    }
    case
}
