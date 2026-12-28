//! #1078 at the executor: `UndoOptions`, `PlanError::FileMissing` and
//! `UndoReport::missing`. The batch of every kind is tested through the app, in
//! `crates/commands/tests/undo_without_missing.rs`.

use std::path::{Path, PathBuf};

use tagrex_core::journal::{BatchId, UndoJournal, VecJournal};
use tagrex_core::model::{AudioFormat, TagBlockKind, TagEngine, TagField, TrackFile};
use tagrex_core::plan::{
    BlockChange, ChangePlan, Executor, FieldChange, FileChange, PlanError, UndoMode, UndoOptions,
    UndoReport,
};

const OTHERS: UndoOptions = UndoOptions {
    mode: UndoMode::Strict,
    skip_missing: true,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("tagrex-undo-missing-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(std::fs::canonicalize(dir).unwrap())
    }

    /// Five silent MPEG-1 Layer III frames with an ID3v2 and an ID3v1 tag.
    fn mp3(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
        frame.resize(417, 0);
        let mut bytes = frame.repeat(5);
        let mut id3v1 = b"TAGOld title".to_vec();
        id3v1.resize(127, 0);
        id3v1.push(255);
        bytes.extend(id3v1);
        std::fs::write(&path, bytes).unwrap();
        TagEngine::write(&TrackFile {
            path: path.clone(),
            format: AudioFormat::Mp3,
            tags: [
                (TagField::Title, "Old title".to_string()),
                (TagField::Artist, "Old".to_string()),
            ]
            .into(),
        })
        .unwrap();
        path
    }

    fn roots(&self) -> Vec<PathBuf> {
        vec![self.0.clone()]
    }

    /// Every file and folder: `None` for a folder.
    fn tree(&self) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.0.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path.clone());
                    found.push((path, None));
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    found.push((path, Some(bytes)));
                }
            }
        }
        found.sort();
        found
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn artist_change(path: &Path, rename_to: Option<PathBuf>) -> FileChange {
    FileChange {
        path: path.to_path_buf(),
        tag_changes: vec![FieldChange {
            field: TagField::Artist,
            old: Some("Old".to_string()),
            new: Some("New".to_string()),
        }],
        rename_to,
        ..FileChange::default()
    }
}

fn plan(changes: Vec<FileChange>) -> ChangePlan {
    ChangePlan {
        description: "a batch".to_string(),
        changes,
        ..ChangePlan::default()
    }
}

fn undo(
    journal: &mut VecJournal,
    id: BatchId,
    dir: &TempDir,
    options: UndoOptions,
) -> Result<UndoReport, PlanError> {
    Executor::undo_with_options(journal, id, &dir.roots(), options, &mut |_| {})
}

#[track_caller]
fn assert_missing(result: Result<UndoReport, PlanError>, path: &Path) {
    match result {
        Err(PlanError::FileMissing(found)) => assert_eq!(found, path),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_undo_leaves_nothing_out_when_it_is_not_told_to() {
    let options = UndoOptions::default();
    assert_eq!(options.mode, UndoMode::Strict);
    assert!(!options.skip_missing);
    assert!(UndoReport::default().missing.is_empty());
    let error = PlanError::FileMissing(PathBuf::from("Кино/a.mp3")).to_string();
    assert!(error.contains("Кино/a.mp3"), "{error}");
}

#[test]
fn every_undo_without_the_option_names_the_missing_file() {
    let dir = TempDir::new("refused");
    let [a, b] = ["a.mp3", "b.mp3"].map(|name| dir.mp3(name));
    let new = dir.0.join("Sorted/b.mp3");
    let mut journal = VecJournal::new();
    let batch = plan(vec![
        artist_change(&a, None),
        artist_change(&b, Some(new.clone())),
    ]);
    let id = Executor::apply(&batch, &mut journal, &dir.roots())
        .unwrap()
        .id;
    std::fs::remove_file(&new).unwrap();
    let before = dir.tree();

    assert_missing(Executor::undo(&mut journal, id, &dir.roots()), &new);
    let result = Executor::undo_with(&mut journal, id, &dir.roots(), &mut |_| {});
    assert_missing(result, &new);
    for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
        let result = Executor::undo_with_mode(&mut journal, id, &dir.roots(), mode, &mut |_| {});
        assert_missing(result, &new);
        let options = UndoOptions {
            mode,
            ..UndoOptions::default()
        };
        assert_missing(undo(&mut journal, id, &dir, options), &new);
    }
    assert_eq!(dir.tree(), before);
    assert_eq!(journal.batches().unwrap().len(), 1);

    let report = undo(&mut journal, id, &dir, OTHERS).unwrap();
    assert_eq!(report.missing, [new]);
    assert!(report.renamed.is_empty() && report.kept.is_empty());
    assert!(journal.batches().unwrap().is_empty());
    assert!(!b.exists() && !dir.0.join("Sorted").exists());
    let artist = TagEngine::read(&a).unwrap().tags[&TagField::Artist].clone();
    assert_eq!(artist, "Old");
}

/// The batch removed a whole tag block of three files. The two that are there
/// get it back byte for byte, whichever is missing.
#[test]
fn a_removed_tag_block_comes_back_in_the_other_files() {
    for gone in 0..3 {
        let dir = TempDir::new(&format!("blocks-{gone}"));
        let files = ["a.mp3", "b.mp3", "c.mp3"].map(|name| dir.mp3(name));
        let content = |path: &Path| {
            TagEngine::read_block(path, TagBlockKind::Id3v1)
                .unwrap()
                .expect("an ID3v1 tag")
        };
        let before = dir.tree();
        let batch = plan(
            files
                .iter()
                .map(|path| FileChange {
                    path: path.clone(),
                    block_changes: vec![BlockChange::removal(TagBlockKind::Id3v1, content(path))],
                    ..FileChange::default()
                })
                .collect(),
        );
        let mut journal = VecJournal::new();
        let id = Executor::apply(&batch, &mut journal, &dir.roots())
            .unwrap()
            .id;
        std::fs::remove_file(&files[gone]).unwrap();
        assert_missing(Executor::undo(&mut journal, id, &dir.roots()), &files[gone]);
        let report = undo(&mut journal, id, &dir, OTHERS).unwrap();
        assert_eq!(report.missing, [files[gone].clone()]);
        let expected: Vec<_> = before
            .into_iter()
            .filter(|(path, _)| *path != files[gone])
            .collect();
        assert!(dir.tree() == expected, "without file {gone}");
    }
}

/// The progress of an undo that leaves files out still goes up to its total.
#[test]
fn the_progress_of_the_others_counts_up() {
    let dir = TempDir::new("progress");
    let files = ["a.mp3", "b.mp3", "c.mp3"].map(|name| dir.mp3(name));
    let changes = files
        .iter()
        .map(|path| artist_change(path, Some(path.with_extension("new.mp3"))));
    let batch = plan(changes.collect());
    let mut journal = VecJournal::new();
    let id = Executor::apply(&batch, &mut journal, &dir.roots())
        .unwrap()
        .id;
    std::fs::remove_file(files[1].with_extension("new.mp3")).unwrap();
    let mut seen = Vec::new();
    Executor::undo_with_options(&mut journal, id, &dir.roots(), OTHERS, &mut |step| {
        seen.push((step.done, step.total));
    })
    .unwrap();
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|(done, total)| done < total), "{seen:?}");
    assert!(seen.iter().all(|step| step.1 == seen[0].1), "{seen:?}");
    assert!(seen.windows(2).all(|two| two[0].0 <= two[1].0), "{seen:?}");
}
