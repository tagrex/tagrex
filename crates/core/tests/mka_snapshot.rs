//! The snapshot of a Matroska tag block (#1024): `TagEngine::dump_matroska`
//! takes it, `TagEngine::restore_matroska_bytes` puts it back, and the
//! executor puts it back when it undoes a removal whose bytes were kept.
//!
//! In a file of its own because both functions are new in #1024: the other
//! MKA write tests (`mka_write.rs`) build without them. Expected values come
//! from #1024 (criteria 4 and 5) and from how the functions are described
//! for #1024: "an opaque snapshot of the file's Matroska tag block (None
//! when the file has none)" and "puts that snapshot back".

mod mka_fixture;

use std::path::{Path, PathBuf};

use mka_fixture::*;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{TagBlockKind, TagEngine, TagMap};
use tagrex_core::plan::{BlockChange, ChangePlan, Executor, FileChange};

const PREFIX: &str = "mka-snapshot";

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str, bytes: &[u8]) -> Self {
        Self(write_temp(PREFIX, name, bytes))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

fn read(path: &Path) -> TagMap {
    TagEngine::read(path)
        .unwrap_or_else(|error| panic!("{} does not read: {error}", path.display()))
        .tags
}

fn info_title(file: &[u8]) -> Option<String> {
    let (_, segment) = header_and_segment(file, "info title");
    info_title_of(file, &segment)
}

/// A file with no `Tags` and no `Info` `Title`.
fn untagged_file() -> Vec<u8> {
    let mut children = vec![info_with_crc(None), tracks_with_crc()];
    children.extend(two_clusters());
    mka(&children)
}

#[test]
fn dump_matroska_is_none_for_a_file_without_a_block() {
    let file = Temp::new("dump-none.mka", &untagged_file());
    assert_eq!(TagEngine::dump_matroska(file.path()).unwrap(), None);
    let file = Temp::new("dump-some.mka", &rich_common(false).bytes);
    assert!(TagEngine::dump_matroska(file.path()).unwrap().is_some());
}

#[test]
fn a_dump_put_back_after_a_removal_gives_back_the_block() {
    for (label, rich) in [
        ("common", rich_common(false)),
        ("standard", rich_standard(false)),
    ] {
        let file = Temp::new("dump-restore.mka", &rich.bytes);
        let before = read(file.path());
        let dump = TagEngine::dump_matroska(file.path())
            .unwrap()
            .expect("the file has a block");
        TagEngine::remove_block(file.path(), TagBlockKind::Matroska).unwrap();
        TagEngine::restore_matroska_bytes(file.path(), &dump).unwrap();
        let after = file.bytes();
        assert_eq!(read(file.path()), before, "{label}");
        assert_structure_kept(&rich.bytes, &after, label);
        // A snapshot of the block puts the block back: every Tag, the ones
        // limited to a UID and every SimpleTag with them, and the Info Title.
        let (_, segment_before) = header_and_segment(&rich.bytes, label);
        let (_, segment_after) = header_and_segment(&after, label);
        assert!(
            simple_tag_bytes(&rich.bytes, &segment_before)
                == simple_tag_bytes(&after, &segment_after),
            "{label}: the SimpleTags did not come back as they were"
        );
        assert!(
            uid_tags(&rich.bytes, &segment_before) == uid_tags(&after, &segment_after),
            "{label}: the tags limited to a UID did not come back"
        );
        assert_eq!(
            info_title(&after),
            info_title(&rich.bytes),
            "{label}: the Info Title did not come back"
        );
    }
}

// ---------------------------------------------------------------------------
// Criterion 5: undo of a removal whose bytes were kept, through the executor
// ---------------------------------------------------------------------------

#[test]
fn undo_of_a_block_removal_with_its_bytes_gives_back_every_field() {
    for (label, rich) in [
        ("common", rich_common(false)),
        ("standard", rich_standard(false)),
        ("common, unknown size", rich_common(true)),
    ] {
        let dir = temp_path(PREFIX, "undo-remove");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("track.mka");
        std::fs::write(&path, &rich.bytes).unwrap();
        let before = read(&path);
        let content = TagEngine::read_block(&path, TagBlockKind::Matroska)
            .unwrap()
            .expect("the file has a block");
        let mut block = BlockChange::removal(TagBlockKind::Matroska, content);
        block.old_bytes = TagEngine::dump_matroska(&path).unwrap();
        assert!(block.old_bytes.is_some(), "{label}: no snapshot");
        let plan = ChangePlan {
            description: "remove".to_string(),
            changes: vec![FileChange {
                path: path.clone(),
                block_changes: vec![block],
                ..FileChange::default()
            }],
            ..ChangePlan::default()
        };
        let mut journal = VecJournal::new();
        let applied = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir));
        let removed = std::fs::read(&path).unwrap();
        let undone = applied
            .as_ref()
            .ok()
            .map(|batch| Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir)));
        let after = std::fs::read(&path).unwrap();
        let after_tags = TagEngine::read(&path).map(|f| f.tags);
        std::fs::remove_dir_all(&dir).ok();

        applied.unwrap_or_else(|error| panic!("{label}: {error}"));
        let (_, segment) = header_and_segment(&removed, label);
        assert!(segment.all(id::TAGS).is_empty(), "{label}: Tags stayed");
        assert_eq!(info_title(&removed), None, "{label}: Info Title stayed");
        assert_structure_kept(&rich.bytes, &removed, label);

        undone
            .unwrap()
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        assert_eq!(after_tags.unwrap(), before, "{label}: undone");
        assert_structure_kept(&rich.bytes, &after, label);
        assert!(journal.batches().unwrap().is_empty(), "{label}");
    }
}

// ---------------------------------------------------------------------------
// Review 3: files without a SeekHead
// ---------------------------------------------------------------------------

/// (a) The tags between `Info` and `Tracks`; (b) the tags after the cluster.
/// Neither file has a `SeekHead`.
fn without_seek_head() -> Vec<(&'static str, Vec<u8>)> {
    let tags_element = || {
        master_with_crc(
            id::TAGS,
            &[tag(
                targets_empty(),
                &[simple("ARTIST", "Artist A"), simple("ALBUM", "Album X")],
            )],
        )
    };
    vec![
        (
            "tags before tracks",
            mka(&[
                info_with_crc(Some("Song Title")),
                tags_element(),
                tracks_with_crc(),
                cluster_with(1, 0, &audio_bytes(1, 300)),
            ]),
        ),
        (
            "tags after the cluster",
            mka(&[
                info_with_crc(None),
                tracks_with_crc(),
                cluster_with(1, 0, &audio_bytes(1, 300)),
                tags_element(),
            ]),
        ),
    ]
}

#[test]
fn a_dump_put_back_without_a_seek_head_gives_back_the_fields() {
    for (label, original) in without_seek_head() {
        let file = Temp::new("no-seek-head.mka", &original);
        let before = read(file.path());
        assert!(!before.is_empty(), "{label}: the fixture has no fields");
        let dump = TagEngine::dump_matroska(file.path())
            .unwrap()
            .expect("the file has a block");
        TagEngine::remove_block(file.path(), TagBlockKind::Matroska)
            .unwrap_or_else(|error| panic!("{label}: remove: {error}"));
        TagEngine::restore_matroska_bytes(file.path(), &dump)
            .unwrap_or_else(|error| panic!("{label}: restore: {error}"));
        assert_eq!(read(file.path()), before, "{label}");
        assert_structure_kept(&original, &file.bytes(), label);
    }
}

#[test]
fn undo_of_a_block_removal_without_a_seek_head_gives_back_the_fields() {
    for (label, original) in without_seek_head() {
        let dir = temp_path(PREFIX, "no-seek-head");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("track.mka");
        std::fs::write(&path, &original).unwrap();
        let before = read(&path);
        let content = TagEngine::read_block(&path, TagBlockKind::Matroska)
            .unwrap()
            .expect("the file has a block");
        let mut block = BlockChange::removal(TagBlockKind::Matroska, content);
        block.old_bytes = TagEngine::dump_matroska(&path).unwrap();
        let plan = ChangePlan {
            description: "remove".to_string(),
            changes: vec![FileChange {
                path: path.clone(),
                block_changes: vec![block],
                ..FileChange::default()
            }],
            ..ChangePlan::default()
        };
        let mut journal = VecJournal::new();
        let applied = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir));
        let removed = TagEngine::read(&path).map(|f| f.tags);
        let undone = applied
            .as_ref()
            .ok()
            .map(|batch| Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir)));
        let after = std::fs::read(&path).unwrap();
        let after_tags = TagEngine::read(&path).map(|f| f.tags);
        std::fs::remove_dir_all(&dir).ok();

        applied.unwrap_or_else(|error| panic!("{label}: {error}"));
        assert!(removed.unwrap().is_empty(), "{label}: removed");
        undone
            .unwrap()
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        assert_eq!(after_tags.unwrap(), before, "{label}: undone");
        assert_structure_kept(&original, &after, label);
    }
}
