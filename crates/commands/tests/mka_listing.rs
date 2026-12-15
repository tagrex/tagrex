//! MKA files in the library listing (#1023): listed with their tags,
//! properties and a "Matroska" tag block, and a damaged one listed on its own
//! without stopping the rest.
//!
//! The row's `format` is not checked here: the listing spells it as the
//! variant's name (`Flac`), not as `AudioFormat::name` (`FLAC`), and the issue
//! does not say which of the two "MKA" applies to. The core tests check
//! `AudioFormat::name`.

#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::Path;

use mka_fixture::*;
use tagrex_commands::{App, TrackDto};

/// The FLAC of the core tests: STREAMINFO, PADDING, one frame of silence.
const MINIMAL_FLAC: [u8; 76] = [
    0x66, 0x4c, 0x61, 0x43, 0x00, 0x00, 0x00, 0x22, 0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xf8,
    0xc9, 0x18, 0x00, 0xc2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xb8, 0xee,
];

/// A file in the common encoder layout: the title in Info, the rest in one
/// tag with empty Targets. 185 s of stereo 44.1 kHz audio.
fn good_mka() -> Vec<u8> {
    let mut children = standard_head(Some("Song Title"), Some(185_000.0));
    children.push(tags(&[tag(
        targets_empty(),
        &[
            simple("ARTIST", "Artist A"),
            simple("ALBUM", "Album X"),
            simple("PART_NUMBER", "3/12"),
        ],
    )]));
    children.push(cluster(1, 64));
    mka(&children)
}

/// A file whose TagString states 2^56 - 2 bytes.
fn damaged_mka() -> Vec<u8> {
    let mut children = standard_head(Some("Damaged"), Some(1_000.0));
    let simple = master(
        id::SIMPLE_TAG,
        &[
            string(id::TAG_NAME, "ARTIST"),
            el_with_size(id::TAG_STRING, &size_vint_of_len(HUGE_SIZE, 8), b"x"),
        ],
    );
    children.push(tags(&[tag(targets_empty(), &[simple])]));
    children.push(cluster(1, 64));
    mka(&children)
}

fn row<'a>(rows: &'a [TrackDto], name: &str) -> &'a TrackDto {
    rows.iter()
        .find(|row| Path::new(&row.path).file_name().unwrap() == name)
        .unwrap_or_else(|| panic!("{name} is not listed"))
}

#[test]
fn an_mka_file_is_listed_with_its_tags_properties_and_block() {
    let dir = temp_path("mka-listing", "library");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.flac"), MINIMAL_FLAC).unwrap();
    std::fs::write(dir.join("damaged.mka"), damaged_mka()).unwrap();
    std::fs::write(dir.join("good.mka"), good_mka()).unwrap();
    let journal = temp_path("mka-listing", "journal.sqlite");

    let app = App::open(dir.clone(), &journal).unwrap();
    let rows = app.list_tracks();
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_file(&journal).ok();

    assert_eq!(rows.len(), 3, "{rows:?}");

    let good = row(&rows, "good.mka");
    assert!(!good.unreadable, "{good:?}");
    assert_eq!(
        good.tags.get("title").map(String::as_str),
        Some("Song Title")
    );
    assert_eq!(
        good.tags.get("artist").map(String::as_str),
        Some("Artist A")
    );
    assert_eq!(good.tags.get("album").map(String::as_str), Some("Album X"));
    assert_eq!(good.tags.get("track").map(String::as_str), Some("3"));
    assert_eq!(good.tags.get("tracktotal").map(String::as_str), Some("12"));
    assert_eq!(good.duration_secs, Some(185));
    assert_eq!(good.sample_rate_hz, Some(44_100));
    assert_eq!(good.channels, Some(2));
    let blocks: Vec<(&str, bool)> = good
        .tag_blocks
        .iter()
        .map(|block| (block.label.as_str(), block.read_from))
        .collect();
    assert_eq!(blocks, vec![("Matroska", true)]);

    // The damaged file is listed on its own: unreadable, or with the part
    // before the damage, which holds no artist.
    let damaged = row(&rows, "damaged.mka");
    assert!(
        damaged.unreadable || !damaged.tags.contains_key("artist"),
        "{damaged:?}"
    );

    let flac = row(&rows, "a.flac");
    assert!(!flac.unreadable, "{flac:?}");
}
