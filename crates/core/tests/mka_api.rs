//! The public names of MKA support (#1023): `AudioFormat::Matroska` named
//! "MKA", `TagBlockKind::Matroska` named "Matroska", and the block writes
//! that must fail on an MKA until #1024. The other MKA tests go through
//! `name()` so that they build without these variants.

mod mka_fixture;

use mka_fixture::*;
use tagrex_core::model::{AudioFormat, TagBlockContent, TagBlockKind, TagEngine, TagField};

fn tagged_mka() -> Vec<u8> {
    let mut children = standard_head(Some("Song Title"), Some(1_000.0));
    children.push(tags(&[tag(targets_empty(), &[simple("ARTIST", "A")])]));
    children.push(cluster(1, 64));
    mka(&children)
}

#[test]
fn the_new_variants_have_the_names_the_issue_gives() {
    assert_eq!(AudioFormat::Matroska.name(), "MKA");
    assert_eq!(TagBlockKind::Matroska.name(), "Matroska");
}

#[test]
fn the_matroska_block_kind_round_trips_through_its_storage_key() {
    // The journal stores the kind by this key (#47).
    let key = TagBlockKind::Matroska.to_storage_key();
    assert_eq!(
        TagBlockKind::from_storage_key(key),
        Some(TagBlockKind::Matroska)
    );
    for other in TagBlockKind::ALL {
        if other != TagBlockKind::Matroska {
            assert_ne!(other.to_storage_key(), key, "{other:?} has the same key");
        }
    }
}

#[test]
fn an_mka_reads_as_the_matroska_format_with_a_matroska_block() {
    let path = write_temp("mka-api", "read.mka", &tagged_mka());
    let read = TagEngine::read_with_props(&path);
    std::fs::remove_file(&path).ok();
    let read = read.expect("the file reads");
    assert_eq!(read.file.format, AudioFormat::Matroska);
    assert_eq!(read.blocks.len(), 1);
    assert_eq!(read.blocks[0].kind, TagBlockKind::Matroska);
    assert!(read.blocks[0].read_from);
}

#[test]
fn removing_or_writing_the_matroska_block_fails_and_leaves_the_file_unchanged() {
    let original = tagged_mka();

    let path = write_temp("mka-api", "remove.mka", &original);
    let removed = TagEngine::remove_block(&path, TagBlockKind::Matroska);
    let after = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();
    assert!(removed.is_err(), "removing the block must fail until #1024");
    assert!(after == original, "the removal changed the file");

    let content = TagBlockContent {
        tags: [(TagField::Title, "Restored".to_string())]
            .into_iter()
            .collect(),
        covers: Vec::new(),
    };
    let path = write_temp("mka-api", "restore.mka", &original);
    let restored = TagEngine::restore_block(&path, TagBlockKind::Matroska, &content);
    let after = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();
    assert!(restored.is_err(), "writing the block must fail until #1024");
    assert!(after == original, "the write changed the file");
}
