//! #1081: how an undo knows the file of the batch at its old name, for the cases that
//! the review found.

mod lyrics_fixture;
mod mka_fixture;

use std::path::{Path, PathBuf};

use lyrics_fixture::iff_chunk;
use tagrex_core::journal::{
    AppliedBatch, AppliedFile, BatchId, JournalError, SqliteJournal, UndoJournal,
};
use tagrex_core::model::{CoverArt, CoverKind, TagEngine, TagField};
use tagrex_core::plan::{
    ChangePlan, CoverChange, Executor, FieldChange, FileChange, PlanError, UndoMode,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("tagrex-old-name-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(std::fs::canonicalize(dir).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A WAV with two million bytes of samples, silent at both ends.
fn stem(path: &Path, sound: u8, artist: &str) {
    let mut samples = vec![0u8; 2_000_000];
    samples[500_000..1_500_000].fill(sound);
    let format = [1, 0, 2, 0, 0x44, 0xac, 0, 0, 0x10, 0xb1, 2, 0, 4, 0, 16, 0];
    let mut body = b"WAVE".to_vec();
    body.extend(iff_chunk(b"fmt ", &format, true));
    body.extend(iff_chunk(b"data", &samples, true));
    std::fs::write(path, iff_chunk(b"RIFF", &body, true)).unwrap();
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(TagField::Artist, artist.to_string());
    TagEngine::write(&file).unwrap();
}

fn artist(path: &Path) -> Option<String> {
    let tags = TagEngine::read(path).unwrap().tags;
    tags.get(&TagField::Artist).cloned()
}

fn rename_with_artist(old: &Path, new: &Path) -> FileChange {
    FileChange {
        path: old.to_path_buf(),
        tag_changes: vec![FieldChange {
            field: TagField::Artist,
            old: artist(old),
            new: Some("Batch".to_string()),
        }],
        rename_to: Some(new.to_path_buf()),
        ..FileChange::default()
    }
}

fn plan(changes: Vec<FileChange>) -> ChangePlan {
    ChangePlan {
        changes,
        ..ChangePlan::default()
    }
}

#[test]
fn a_file_that_differs_only_in_the_middle_is_another_file() {
    let dir = TempDir::new("stems");
    let (old, new) = (dir.0.join("take.wav"), dir.0.join("take final.wav"));
    stem(&old, 1, "Before");
    let mut journal = SqliteJournal::open(&dir.0.join("journal.sqlite")).unwrap();
    let roots = std::slice::from_ref(&dir.0);
    let plan = plan(vec![rename_with_artist(&old, &new)]);
    let id = Executor::apply(&plan, &mut journal, roots).unwrap().id;
    let time = std::fs::metadata(&new).unwrap().modified().unwrap();
    let len = std::fs::metadata(&new).unwrap().len();
    std::fs::remove_file(&new).unwrap();

    // The same length, the same ends, the same artist and the same time.
    stem(&old, 9, "Batch");
    assert_eq!(std::fs::metadata(&old).unwrap().len(), len);
    let file = std::fs::File::options().write(true).open(&old).unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    let refused = Executor::undo(&mut journal, id, roots);
    assert!(matches!(refused, Err(PlanError::ChangedSinceApplied(path)) if path == old));
    assert_eq!(artist(&old).as_deref(), Some("Batch"));
}

/// A journal with one batch. The old cover of the change `broken` does not fit into a
/// FLAC file: an undo stops after the fields of that file and before its cover.
#[derive(Default)]
struct Broken {
    batch: Option<AppliedBatch>,
    broken: Option<usize>,
}

impl UndoJournal for Broken {
    fn record(&mut self, batch: &AppliedBatch) -> Result<BatchId, JournalError> {
        self.batch = Some(batch.clone());
        Ok(batch.id)
    }

    fn batches(&self) -> Result<Vec<AppliedBatch>, JournalError> {
        let mut batches: Vec<_> = self.batch.iter().cloned().collect();
        if let (Some(batch), Some(at)) = (batches.first_mut(), self.broken) {
            let cover = batch.plan.changes[at].cover_change.as_mut().unwrap();
            cover.old[0].data.resize(17 << 20, 7);
        }
        Ok(batches)
    }

    fn finish(&mut self, id: BatchId, batch: &AppliedBatch) -> Result<(), JournalError> {
        self.batch = Some(AppliedBatch {
            id,
            ..batch.clone()
        });
        Ok(())
    }

    fn set_applied_files(
        &mut self,
        _id: BatchId,
        files: &[AppliedFile],
    ) -> Result<(), JournalError> {
        self.batch.as_mut().unwrap().applied_files = files.to_vec();
        Ok(())
    }

    fn rollback(&mut self, _id: BatchId) -> Result<(), JournalError> {
        self.batch = None;
        Ok(())
    }
}

/// A FLAC file with a cover, and the change that removes it, with a new artist and name.
fn covered(old: &Path, new: &Path) -> (FileChange, CoverArt) {
    flac(old, "Before");
    let cover = CoverArt {
        mime: "image/png".to_string(),
        kind: CoverKind::Front,
        description: String::new(),
        data: b"\x89PNG\r\n\x1a\n old cover".to_vec(),
    };
    TagEngine::write_covers(old, std::slice::from_ref(&cover)).unwrap();
    let mut change = rename_with_artist(old, new);
    change.cover_change = Some(CoverChange {
        old: TagEngine::read_covers(old).unwrap(),
        new: Vec::new(),
    });
    (change, cover)
}

fn flac(path: &Path, artist: &str) {
    let bytes = lyrics_fixture::file_with_lyrics(lyrics_fixture::Kind::Flac, None, &[]);
    std::fs::write(path, bytes).unwrap();
    set_artist(path, artist);
}

/// A different file with the artist that the batch wrote.
fn another_song(path: &Path) {
    flac(path, "Batch");
    let mut file = TagEngine::read(path).unwrap();
    let title = "Another song".to_string();
    file.tags.insert(TagField::Title, title);
    TagEngine::write(&file).unwrap();
}

fn set_artist(path: &Path, artist: &str) {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(TagField::Artist, artist.to_string());
    TagEngine::write(&file).unwrap();
}

#[test]
fn an_undo_that_stopped_inside_a_file_is_finished_without_a_question() {
    for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
        let dir = TempDir::new(&format!("inside-{mode:?}"));
        let (old, new) = (dir.0.join("a.flac"), dir.0.join("b.flac"));
        let (change, cover) = covered(&old, &new);
        let mut journal = Broken::default();
        let roots = std::slice::from_ref(&dir.0);
        let id = Executor::apply(&plan(vec![change]), &mut journal, roots)
            .unwrap()
            .id;

        journal.broken = Some(0);
        let stopped = Executor::undo(&mut journal, id, roots);
        assert!(
            matches!(stopped, Err(PlanError::UndoIncomplete { .. })),
            "{stopped:?}"
        );
        // Neither as the batch left it nor as before.
        assert_eq!(artist(&old).as_deref(), Some("Before"));
        assert_eq!(TagEngine::read_covers(&old).unwrap(), []);

        journal.broken = None;
        let report = Executor::undo_with_mode(&mut journal, id, roots, mode, &mut |_| {}).unwrap();
        assert!(
            report.kept.is_empty() && report.kept_covers.is_empty(),
            "{report:?}"
        );
        assert_eq!(TagEngine::read_covers(&old).unwrap(), [cover]);
        assert!(journal.batch.is_none());
    }
}

/// A file whose newer value was kept is not complete: the next undo asks about it
/// again, and names it or puts the old value back.
#[test]
fn a_value_that_was_kept_before_a_stop_is_asked_about_again() {
    for mode in [UndoMode::KeepChanged, UndoMode::Overwrite] {
        let dir = TempDir::new(&format!("kept-{mode:?}"));
        let (old, new) = (dir.0.join("a.flac"), dir.0.join("b.flac"));
        flac(&old, "Before");
        let edited = rename_with_artist(&old, &new);
        let (second, _) = covered(&dir.0.join("c.flac"), &dir.0.join("d.flac"));
        let mut journal = Broken::default();
        let roots = std::slice::from_ref(&dir.0);
        let plan = plan(vec![edited, second]);
        let id = Executor::apply(&plan, &mut journal, roots).unwrap().id;
        set_artist(&new, "Edited");

        journal.broken = Some(1);
        let keep = UndoMode::KeepChanged;
        let stopped = Executor::undo_with_mode(&mut journal, id, roots, keep, &mut |_| {});
        assert!(
            matches!(stopped, Err(PlanError::UndoIncomplete { .. })),
            "{stopped:?}"
        );
        assert_eq!(artist(&old).as_deref(), Some("Edited"));

        journal.broken = None;
        let refused = Executor::undo(&mut journal, id, roots);
        assert!(matches!(refused, Err(PlanError::ChangedSinceApplied(path)) if path == old));
        let report = Executor::undo_with_mode(&mut journal, id, roots, mode, &mut |_| {}).unwrap();
        let kept = mode == UndoMode::KeepChanged;
        assert_eq!(report.kept.len(), usize::from(kept));
        let expected = if kept { "Edited" } else { "Before" };
        assert_eq!(artist(&old).as_deref(), Some(expected));
    }
}

/// "Overwrite" was the answer for the undo that stopped. A different file that it did
/// not reach is asked about again.
#[test]
fn a_different_file_that_a_stopped_undo_did_not_reach_is_asked_about_again() {
    let dir = TempDir::new("not-reached");
    let (old, new) = (dir.0.join("a.flac"), dir.0.join("b.flac"));
    let (first, _) = covered(&dir.0.join("c.flac"), &dir.0.join("d.flac"));
    flac(&old, "Before");
    let plan = plan(vec![first, rename_with_artist(&old, &new)]);
    let mut journal = Broken::default();
    let roots = std::slice::from_ref(&dir.0);
    let id = Executor::apply(&plan, &mut journal, roots).unwrap().id;
    std::fs::remove_file(&new).unwrap();
    another_song(&old);
    let bytes = std::fs::read(&old).unwrap();

    journal.broken = Some(0);
    let over = UndoMode::Overwrite;
    let stopped = Executor::undo_with_mode(&mut journal, id, roots, over, &mut |_| {});
    assert!(
        matches!(stopped, Err(PlanError::UndoIncomplete { .. })),
        "{stopped:?}"
    );
    journal.broken = None;
    let refused = Executor::undo(&mut journal, id, roots);
    assert!(matches!(refused, Err(PlanError::ChangedSinceApplied(path)) if path == old));
    assert_eq!(std::fs::read(&old).unwrap(), bytes);
}

/// The same when the write into the different file failed and left it as it was.
#[cfg(unix)]
#[test]
fn a_different_file_that_could_not_be_written_is_asked_about_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("not-written");
    let journal_dir = TempDir::new("not-written-journal");
    let (old, new) = (dir.0.join("a.flac"), dir.0.join("b.flac"));
    flac(&old, "Before");
    let mut journal = SqliteJournal::open(&journal_dir.0.join("journal.sqlite")).unwrap();
    let roots = std::slice::from_ref(&dir.0);
    let plan = plan(vec![rename_with_artist(&old, &new)]);
    let id = Executor::apply(&plan, &mut journal, roots).unwrap().id;
    let applied = std::fs::read(&new).unwrap();
    std::fs::remove_file(&new).unwrap();
    another_song(&old);
    let bytes = std::fs::read(&old).unwrap();
    assert_ne!(bytes, applied);

    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(&old, 0o444);
    mode(&dir.0, 0o555);
    // Root can write all the same, and then there is nothing to test.
    let stops = std::fs::File::options().write(true).open(&old).is_err();
    let over = UndoMode::Overwrite;
    let stopped =
        stops.then(|| Executor::undo_with_mode(&mut journal, id, roots, over, &mut |_| {}));
    mode(&dir.0, 0o755);
    mode(&old, 0o644);
    let Some(stopped) = stopped else {
        return;
    };
    assert!(stopped.is_err(), "{stopped:?}");
    let refused = Executor::undo(&mut journal, id, roots);
    assert!(matches!(refused, Err(PlanError::ChangedSinceApplied(path)) if path == old));
    assert_eq!(std::fs::read(&old).unwrap(), bytes);
}

/// What the next undo knows the files by survives a restart.
#[test]
fn the_fingerprints_of_a_batch_can_be_replaced() {
    let dir = TempDir::new("replace");
    let (old, new) = (dir.0.join("a.wav"), dir.0.join("b.wav"));
    stem(&old, 1, "Before");
    let path = dir.0.join("journal.sqlite");
    let mut journal = SqliteJournal::open(&path).unwrap();
    let roots = std::slice::from_ref(&dir.0);
    let id = Executor::apply(
        &plan(vec![rename_with_artist(&old, &new)]),
        &mut journal,
        roots,
    )
    .unwrap()
    .id;
    let files = journal.batch(id).unwrap().unwrap().applied_files;
    assert_eq!(files.len(), 1);
    assert!(files[0].path == new && !files[0].whole && !files[0].put_back);

    let put_back = AppliedFile {
        put_back: true,
        ..files[0].clone()
    };
    journal
        .set_applied_files(id, std::slice::from_ref(&put_back))
        .unwrap();
    drop(journal);
    let journal = SqliteJournal::open(&path).unwrap();
    assert_eq!(
        journal.batch(id).unwrap().unwrap().applied_files,
        [put_back]
    );
}
