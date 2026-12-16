//! The public names of MKA support (#1023): `AudioFormat::Matroska` named
//! "MKA", `TagBlockKind::Matroska` named "Matroska", and the block writes on
//! an MKA: those of the Matroska block go through since #1024, those of any
//! other kind fail and leave the file unchanged. The other MKA tests of
//! #1023 go through `name()` so that they build without these variants.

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

/// #1024 criterion 4: the removal leaves no Matroska block.
#[test]
fn removing_the_matroska_block_leaves_none() {
    let path = write_temp("mka-api", "remove.mka", &tagged_mka());
    let removed = TagEngine::remove_block(&path, TagBlockKind::Matroska);
    let read = TagEngine::read_with_props(&path);
    std::fs::remove_file(&path).ok();
    removed.expect("the removal goes through since #1024");
    let read = read.expect("the file reads after the removal");
    assert!(read.blocks.is_empty(), "{:?}", read.blocks);
    assert!(read.file.tags.is_empty(), "{:?}", read.file.tags);
}

/// #1024: `write_block` writes the block's fields.
#[test]
fn writing_the_matroska_block_writes_its_fields() {
    let content = TagBlockContent {
        tags: [(TagField::Title, "Restored".to_string())]
            .into_iter()
            .collect(),
        covers: Vec::new(),
    };
    let path = write_temp("mka-api", "write-block.mka", &tagged_mka());
    let written = TagEngine::write_block(&path, TagBlockKind::Matroska, None, &content);
    let read = TagEngine::read(&path);
    std::fs::remove_file(&path).ok();
    written.expect("the block write goes through since #1024");
    assert_eq!(read.expect("the file reads").tags, content.tags);
}

/// An MKA holds no other kind of block (#1023): removing one fails and leaves
/// the file unchanged. Writing one is checked in `mka_read.rs`.
#[test]
fn removing_another_kind_of_block_from_an_mka_fails_and_leaves_it_unchanged() {
    let original = tagged_mka();
    for kind in TagBlockKind::ALL {
        let path = write_temp("mka-api", "remove-other.mka", &original);
        let removed = TagEngine::remove_block(&path, kind);
        let after = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(removed.is_err(), "{kind:?}: the removal must fail");
        assert!(after == original, "{kind:?}: the removal changed the file");
    }
}
