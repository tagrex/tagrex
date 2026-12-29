//! A library on a disk image for the tests of #1093, with the journal on the disk
//! of the computer: a journal on a full disk is not a part of the issue.
//!
//! The crate root must have the modules that `audio_harness` names, and
//! `#[path = "../../core/tests/low_room/mod.rs"] mod low_room;`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::audio_harness::*;
use crate::lyrics_harness::tree;
use crate::undo_harness::{answer, code, Tree};
use serde_json::Value;
use tagrex_commands::{App, AppError, PlanDto, TagEditDto};
use tagrex_core::model::TagField;
use tagrex_core::plan::{ChangePlan, FieldChange, FileChange};

/// Frames of `format` for a file of about `bytes`.
pub fn audio_of(format: Format, bytes: u64, seed: u32) -> Vec<u8> {
    let one = file(format, &audio(format, 100, seed), &Tags::plain()).len() as u64;
    let frames = (bytes * 100 / one + 1) as usize;
    file(format, &audio(format, frames, seed), &Tags::plain())
}

/// The folder of the journal, outside the disk.
pub struct Journal(pub PathBuf);

impl Journal {
    pub fn new(name: &str) -> Self {
        let dir = crate::mka_fixture::temp_path("low-room-journal", name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn open(&self, dir: &Path) -> App {
        App::open(dir, &self.0.join("journal.sqlite")).unwrap()
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn edits(app: &App, paths: &[PathBuf], field: &str, value: &str) -> PlanDto {
    let edits: Vec<TagEditDto> = paths
        .iter()
        .map(|path| crate::lyrics_harness::edit(path, field, value))
        .collect();
    let plan = app.preview_tag_edits(&edits).unwrap();
    assert_eq!(plan.changes.len(), paths.len());
    plan
}

/// The code of an error, as the interface gets it.
pub fn code_of(error: AppError) -> String {
    let answer: Value = answer(error);
    code(&answer).to_string()
}

/// The files of `dir`, without what macOS adds on a disk without attributes.
pub fn files(dir: &Path) -> Tree {
    let mut tree = tree(dir);
    tree.retain(|name, _| {
        !Path::new(name)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("._")
    });
    tree
}

/// Apply `plan`. Before the write of its file number `at` (from 0), `then` runs,
/// after the checks of the whole batch.
pub fn apply_and_at(
    app: &mut App,
    plan: &PlanDto,
    at: usize,
    cancel: &AtomicBool,
    mut then: impl FnMut(),
) -> Result<i64, AppError> {
    let first = plan.changes.len();
    let mut done = false;
    let batch = app.apply_with(
        plan,
        &mut |progress| {
            if !done && progress.done == first + at {
                done = true;
                then();
            }
        },
        cancel,
    );
    assert!(done, "the batch did not get to file {at}");
    batch.map(|batch| batch.id)
}

/// A plan that writes a comment of `len` bytes.
pub fn comment(path: &Path, len: u64) -> ChangePlan {
    ChangePlan {
        description: "Batch".to_string(),
        changes: vec![FileChange {
            path: path.to_path_buf(),
            tag_changes: vec![FieldChange {
                field: TagField::Comment,
                old: None,
                new: Some("Words of a comment. ".repeat(len as usize / 20)),
            }],
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    }
}

pub fn difference(before: &[u8], now: &[u8]) -> String {
    let differ = before.iter().zip(now).filter(|(a, b)| a != b).count();
    format!(
        "{} bytes, not {}, and {differ} of them are other ones",
        now.len(),
        before.len()
    )
}

#[track_caller]
pub fn assert_none(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} errors:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
