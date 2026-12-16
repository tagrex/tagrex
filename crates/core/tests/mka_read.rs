//! Reading the tags, audio properties and covers of MKA files (#1023).
//!
//! Every file is built here from bytes by `mka_fixture`, from RFC 9559 and
//! the rules of the issue, so no encoder is needed. Expected values come from
//! the field table of #1023, from RFC 9559 and RFC 8794 for defaults and
//! padding, and from the app's own rule for several values of one field
//! (`multi_value_separator`, #46 and #609).

mod mka_fixture;

use std::path::{Path, PathBuf};

use mka_fixture::*;
use tagrex_core::journal::VecJournal;
use tagrex_core::model::{
    multi_value_separator, CoverArt, CoverKind, TagBlockContent, TagBlockKind, TagEngine, TagField,
    TagMap, TrackRead,
};
use tagrex_core::plan::{ChangePlan, Executor, FieldChange, FileChange};
use tagrex_core::scanner::{is_supported_audio, scan, ScanOptions};

const PREFIX: &str = "mka-read";

fn custom(name: &str) -> TagField {
    TagField::Custom(name.to_string())
}

fn map(pairs: &[(TagField, &str)]) -> TagMap {
    pairs
        .iter()
        .map(|(field, value)| (field.clone(), (*value).to_string()))
        .collect()
}

/// Two values joined the way the app joins several values of one field.
fn joined(values: &[&str]) -> String {
    values.join(&multi_value_separator())
}

/// Write `bytes` as `name`, read it with `read_with_props`, remove the file.
fn read_props(name: &str, bytes: &[u8]) -> TrackRead {
    let path = write_temp(PREFIX, name, bytes);
    let result = TagEngine::read_with_props(&path);
    std::fs::remove_file(&path).ok();
    result.unwrap_or_else(|error| panic!("{name} did not read: {error}"))
}

fn read_tags(name: &str, bytes: &[u8]) -> TagMap {
    let path = write_temp(PREFIX, name, bytes);
    let result = TagEngine::read(&path);
    std::fs::remove_file(&path).ok();
    result
        .unwrap_or_else(|error| panic!("{name} did not read: {error}"))
        .tags
}

fn read_covers(name: &str, bytes: &[u8]) -> (Vec<CoverArt>, Option<CoverArt>) {
    let path = write_temp(PREFIX, name, bytes);
    let covers = TagEngine::read_covers(&path);
    let cover = TagEngine::read_cover(&path);
    std::fs::remove_file(&path).ok();
    (
        covers.unwrap_or_else(|error| panic!("{name}: read_covers failed: {error}")),
        cover.unwrap_or_else(|error| panic!("{name}: read_cover failed: {error}")),
    )
}

/// A file of `segment_children` after the ordinary head, with a cluster of
/// audio at the end.
fn file_with(title: Option<&str>, tag_elements: &[Vec<u8>]) -> Vec<u8> {
    let mut children = standard_head(title, Some(185_000.0));
    children.push(tags(tag_elements));
    children.push(cluster(1, 64));
    mka(&children)
}

// ---------------------------------------------------------------------------
// The two layouts of the field table
// ---------------------------------------------------------------------------

/// Every row of the standard layout column, each field at the level the table
/// names, with "at 30, else at 50" taken from 30 for some fields and from 50
/// for others.
fn standard_full() -> Vec<u8> {
    file_with(
        None,
        &[
            tag(
                targets_level_named(50, "ALBUM"),
                &[
                    simple("TITLE", "The Album"),
                    simple("ARTIST", "Album Artist"),
                    simple("TOTAL_PARTS", "12"),
                    simple("DATE_RELEASED", "2019-05-03"),
                    simple("GENRE", "Album Genre"),
                    simple("COMMENT", "Album comment"),
                    simple("URL", "https://example.com/album"),
                    simple("LABEL", "Label One"),
                    simple("CATALOG_NUMBER", "CAT-001"),
                    simple("ORIGINAL_MEDIA_TYPE", "Vinyl"),
                ],
            ),
            tag(
                targets_level_named(30, "TRACK"),
                &[
                    simple("TITLE", "Track Title"),
                    simple("ARTIST", "Track Artist"),
                    simple("PART_NUMBER", "3"),
                    simple("GENRE", "Deep House"),
                    simple("COMPOSER", "Track Composer"),
                    simple("BPM", "124"),
                    simple("ISRC", "GBAYE0601498"),
                    simple("INITIAL_KEY", "8A"),
                    simple("MOOD", "Calm"),
                ],
            ),
        ],
    )
}

#[test]
fn standard_layout_reads_every_row_of_the_table() {
    let tags = read_tags("standard.mka", &standard_full());
    assert_eq!(
        tags,
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Artist, "Track Artist"),
            (TagField::Album, "The Album"),
            (TagField::AlbumArtist, "Album Artist"),
            (TagField::TrackNumber, "3"),
            (TagField::TrackTotal, "12"),
            (TagField::Year, "2019-05-03"),
            (TagField::Genre, "Deep House"),
            (TagField::Comment, "Album comment"),
            (TagField::Composer, "Track Composer"),
            (TagField::Bpm, "124"),
            (TagField::Isrc, "GBAYE0601498"),
            (TagField::Url, "https://example.com/album"),
            (TagField::Publisher, "Label One"),
            (TagField::InitialKey, "8A"),
            (TagField::CatalogNumber, "CAT-001"),
            (TagField::MediaType, "Vinyl"),
            (custom("MOOD"), "Calm"),
        ])
    );
}

#[test]
fn standard_layout_with_a_level_40_tag_reads_the_disc_and_the_track_total_from_it() {
    let album = tag(
        targets_level(50),
        &[simple("TITLE", "The Album"), simple("TOTAL_PARTS", "2")],
    );
    let disc = tag(
        targets_level(40),
        &[simple("PART_NUMBER", "1"), simple("TOTAL_PARTS", "12")],
    );
    let track = tag(
        targets_level(30),
        &[simple("TITLE", "Track Title"), simple("PART_NUMBER", "3")],
    );
    let expected = map(&[
        (TagField::Title, "Track Title"),
        (TagField::Album, "The Album"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::DiscNumber, "1"),
        (TagField::DiscTotal, "2"),
    ]);
    let in_order = file_with(None, &[album.clone(), disc.clone(), track.clone()]);
    assert_eq!(read_tags("level40.mka", &in_order), expected);
    // The levels say what a tag is, not where it stands in the file.
    let reversed = file_with(None, &[track, disc, album]);
    assert_eq!(read_tags("level40-reversed.mka", &reversed), expected);
}

#[test]
fn standard_layout_without_a_level_40_tag_has_no_disc() {
    let file = file_with(
        None,
        &[
            tag(
                targets_level(50),
                &[simple("TITLE", "The Album"), simple("TOTAL_PARTS", "9")],
            ),
            tag(
                targets_level(30),
                &[simple("TITLE", "Track Title"), simple("PART_NUMBER", "4")],
            ),
        ],
    );
    let tags = read_tags("no-level40.mka", &file);
    assert_eq!(
        tags.get(&TagField::TrackTotal).map(String::as_str),
        Some("9")
    );
    assert!(!tags.contains_key(&TagField::DiscNumber), "{tags:?}");
    assert!(!tags.contains_key(&TagField::DiscTotal), "{tags:?}");
}

#[test]
fn standard_layout_takes_the_artist_from_level_50_when_level_30_has_none() {
    let file = file_with(
        None,
        &[
            tag(
                targets_level(50),
                &[simple("TITLE", "The Album"), simple("ARTIST", "Band")],
            ),
            tag(targets_level(30), &[simple("TITLE", "Track Title")]),
        ],
    );
    assert_eq!(
        read_tags("artist50.mka", &file),
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
            (TagField::Artist, "Band"),
            (TagField::AlbumArtist, "Band"),
        ])
    );
}

#[test]
fn standard_layout_takes_the_year_from_level_50_else_from_level_30_as_written() {
    let both = file_with(
        None,
        &[
            tag(targets_level(50), &[simple("DATE_RELEASED", "2001")]),
            tag(
                targets_level(30),
                &[simple("TITLE", "T"), simple("DATE_RELEASED", "1999-12-31")],
            ),
        ],
    );
    let tags = read_tags("year-both.mka", &both);
    assert_eq!(tags.get(&TagField::Year).map(String::as_str), Some("2001"));

    let only_track = file_with(
        None,
        &[
            tag(targets_level(50), &[simple("TITLE", "Album")]),
            tag(
                targets_level(30),
                &[simple("TITLE", "T"), simple("DATE_RELEASED", "1999-12-31")],
            ),
        ],
    );
    let tags = read_tags("year-track.mka", &only_track);
    assert_eq!(
        tags.get(&TagField::Year).map(String::as_str),
        Some("1999-12-31")
    );
}

#[test]
fn standard_layout_reads_the_label_before_the_publisher_and_level_50_before_level_30() {
    let label_first = file_with(
        None,
        &[
            tag(
                targets_level(50),
                &[
                    simple("PUBLISHER", "Publisher Co"),
                    simple("LABEL", "Label Co"),
                ],
            ),
            tag(targets_level(30), &[simple("TITLE", "T")]),
        ],
    );
    let tags = read_tags("label-first.mka", &label_first);
    assert_eq!(
        tags.get(&TagField::Publisher).map(String::as_str),
        Some("Label Co")
    );

    let publisher_at_50 = file_with(
        None,
        &[
            tag(targets_level(50), &[simple("PUBLISHER", "Album Publisher")]),
            tag(
                targets_level(30),
                &[simple("TITLE", "T"), simple("LABEL", "Track Label")],
            ),
        ],
    );
    let tags = read_tags("publisher50.mka", &publisher_at_50);
    assert_eq!(
        tags.get(&TagField::Publisher).map(String::as_str),
        Some("Album Publisher")
    );

    let only_track = file_with(
        None,
        &[
            tag(targets_level(50), &[simple("TITLE", "Album")]),
            tag(
                targets_level(30),
                &[simple("TITLE", "T"), simple("PUBLISHER", "Track Publisher")],
            ),
        ],
    );
    let tags = read_tags("publisher30.mka", &only_track);
    assert_eq!(
        tags.get(&TagField::Publisher).map(String::as_str),
        Some("Track Publisher")
    );
}

#[test]
fn standard_layout_reads_custom_fields_at_the_level_of_the_title_only() {
    let file = file_with(
        None,
        &[
            tag(
                targets_level(50),
                &[
                    simple("TITLE", "The Album"),
                    simple("ALBUM_MOOD", "Album level"),
                ],
            ),
            tag(
                targets_level(30),
                &[
                    simple("TITLE", "Track Title"),
                    simple("MOOD", "Track level"),
                ],
            ),
        ],
    );
    assert_eq!(
        read_tags("custom-level.mka", &file),
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
            (custom("MOOD"), "Track level"),
        ])
    );
}

#[test]
fn standard_layout_title_is_the_level_30_title_not_the_info_title() {
    let file = file_with(
        Some("Info Title"),
        &[
            tag(targets_level(50), &[simple("TITLE", "The Album")]),
            tag(targets_level(30), &[simple("TITLE", "Track Title")]),
        ],
    );
    let tags = read_tags("info-and-30.mka", &file);
    assert_eq!(
        tags.get(&TagField::Title).map(String::as_str),
        Some("Track Title")
    );
    assert_eq!(
        tags.get(&TagField::Album).map(String::as_str),
        Some("The Album")
    );
}

#[test]
fn a_target_type_of_track_or_song_makes_a_level_30_tag() {
    for name in ["TRACK", "SONG"] {
        // No TargetTypeValue: RFC 9559 makes that 50, the TargetType says 30.
        let file = file_with(
            None,
            &[
                tag(targets_named(name), &[simple("TITLE", "Track Title")]),
                tag(targets_level(50), &[simple("TITLE", "The Album")]),
            ],
        );
        assert_eq!(
            read_tags(&format!("type-{name}.mka"), &file),
            map(&[
                (TagField::Title, "Track Title"),
                (TagField::Album, "The Album"),
            ]),
            "TargetType {name}"
        );
    }
}

#[test]
fn a_tag_limited_to_the_audio_track_counts_as_level_30() {
    // The track's UID is stored in 8 bytes and the tag's in as few as it
    // needs: the same number either way.
    let file = file_with(
        None,
        &[
            tag(targets_level(50), &[simple("TITLE", "The Album")]),
            tag(targets_level(30), &[simple("TITLE", "Track Title")]),
            tag(
                targets_uid(id::TAG_TRACK_UID, AUDIO_UID),
                &[simple("COMPOSER", "Stream Composer")],
            ),
        ],
    );
    assert_eq!(
        read_tags("track-uid.mka", &file),
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
            (TagField::Composer, "Stream Composer"),
        ])
    );
}

#[test]
fn tags_limited_to_other_uids_give_no_values() {
    let limited = |uid_id: u32, uid: u64, level: u64, simples: &[Vec<u8>]| {
        tag(
            master(
                id::TARGETS,
                &[uint(id::TARGET_TYPE_VALUE, level), uint(uid_id, uid)],
            ),
            simples,
        )
    };
    let file = file_with(
        None,
        &[
            tag(targets_level(50), &[simple("TITLE", "The Album")]),
            tag(targets_level(30), &[simple("TITLE", "Track Title")]),
            limited(
                id::TAG_CHAPTER_UID,
                77,
                30,
                &[
                    simple("TITLE", "Chapter"),
                    simple("ARTIST", "Chapter Artist"),
                ],
            ),
            limited(
                id::TAG_EDITION_UID,
                78,
                50,
                &[simple("GENRE", "Edition Genre")],
            ),
            limited(
                id::TAG_ATTACHMENT_UID,
                79,
                30,
                &[simple("COMPOSER", "Attachment Composer")],
            ),
            // A track this file does not have.
            limited(
                id::TAG_TRACK_UID,
                AUDIO_UID + 1,
                30,
                &[simple("COMMENT", "Other track"), simple("MOOD", "Other")],
            ),
        ],
    );
    assert_eq!(
        read_tags("other-uids.mka", &file),
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
        ])
    );
}

#[test]
fn a_level_30_tag_limited_to_a_chapter_keeps_the_common_layout() {
    let file = file_with(
        None,
        &[
            tag(
                targets_empty(),
                &[simple("TITLE", "Song"), simple("ALBUM", "Record")],
            ),
            tag(
                master(
                    id::TARGETS,
                    &[
                        uint(id::TARGET_TYPE_VALUE, 30),
                        uint(id::TAG_CHAPTER_UID, 5),
                    ],
                ),
                &[simple("TITLE", "Chapter One")],
            ),
        ],
    );
    assert_eq!(
        read_tags("chapter30-common.mka", &file),
        map(&[(TagField::Title, "Song"), (TagField::Album, "Record")])
    );
}

#[test]
fn only_the_first_audio_track_counts() {
    let first = 0x1111_2222_3333_4444;
    let second = 0x5555_6666_7777_8888;
    let mut children = vec![
        info(None, Some(1000.0)),
        tracks(&[
            audio_track(1, first, 48_000.0, 2),
            audio_track(2, second, 44_100.0, 6),
        ]),
    ];
    children.push(tags(&[
        tag(targets_level(50), &[simple("TITLE", "The Album")]),
        tag(targets_level(30), &[simple("TITLE", "Track Title")]),
        tag(
            targets_uid(id::TAG_TRACK_UID, first),
            &[simple("GENRE", "First")],
        ),
        tag(
            targets_uid(id::TAG_TRACK_UID, second),
            &[simple("GENRE", "Second"), simple("COMPOSER", "Second")],
        ),
    ]));
    children.push(cluster(1, 64));
    assert_eq!(
        read_tags("two-audio.mka", &mka(&children)),
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
            (TagField::Genre, "First"),
        ])
    );
}

/// Every row of the common encoder layout column: one `Tag` with empty
/// `Targets`, the title in `Info`.
fn common_full() -> Vec<u8> {
    file_with(
        Some("Info Title"),
        &[tag(
            targets_empty(),
            &[
                simple("ARTIST", "Track Artist"),
                simple("ALBUM", "The Album"),
                simple("ALBUM_ARTIST", "Album Artist"),
                simple("PART_NUMBER", "3/12"),
                simple("DISC", "1/2"),
                simple("DATE", "2019"),
                simple("GENRE", "Deep House"),
                simple("COMMENT", "A comment"),
                simple("COMPOSER", "Composer"),
                simple("BPM", "124"),
                simple("ISRC", "GBAYE0601498"),
                simple("URL", "https://example.com/track"),
                simple("PUBLISHER", "Publisher Co"),
                simple("INITIAL_KEY", "8A"),
                simple("CATALOG_NUMBER", "CAT-001"),
                simple("ORIGINAL_MEDIA_TYPE", "CD"),
                simple("MOOD", "Calm"),
            ],
        )],
    )
}

#[test]
fn common_layout_reads_every_row_of_the_table() {
    assert_eq!(
        read_tags("common.mka", &common_full()),
        map(&[
            (TagField::Title, "Info Title"),
            (TagField::Artist, "Track Artist"),
            (TagField::Album, "The Album"),
            (TagField::AlbumArtist, "Album Artist"),
            (TagField::TrackNumber, "3"),
            (TagField::TrackTotal, "12"),
            (TagField::DiscNumber, "1"),
            (TagField::DiscTotal, "2"),
            (TagField::Year, "2019"),
            (TagField::Genre, "Deep House"),
            (TagField::Comment, "A comment"),
            (TagField::Composer, "Composer"),
            (TagField::Bpm, "124"),
            (TagField::Isrc, "GBAYE0601498"),
            (TagField::Url, "https://example.com/track"),
            (TagField::Publisher, "Publisher Co"),
            (TagField::InitialKey, "8A"),
            (TagField::CatalogNumber, "CAT-001"),
            (TagField::MediaType, "CD"),
            (custom("MOOD"), "Calm"),
        ])
    );
}

#[test]
fn common_layout_title_is_the_tag_title_else_the_info_title() {
    let with_tag_title = file_with(
        Some("Info Title"),
        &[tag(
            targets_empty(),
            &[simple("TITLE", "Tag Title"), simple("ARTIST", "A")],
        )],
    );
    assert_eq!(
        read_tags("tag-title.mka", &with_tag_title),
        map(&[(TagField::Title, "Tag Title"), (TagField::Artist, "A")])
    );

    let info_only = file_with(
        Some("Info Title"),
        &[tag(targets_empty(), &[simple("ARTIST", "A")])],
    );
    assert_eq!(
        read_tags("info-title.mka", &info_only),
        map(&[(TagField::Title, "Info Title"), (TagField::Artist, "A")])
    );

    // A file with no Tags element at all still has its Info title.
    let mut children = standard_head(Some("Only Info"), Some(1000.0));
    children.push(cluster(1, 64));
    assert_eq!(
        read_tags("no-tags.mka", &mka(&children)),
        map(&[(TagField::Title, "Only Info")])
    );
}

#[test]
fn common_layout_reads_the_number_pairs() {
    let read_pair = |name: &str, simples: &[Vec<u8>]| {
        read_tags(name, &file_with(None, &[tag(targets_empty(), simples)]))
    };

    let tags = read_pair(
        "parts.mka",
        &[simple("PART_NUMBER", "3"), simple("TOTAL_PARTS", "12")],
    );
    assert_eq!(
        tags,
        map(&[(TagField::TrackNumber, "3"), (TagField::TrackTotal, "12")])
    );

    // The total in PART_NUMBER comes before TOTAL_PARTS.
    let tags = read_pair(
        "parts-both.mka",
        &[simple("PART_NUMBER", "3/12"), simple("TOTAL_PARTS", "99")],
    );
    assert_eq!(
        tags.get(&TagField::TrackNumber).map(String::as_str),
        Some("3")
    );
    assert_eq!(
        tags.get(&TagField::TrackTotal).map(String::as_str),
        Some("12")
    );

    let tags = read_pair("disc-alone.mka", &[simple("DISC", "2")]);
    assert_eq!(tags, map(&[(TagField::DiscNumber, "2")]));

    let tags = read_pair("track-alone.mka", &[simple("PART_NUMBER", "7")]);
    assert_eq!(tags, map(&[(TagField::TrackNumber, "7")]));
}

#[test]
fn common_layout_reads_date_before_date_released_and_publisher_before_label() {
    let file = file_with(
        None,
        &[tag(
            targets_empty(),
            &[
                simple("DATE_RELEASED", "2001"),
                simple("DATE", "2002"),
                simple("LABEL", "Label Co"),
                simple("PUBLISHER", "Publisher Co"),
            ],
        )],
    );
    let tags = read_tags("common-pref.mka", &file);
    assert_eq!(tags.get(&TagField::Year).map(String::as_str), Some("2002"));
    assert_eq!(
        tags.get(&TagField::Publisher).map(String::as_str),
        Some("Publisher Co")
    );

    let file = file_with(
        None,
        &[tag(
            targets_empty(),
            &[simple("DATE_RELEASED", "2001"), simple("LABEL", "Label Co")],
        )],
    );
    let tags = read_tags("common-fallback.mka", &file);
    assert_eq!(tags.get(&TagField::Year).map(String::as_str), Some("2001"));
    assert_eq!(
        tags.get(&TagField::Publisher).map(String::as_str),
        Some("Label Co")
    );
}

#[test]
fn a_file_with_only_a_level_50_tag_is_in_the_common_layout() {
    // No level 30 tag: the common layout, whatever the level 50 tag says.
    let file = file_with(
        Some("Info Title"),
        &[tag(
            targets_level_named(50, "ALBUM"),
            &[simple("ALBUM", "Record"), simple("ARTIST", "Band")],
        )],
    );
    assert_eq!(
        read_tags("level50-only.mka", &file),
        map(&[
            (TagField::Title, "Info Title"),
            (TagField::Album, "Record"),
            (TagField::Artist, "Band"),
        ])
    );
}

/// A file laid out the way `ffmpeg -metadata ... out.mka` writes it: a
/// `SeekHead`, a `Void`, `CRC-32` elements, the title in `Info`, the file's
/// tags under empty `Targets`, and a tag of the audio stream limited to its
/// track UID.
fn ffmpeg_like() -> Vec<u8> {
    let seek = |target: u32, position: u64| {
        master(
            id::SEEK,
            &[
                el(id::SEEK_ID, &id_bytes(target)),
                uint_wide(id::SEEK_POSITION, position, 8),
            ],
        )
    };
    let info = master_with_crc(
        id::INFO,
        &[
            uint(id::TIMESTAMP_SCALE, 1_000_000),
            string(id::TITLE, "Song Title"),
            string(id::MUXING_APP, "Lavf63.16.100"),
            string(id::WRITING_APP, "Lavf63.16.100"),
            el(0x73A4, &[0x0D; 16]),
            float64(id::DURATION, 1000.0),
        ],
    );
    let tracks = master_with_crc(id::TRACKS, &[audio_track(1, AUDIO_UID, 44_100.0, 1)]);
    let tags = master_with_crc(
        id::TAGS,
        &[
            tag(
                targets_empty(),
                &[
                    simple("ARTIST", "Artist A"),
                    simple("ALBUM", "Album X"),
                    simple("ALBUM_ARTIST", "Album Artist"),
                    simple("DATE", "2019"),
                    simple("PART_NUMBER", "3/12"),
                    simple("DISC", "1/2"),
                    simple("GENRE", "House"),
                    simple("COMMENT", "A comment"),
                    simple("COMPOSER", "Comp"),
                    simple("PUBLISHER", "Label Co"),
                    simple("MOOD", "Happy"),
                    simple("ENCODER", "Lavf63.16.100"),
                ],
            ),
            tag(
                master(id::TARGETS, &[uint_wide(id::TAG_TRACK_UID, AUDIO_UID, 8)]),
                &[
                    simple("ENCODER", "Lavc63.24.100 pcm_s16le"),
                    simple("DURATION", "00:00:01.000000000\0"),
                ],
            ),
        ],
    );
    let cluster = cluster(1, 512);
    let seek_head_of = |positions: [u64; 3]| {
        master_with_crc(
            id::SEEK_HEAD,
            &[
                seek(id::INFO, positions[0]),
                seek(id::TRACKS, positions[1]),
                seek(id::TAGS, positions[2]),
            ],
        )
    };
    let void = void_of_total_len(92);
    let head_len = (seek_head_of([0; 3]).len() + void.len()) as u64;
    let info_at = head_len;
    let tracks_at = info_at + info.len() as u64;
    let tags_at = tracks_at + tracks.len() as u64;
    mka(&[
        seek_head_of([info_at, tracks_at, tags_at]),
        void,
        info,
        tracks,
        tags,
        cluster,
    ])
}

#[test]
fn a_file_the_common_encoder_writes_reads_every_field() {
    let tags = read_tags("ffmpeg.mka", &ffmpeg_like());
    for (field, value) in [
        (TagField::Title, "Song Title"),
        (TagField::Artist, "Artist A"),
        (TagField::Album, "Album X"),
        (TagField::AlbumArtist, "Album Artist"),
        (TagField::Year, "2019"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::DiscNumber, "1"),
        (TagField::DiscTotal, "2"),
        (TagField::Genre, "House"),
        (TagField::Comment, "A comment"),
        (TagField::Composer, "Comp"),
        (TagField::Publisher, "Label Co"),
        (custom("MOOD"), "Happy"),
    ] {
        assert_eq!(
            tags.get(&field).map(String::as_str),
            Some(value),
            "{field:?} in {tags:?}"
        );
    }
}

#[test]
fn the_stream_tags_of_the_common_encoder_are_not_fields_of_the_file() {
    // In the common layout the title's level is the tag with empty Targets;
    // the stream's tag is limited to the track, so it is level 30 and gives
    // no custom fields.
    let tags = read_tags("ffmpeg-stream.mka", &ffmpeg_like());
    assert_eq!(
        tags.get(&custom("ENCODER")).map(String::as_str),
        Some("Lavf63.16.100"),
        "{tags:?}"
    );
    assert!(!tags.contains_key(&custom("DURATION")), "{tags:?}");
}

#[test]
fn a_segment_of_unknown_size_reads_whole() {
    // What a muxer writing to a pipe makes: RFC 9559 allows it.
    let children = vec![
        info(Some("Piped"), None),
        tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
        tags(&[tag(targets_empty(), &[simple("ARTIST", "A")])]),
        cluster(1, 64),
    ];
    assert_eq!(
        read_tags("unknown-segment.mka", &mka_unknown_segment_size(&children)),
        map(&[(TagField::Title, "Piped"), (TagField::Artist, "A")])
    );
}

#[test]
fn tags_after_the_audio_that_the_seek_head_points_at_read() {
    // A seekable muxer's layout: the SeekHead names the Tags written after
    // the clusters. A Void in the segment and one inside the Tag are skipped.
    let mut children = standard_head(None, Some(1000.0));
    children.push(cluster(1, 4000));
    children.push(void_of_total_len(20));
    children.push(tags(&[tag(
        targets_empty(),
        &[
            simple("ARTIST", "A"),
            el(id::VOID, &[0; 5]),
            simple("ALBUM", "B"),
        ],
    )]));
    let file = mka_with_seek_head(&children, &[id::INFO, id::TRACKS, id::TAGS]);
    assert_eq!(
        read_tags("tags-last.mka", &file),
        map(&[(TagField::Artist, "A"), (TagField::Album, "B")])
    );
}

// ---------------------------------------------------------------------------
// Rules for names, values and languages
// ---------------------------------------------------------------------------

#[test]
fn tag_names_compare_without_case() {
    let standard = file_with(
        None,
        &[
            tag(
                targets_level(50),
                &[simple("title", "The Album"), simple("Artist", "Band")],
            ),
            tag(
                targets_level(30),
                &[
                    simple("Title", "Track Title"),
                    simple("part_number", "3"),
                    simple("Genre", "Techno"),
                ],
            ),
        ],
    );
    assert_eq!(
        read_tags("case-standard.mka", &standard),
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
            (TagField::Artist, "Band"),
            (TagField::AlbumArtist, "Band"),
            (TagField::TrackNumber, "3"),
            (TagField::Genre, "Techno"),
        ])
    );

    let common = file_with(
        None,
        &[tag(
            targets_empty(),
            &[
                simple("album", "Record"),
                simple("Album_Artist", "Band"),
                simple("disc", "1/2"),
                simple("Date", "2020"),
            ],
        )],
    );
    assert_eq!(
        read_tags("case-common.mka", &common),
        map(&[
            (TagField::Album, "Record"),
            (TagField::AlbumArtist, "Band"),
            (TagField::DiscNumber, "1"),
            (TagField::DiscTotal, "2"),
            (TagField::Year, "2020"),
        ])
    );
}

#[test]
fn simple_tags_without_a_string_and_nested_simple_tags_give_no_value() {
    let file = file_with(
        Some("Info Title"),
        &[tag(
            targets_empty(),
            &[
                // A binary title gives no value, so the Info title is the title.
                simple_binary("TITLE", &[0x01, 0x02, 0x03]),
                simple_nested(
                    "ARTIST",
                    "Main Artist",
                    &[
                        simple("COMPOSER", "Nested Composer"),
                        simple("SORT_WITH", "Artist, Main"),
                    ],
                ),
                simple_binary("MOOD", &[0x00, 0xFF]),
            ],
        )],
    );
    assert_eq!(
        read_tags("binary-nested.mka", &file),
        map(&[
            (TagField::Title, "Info Title"),
            (TagField::Artist, "Main Artist"),
        ])
    );
}

#[test]
fn a_language_value_does_not_replace_the_undetermined_one() {
    let title_of = |name: &str, simples: &[Vec<u8>]| {
        let file = file_with(
            None,
            &[
                tag(targets_level(50), &[simple("TITLE", "The Album")]),
                tag(targets_level(30), simples),
            ],
        );
        read_tags(name, &file).get(&TagField::Title).cloned()
    };

    assert_eq!(
        title_of(
            "lang-after.mka",
            &[
                simple("TITLE", "English"),
                simple_lang("TITLE", "ger", "Deutsch")
            ]
        )
        .as_deref(),
        Some("English")
    );
    assert_eq!(
        title_of(
            "lang-before.mka",
            &[
                simple_lang("TITLE", "ger", "Deutsch"),
                simple("TITLE", "English")
            ]
        )
        .as_deref(),
        Some("English")
    );
    assert_eq!(
        title_of(
            "lang-und.mka",
            &[
                simple_lang("TITLE", "und", "English"),
                simple_lang("TITLE", "jpn", "日本語")
            ]
        )
        .as_deref(),
        Some("English")
    );
    assert_eq!(
        title_of(
            "lang-empty.mka",
            &[
                simple_lang("TITLE", "", "English"),
                simple_lang("TITLE", "fre", "Français")
            ]
        )
        .as_deref(),
        Some("English")
    );
    // With no undetermined value, the language value is the value.
    assert_eq!(
        title_of("lang-only.mka", &[simple_lang("TITLE", "jpn", "日本語")]).as_deref(),
        Some("日本語")
    );
}

#[test]
fn several_values_of_one_name_at_one_level_join_like_other_formats() {
    let standard = file_with(
        None,
        &[
            tag(
                targets_level(50),
                &[
                    simple("TITLE", "The Album"),
                    simple("ARTIST", "Album One"),
                    simple("ARTIST", "Album Two"),
                ],
            ),
            tag(
                targets_level(30),
                &[
                    simple("TITLE", "Track Title"),
                    simple("ARTIST", "Artist One"),
                    simple("ARTIST", "Artist Two"),
                    simple("GENRE", "House"),
                    simple("GENRE", "Techno"),
                    simple("COMPOSER", "Composer One"),
                    simple("COMPOSER", "Composer Two"),
                    simple("MOOD", "Calm"),
                    simple("MOOD", "Dark"),
                ],
            ),
        ],
    );
    let expected: TagMap = [
        (TagField::Title, "Track Title".to_string()),
        (TagField::Album, "The Album".to_string()),
        (TagField::Artist, joined(&["Artist One", "Artist Two"])),
        (TagField::AlbumArtist, joined(&["Album One", "Album Two"])),
        (TagField::Genre, joined(&["House", "Techno"])),
        (
            TagField::Composer,
            joined(&["Composer One", "Composer Two"]),
        ),
        (custom("MOOD"), joined(&["Calm", "Dark"])),
    ]
    .into_iter()
    .collect();
    assert_eq!(read_tags("multi-standard.mka", &standard), expected);

    let common = file_with(
        None,
        &[tag(
            targets_empty(),
            &[
                simple("ARTIST", "Artist One"),
                simple("ALBUM_ARTIST", "Album One"),
                simple("ARTIST", "Artist Two"),
                simple("ALBUM_ARTIST", "Album Two"),
                simple("GENRE", "House"),
                simple("GENRE", "Techno"),
            ],
        )],
    );
    let expected: TagMap = [
        (TagField::Artist, joined(&["Artist One", "Artist Two"])),
        (TagField::AlbumArtist, joined(&["Album One", "Album Two"])),
        (TagField::Genre, joined(&["House", "Techno"])),
    ]
    .into_iter()
    .collect();
    assert_eq!(read_tags("multi-common.mka", &common), expected);
}

#[test]
fn text_keeps_every_script_and_length_and_drops_zero_padding() {
    // About 8 KB of non-ASCII text, stored with a two-byte size.
    let long_comment: String = vec!["Ünïcødé"; 700].join(" ");
    let file = file_with(
        Some("Info\0\0\0"),
        &[tag(
            targets_empty(),
            &[
                simple("ARTIST", "Кино"),
                simple("ALBUM", "東京事変 — 教育"),
                simple("GENRE", "Drum & Bass 🎧"),
                simple("COMMENT", &long_comment),
                // RFC 8794: a string may be padded with zero octets, which
                // are not part of the value.
                simple("COMPOSER", "Padded\0\0\0\0"),
            ],
        )],
    );
    assert_eq!(
        read_tags("text.mka", &file),
        map(&[
            (TagField::Title, "Info"),
            (TagField::Artist, "Кино"),
            (TagField::Album, "東京事変 — 教育"),
            (TagField::Genre, "Drum & Bass 🎧"),
            (TagField::Comment, &long_comment),
            (TagField::Composer, "Padded"),
        ])
    );
}

// ---------------------------------------------------------------------------
// Format, listing and the Tags column
// ---------------------------------------------------------------------------

#[test]
fn an_mka_file_reads_with_the_format_name_mka() {
    let read = read_props("format.mka", &standard_full());
    assert_eq!(read.file.format.name(), "MKA");
}

#[test]
fn the_scanner_lists_mka_files() {
    let dir = temp_path(PREFIX, "scan");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    for name in ["a.mka", "B.MKA", "sub/c.Mka", "notes.txt", "cover.jpg"] {
        std::fs::write(dir.join(name), standard_full()).unwrap();
    }
    let mut names: Vec<String> = scan(&dir, &ScanOptions::default())
        .map(|entry| {
            entry
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(names, vec!["B.MKA", "a.mka", "c.Mka"]);
    assert!(is_supported_audio(Path::new("/music/track.mka")));
}

#[test]
fn a_file_with_tags_or_an_info_title_shows_one_matroska_block() {
    let block_names = |name: &str, bytes: &[u8]| {
        read_props(name, bytes)
            .blocks
            .iter()
            .map(|block| (block.kind.name(), block.read_from))
            .collect::<Vec<_>>()
    };

    assert_eq!(
        block_names("blocks-tags.mka", &standard_full()),
        vec![("Matroska", true)]
    );

    let mut info_only = standard_head(Some("Only Info"), Some(1000.0));
    info_only.push(cluster(1, 64));
    assert_eq!(
        block_names("blocks-info.mka", &mka(&info_only)),
        vec![("Matroska", true)]
    );

    let mut empty_tags = standard_head(None, Some(1000.0));
    empty_tags.push(tags(&[]));
    empty_tags.push(cluster(1, 64));
    assert_eq!(
        block_names("blocks-empty-tags.mka", &mka(&empty_tags)),
        vec![("Matroska", true)]
    );

    let mut nothing = standard_head(None, Some(1000.0));
    nothing.push(cluster(1, 64));
    assert_eq!(
        block_names("blocks-none.mka", &mka(&nothing)),
        Vec::<(&str, bool)>::new()
    );
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

#[test]
fn duration_is_the_info_duration_times_the_timestamp_scale() {
    let with_info = |name: &str, info_children: &[Vec<u8>]| {
        let file = mka(&[
            master(id::INFO, info_children),
            tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
            cluster(1, 64),
        ]);
        read_props(name, &file).props.duration_secs
    };

    assert_eq!(
        with_info(
            "dur-ms.mka",
            &[
                uint(id::TIMESTAMP_SCALE, 1_000_000),
                float64(id::DURATION, 185_000.0)
            ]
        ),
        185
    );
    // A scale of 100 µs: 20 000 units are 2 seconds.
    assert_eq!(
        with_info(
            "dur-100us.mka",
            &[
                uint(id::TIMESTAMP_SCALE, 100_000),
                float64(id::DURATION, 20_000.0)
            ]
        ),
        2
    );
    // No TimestampScale: RFC 9559 gives it the default of 1 000 000 ns.
    assert_eq!(
        with_info("dur-default.mka", &[float64(id::DURATION, 3_000.0)]),
        3
    );
    // A Duration stored as a 4-byte float.
    assert_eq!(
        with_info(
            "dur-f32.mka",
            &[
                uint(id::TIMESTAMP_SCALE, 1_000_000),
                float32(id::DURATION, 4_000.0)
            ]
        ),
        4
    );
}

#[test]
fn sample_rate_and_channels_come_from_the_first_audio_track() {
    let file = mka(&[
        info(None, Some(1000.0)),
        tracks(&[
            subtitle_track(1, 9),
            audio_track(2, 0x1111, 48_000.0, 2),
            audio_track(3, 0x2222, 44_100.0, 6),
        ]),
        cluster(2, 64),
    ]);
    let props = read_props("first-audio.mka", &file).props;
    assert_eq!(props.sample_rate_hz, Some(48_000));
    assert_eq!(props.channels, Some(2));
}

#[test]
fn an_audio_track_without_rate_or_channels_has_the_defaults_of_the_specification() {
    // RFC 9559: SamplingFrequency defaults to 8000.0 Hz, Channels to 1.
    let entry = master(
        id::TRACK_ENTRY,
        &[
            uint(id::TRACK_NUMBER, 1),
            uint(id::TRACK_UID, AUDIO_UID),
            uint(id::TRACK_TYPE, 2),
            string(id::CODEC_ID, "A_PCM/INT/LIT"),
            master(id::AUDIO, &[uint(id::BIT_DEPTH, 16)]),
        ],
    );
    let file = mka(&[info(None, Some(1000.0)), tracks(&[entry]), cluster(1, 64)]);
    let props = read_props("defaults.mka", &file).props;
    assert_eq!(props.sample_rate_hz, Some(8_000));
    assert_eq!(props.channels, Some(1));
}

#[test]
fn bitrate_is_the_file_size_over_the_duration() {
    let children = |duration_ms: f64| {
        vec![
            info(Some("T"), Some(duration_ms)),
            tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
            cluster(1, 64),
        ]
    };
    // 4 000 bytes in 2 s: 16 000 bit/s.
    let file = mka_of_len(&children(2_000.0), 4_000);
    assert_eq!(
        read_props("bitrate16.mka", &file).props.bitrate_kbps,
        Some(16)
    );
    // 12 500 bytes in 1 s: 100 000 bit/s.
    let file = mka_of_len(&children(1_000.0), 12_500);
    assert_eq!(
        read_props("bitrate100.mka", &file).props.bitrate_kbps,
        Some(100)
    );
}

#[test]
fn the_statistics_tags_of_a_muxer_give_the_bitrate_and_no_fields() {
    // A common muxer writes these for each track, limited to its UID. BPS is
    // the bitrate the file states; the file size over the duration (a few
    // hundred bytes in 180 s) would give 0.
    let statistics = tag(
        targets_uid(id::TAG_TRACK_UID, AUDIO_UID),
        &[
            simple("BPS", "96000"),
            simple("DURATION", "00:03:00.000000000"),
            simple("NUMBER_OF_FRAMES", "8438"),
            simple("NUMBER_OF_BYTES", "2160000"),
            simple("_STATISTICS_WRITING_APP", "muxer v1.0"),
            simple("_STATISTICS_WRITING_DATE_UTC", "2026-01-01 00:00:00"),
            simple(
                "_STATISTICS_TAGS",
                "BPS DURATION NUMBER_OF_FRAMES NUMBER_OF_BYTES",
            ),
        ],
    );
    let mut children = standard_head(None, Some(180_000.0));
    children.push(tags(&[
        tag(targets_level(50), &[simple("TITLE", "The Album")]),
        tag(targets_level(30), &[simple("TITLE", "Track Title")]),
        statistics,
    ]));
    children.push(cluster(1, 64));
    let read = read_props("statistics.mka", &mka(&children));
    assert_eq!(read.props.bitrate_kbps, Some(96));
    assert_eq!(read.props.duration_secs, 180);
    assert_eq!(
        read.file.tags,
        map(&[
            (TagField::Title, "Track Title"),
            (TagField::Album, "The Album"),
        ])
    );
}

// ---------------------------------------------------------------------------
// Covers
// ---------------------------------------------------------------------------

fn with_attachments(files: &[Vec<u8>]) -> Vec<u8> {
    let mut children = standard_head(Some("T"), Some(1000.0));
    children.push(attachments(files));
    children.push(cluster(1, 64));
    mka(&children)
}

#[test]
fn image_attachments_are_the_covers_and_the_one_named_cover_is_the_front() {
    let back = jpeg_bytes(1);
    let front = png_bytes(2);
    let file = with_attachments(&[
        attached_file("font.ttf", "application/x-truetype-font", 1, b"FONTDATA"),
        attached_file("back.jpg", "image/jpeg", 2, &back),
        attached_file("cover.png", "image/png", 3, &front),
        attached_file("anim.gif", "image/gif", 4, b"GIF89a-not-a-cover"),
    ]);
    let (covers, cover) = read_covers("covers.mka", &file);
    assert_eq!(covers.len(), 2, "{covers:?}");
    let png = covers.iter().find(|c| c.data == front).expect("the PNG");
    let jpeg = covers.iter().find(|c| c.data == back).expect("the JPEG");
    assert_eq!(png.mime, "image/png");
    assert_eq!(png.kind, CoverKind::Front);
    assert_eq!(jpeg.mime, "image/jpeg");
    assert_ne!(jpeg.kind, CoverKind::Front);
    assert_eq!(cover.map(|c| c.data), Some(front));
    assert!(read_props("covers-flag.mka", &file).has_cover);
}

/// #1025 replaces the rule "else the first image" of #1023: else the front
/// cover is the first image whose name says no picture type, and a file
/// whose images all say a type (`booklet`, `disc`) has no front cover.
#[test]
fn without_a_cover_name_the_first_image_whose_name_says_no_type_is_the_front() {
    let first = jpeg_bytes(5);
    let second = png_bytes(6);
    let file = with_attachments(&[
        attached_file("booklet.jpg", "image/jpeg", 1, &first),
        attached_file("disc.png", "image/png", 2, &second),
    ]);
    let (covers, _) = read_covers("first-front.mka", &file);
    assert_eq!(covers.len(), 2, "{covers:?}");
    assert!(
        covers.iter().all(|c| c.kind != CoverKind::Front),
        "an image whose name says a type is the front: {covers:?}"
    );

    let third = jpeg_bytes(7);
    let file = with_attachments(&[
        attached_file("booklet.jpg", "image/jpeg", 1, &first),
        attached_file("scan.png", "image/png", 2, &second),
        attached_file("folder.jpg", "image/jpeg", 3, &third),
    ]);
    let (covers, cover) = read_covers("typeless-front.mka", &file);
    assert_eq!(covers.len(), 3, "{covers:?}");
    let fronts: Vec<&CoverArt> = covers
        .iter()
        .filter(|c| c.kind == CoverKind::Front)
        .collect();
    assert_eq!(fronts.len(), 1, "{covers:?}");
    assert_eq!(fronts[0].data, second);
    assert_eq!(cover.map(|c| c.data), Some(second));
}

#[test]
fn attachments_that_are_not_jpeg_or_png_are_not_covers() {
    let file = with_attachments(&[
        attached_file("font.ttf", "application/x-truetype-font", 1, b"FONTDATA"),
        attached_file("cover.gif", "image/gif", 2, b"GIF89a-not-a-cover"),
    ]);
    let (covers, cover) = read_covers("no-covers.mka", &file);
    assert!(covers.is_empty(), "{covers:?}");
    assert_eq!(cover, None);
    assert!(!read_props("no-covers-flag.mka", &file).has_cover);

    let (covers, cover) = read_covers("no-attachments.mka", &standard_full());
    assert!(covers.is_empty(), "{covers:?}");
    assert_eq!(cover, None);
}

#[test]
fn of_two_names_that_start_with_cover_exactly_one_is_the_front() {
    // The specification's cover art names: cover.png and cover_land.png.
    let portrait = png_bytes(11);
    let landscape = png_bytes(12);
    for (name, files) in [
        (
            "cover-first.mka",
            vec![
                attached_file("cover.png", "image/png", 1, &portrait),
                attached_file("cover_land.png", "image/png", 2, &landscape),
            ],
        ),
        (
            "cover-land-first.mka",
            vec![
                attached_file("cover_land.png", "image/png", 2, &landscape),
                attached_file("cover.png", "image/png", 1, &portrait),
            ],
        ),
    ] {
        let (covers, _) = read_covers(name, &with_attachments(&files));
        assert_eq!(covers.len(), 2, "{name}: {covers:?}");
        let fronts = covers
            .iter()
            .filter(|cover| cover.kind == CoverKind::Front)
            .count();
        assert_eq!(fronts, 1, "{name}: {covers:?}");
    }
}

// ---------------------------------------------------------------------------
// The EBML header
// ---------------------------------------------------------------------------

/// The segment of an ordinary file in the common layout.
fn common_segment() -> Vec<Vec<u8>> {
    let mut children = standard_head(Some("Info Title"), Some(1_000.0));
    children.push(tags(&[tag(
        targets_empty(),
        &[simple("ARTIST", "A"), simple("ALBUM", "B")],
    )]));
    children.push(cluster(1, 64));
    children
}

#[test]
fn an_ebml_header_with_a_void_before_the_doc_type_reads() {
    // RFC 8794: Void is a global element, allowed in any master element,
    // the EBML header included.
    let void = el(id::VOID, &[0; 48]);
    assert_eq!(void.len(), 50);
    let header = master(
        id::EBML,
        &[
            uint(id::EBML_VERSION, 1),
            uint(id::EBML_READ_VERSION, 1),
            uint(id::EBML_MAX_ID_LENGTH, 4),
            uint(id::EBML_MAX_SIZE_LENGTH, 8),
            void,
            string(id::DOC_TYPE, "matroska"),
            uint(id::DOC_TYPE_VERSION, 4),
            uint(id::DOC_TYPE_READ_VERSION, 2),
        ],
    );
    // The same header with every size, its own included, in 8 bytes.
    let wide = el8(
        id::EBML,
        &[
            el8(id::EBML_VERSION, &[1]),
            el8(id::EBML_READ_VERSION, &[1]),
            el8(id::EBML_MAX_ID_LENGTH, &[4]),
            el8(id::EBML_MAX_SIZE_LENGTH, &[8]),
            el8(id::VOID, &[0; 41]),
            el8(id::DOC_TYPE, b"matroska"),
            el8(id::DOC_TYPE_VERSION, &[4]),
            el8(id::DOC_TYPE_READ_VERSION, &[2]),
        ]
        .concat(),
    );
    for (name, header) in [("header-void.mka", header), ("header-wide.mka", wide)] {
        let file = mka_with_header(header, &common_segment());
        let read = read_props(name, &file);
        assert_eq!(read.file.format.name(), "MKA", "{name}");
        assert_eq!(
            read.file.tags,
            map(&[
                (TagField::Title, "Info Title"),
                (TagField::Artist, "A"),
                (TagField::Album, "B"),
            ]),
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------
// Writes: tags since #1024, covers since #1025
// ---------------------------------------------------------------------------

/// #1024 criterion 1; the write tests themselves are in `mka_write.rs`.
#[test]
fn a_tag_write_reads_back() {
    let original = standard_full();
    let path = write_temp(PREFIX, "write.mka", &original);
    let mut file = TagEngine::read(&path).expect("the file reads");
    file.tags.insert(TagField::Title, "A New Title".to_string());
    file.tags.insert(TagField::Artist, "Someone".to_string());
    let result = TagEngine::write(&file);
    let after = TagEngine::read(&path);
    std::fs::remove_file(&path).ok();
    result.expect("the write goes through since #1024");
    assert_eq!(after.expect("the file reads").tags, file.tags);
}

/// #1025 criterion 1; the cover write tests themselves are in
/// `mka_covers.rs`.
#[test]
fn a_cover_write_reads_back() {
    let mut children = standard_head(Some("T"), Some(1000.0));
    children.push(attachments(&[attached_file(
        "cover.png",
        "image/png",
        3,
        &png_bytes(2),
    )]));
    children.push(void_of_total_len(1024));
    children.push(cluster(1, 64));
    let original = mka(&children);
    for (name, covers) in [
        (
            "add-cover.mka",
            vec![CoverArt {
                mime: "image/jpeg".to_string(),
                data: jpeg_bytes(9),
                kind: CoverKind::Front,
                description: String::new(),
            }],
        ),
        ("remove-covers.mka", Vec::new()),
    ] {
        let path = write_temp(PREFIX, name, &original);
        let result = TagEngine::write_covers(&path, &covers);
        let after = TagEngine::read_covers(&path);
        std::fs::remove_file(&path).ok();
        result
            .unwrap_or_else(|error| panic!("{name}: the write goes through since #1025: {error}"));
        assert_eq!(after.expect("the covers read"), covers, "{name}");
    }
}

#[test]
fn writing_another_kind_of_tag_block_into_an_mka_fails_and_leaves_it_unchanged() {
    let original = standard_full();
    let content = TagBlockContent {
        tags: map(&[(TagField::Title, "Converted")]),
        covers: Vec::new(),
    };
    for kind in [
        TagBlockKind::Id3v2,
        TagBlockKind::VorbisComments,
        TagBlockKind::Ape,
    ] {
        let path = write_temp(PREFIX, "convert.mka", &original);
        let result = TagEngine::write_block(&path, kind, None, &content);
        let after = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(result.is_err(), "{kind:?}: the write must fail");
        assert!(after == original, "{kind:?}: the file changed");
    }
}

/// The FLAC of `executor.rs`: STREAMINFO, PADDING, one frame of silence.
const MINIMAL_FLAC: [u8; 76] = [
    0x66, 0x4c, 0x61, 0x43, 0x00, 0x00, 0x00, 0x22, 0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xf8,
    0xc9, 0x18, 0x00, 0xc2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xb8, 0xee,
];

fn set_artist_on(paths: &[&PathBuf]) -> ChangePlan {
    ChangePlan {
        description: "set artist".to_string(),
        changes: paths
            .iter()
            .map(|path| FileChange {
                path: path.to_path_buf(),
                tag_changes: vec![FieldChange {
                    field: TagField::Artist,
                    old: None,
                    new: Some("New Artist".to_string()),
                }],
                ..FileChange::default()
            })
            .collect(),
        ..ChangePlan::default()
    }
}

/// A batch over FLAC and MKA files writes all of them since #1024, and its
/// undo gives every one its fields back.
#[test]
fn a_batch_that_reaches_an_mka_writes_every_file_and_undoes() {
    let dir = temp_path(PREFIX, "batch");
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.flac");
    let b = dir.join("b.mka");
    let c = dir.join("c.flac");
    std::fs::write(&a, MINIMAL_FLAC).unwrap();
    // The MKA has no artist, so the plan's old value is current. A Void
    // before the cluster gives the tags room to grow: the writer does not
    // move clusters (#1024).
    let mut children = standard_head(Some("Info Title"), Some(185_000.0));
    children.push(tags(&[tag(targets_empty(), &[simple("ALBUM", "Record")])]));
    children.push(void_of_total_len(256));
    children.push(cluster(1, 64));
    std::fs::write(&b, mka(&children)).unwrap();
    std::fs::write(&c, MINIMAL_FLAC).unwrap();
    let b_before = TagEngine::read(&b).unwrap().tags;
    let mut journal = VecJournal::new();

    let result = Executor::apply(
        &set_artist_on(&[&a, &b, &c]),
        &mut journal,
        std::slice::from_ref(&dir),
    );
    let applied: Vec<Option<String>> = [&a, &b, &c]
        .iter()
        .map(|path| {
            TagEngine::read(path)
                .unwrap()
                .tags
                .get(&TagField::Artist)
                .cloned()
        })
        .collect();
    let undone = result
        .as_ref()
        .ok()
        .map(|batch| Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir)));
    let a_tags = TagEngine::read(&a).unwrap().tags;
    let b_tags = TagEngine::read(&b).unwrap().tags;
    let c_tags = TagEngine::read(&c).unwrap().tags;
    std::fs::remove_dir_all(&dir).ok();

    result.expect("the batch goes through since #1024");
    for artist in applied {
        assert_eq!(artist.as_deref(), Some("New Artist"));
    }
    undone.unwrap().expect("the undo goes through");
    assert!(!a_tags.contains_key(&TagField::Artist), "{a_tags:?}");
    assert!(!c_tags.contains_key(&TagField::Artist), "{c_tags:?}");
    assert_eq!(b_tags, b_before);
}
