//! Writing the tags of MKA files, removing the Matroska block, and undoing
//! both (#1024).
//!
//! Every file is built here from bytes by `mka_fixture`. The expected values
//! come from #1024 ("Where a value goes", "What stays" and the acceptance
//! criteria), from the field table of #1023, which says how a value reads
//! back, from RFC 9559 (Matroska) and RFC 8794 (EBML, the CRC-32), and from
//! the app's own rule for several values of one field
//! (`multi_value_separator`, #46). The structure of each written file is read
//! back with the strict reader of `mka_fixture`, not with the app's reader.

mod mka_fixture;

use std::path::{Path, PathBuf};

use mka_fixture::*;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{
    is_storable_custom_name_at, multi_value_separator, AudioFormat, TagBlockContent, TagBlockKind,
    TagEngine, TagField, TagIoError, TagMap, TrackFile,
};
use tagrex_core::plan::{BlockChange, ChangePlan, Executor, FieldChange, FileChange};

const PREFIX: &str = "mka-write";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A temp file that is removed when the test ends, failed or not.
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

/// A temp directory that is removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = temp_path(PREFIX, name);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn custom(name: &str) -> TagField {
    TagField::Custom(name.to_string())
}

fn map(pairs: &[(TagField, &str)]) -> TagMap {
    pairs
        .iter()
        .map(|(field, value)| (field.clone(), (*value).to_string()))
        .collect()
}

/// One change of a map, as a step of several writes in a row.
type Step<'a> = Box<dyn Fn(&mut TagMap) + 'a>;

/// Several values joined the way the app joins several values of one field.
fn joined(values: &[&str]) -> String {
    values.join(&multi_value_separator())
}

fn read(path: &Path) -> TagMap {
    TagEngine::read(path)
        .unwrap_or_else(|error| panic!("{} does not read: {error}", path.display()))
        .tags
}

fn write(path: &Path, tags: &TagMap) -> Result<(), TagIoError> {
    TagEngine::write(&TrackFile {
        path: path.to_path_buf(),
        format: AudioFormat::Matroska,
        tags: tags.clone(),
    })
}

/// What the executor does: read the file, change some fields, write the
/// whole map. Returns the map written.
fn edit(path: &Path, change: impl FnOnce(&mut TagMap)) -> TagMap {
    let mut tags = read(path);
    change(&mut tags);
    write(path, &tags)
        .unwrap_or_else(|error| panic!("the write of {} failed: {error}", path.display()));
    tags
}

/// Write `tags` and check that they read back as written.
fn write_and_read_back(path: &Path, tags: &TagMap, label: &str) {
    write(path, tags).unwrap_or_else(|error| panic!("{label}: the write failed: {error}"));
    assert_eq!(&read(path), tags, "{label}: the fields do not read back");
}

/// One `SimpleTag` as the strict reader sees it.
#[derive(Debug, Clone, PartialEq)]
struct Simple {
    name: String,
    language: Option<String>,
    string: Option<String>,
    binary: bool,
    nested: usize,
}

/// One `Tag` as the strict reader sees it.
#[derive(Debug, Clone)]
struct TagView {
    /// `TargetTypeValue`, else 30 for a `TargetType` of TRACK or SONG, else
    /// 50, the default of RFC 9559.
    level: u64,
    /// Whether `Targets` has a UID in it.
    limited: bool,
    /// Whether `Targets` has no children at all.
    empty_targets: bool,
    simples: Vec<Simple>,
}

fn tag_views(file: &[u8]) -> Vec<TagView> {
    let (_, segment) = header_and_segment(file, "tag views");
    let uid_ids = [
        id::TAG_TRACK_UID,
        id::TAG_EDITION_UID,
        id::TAG_CHAPTER_UID,
        id::TAG_ATTACHMENT_UID,
    ];
    let mut out = Vec::new();
    for tags in segment.all(id::TAGS) {
        for tag in tags.all(id::TAG) {
            let targets = tag.first(id::TARGETS);
            let level = targets
                .and_then(|t| t.first(id::TARGET_TYPE_VALUE))
                .map(|n| n.uint(file))
                .unwrap_or_else(|| {
                    let named = targets
                        .and_then(|t| t.first(id::TARGET_TYPE))
                        .map(|n| n.text(file).to_ascii_uppercase());
                    if matches!(named.as_deref(), Some("TRACK" | "SONG")) {
                        30
                    } else {
                        50
                    }
                });
            let limited =
                targets.is_some_and(|t| t.children.iter().any(|c| uid_ids.contains(&c.id)));
            let empty_targets = targets.is_some_and(|t| t.children.is_empty());
            let simples = tag
                .all(id::SIMPLE_TAG)
                .iter()
                .map(|simple| Simple {
                    name: simple
                        .first(id::TAG_NAME)
                        .map(|n| n.text(file))
                        .unwrap_or_default(),
                    language: simple.first(id::TAG_LANGUAGE).map(|n| n.text(file)),
                    string: simple.first(id::TAG_STRING).map(|n| n.text(file)),
                    binary: simple.first(id::TAG_BINARY).is_some(),
                    nested: simple.all(id::SIMPLE_TAG).len(),
                })
                .collect();
            out.push(TagView {
                level,
                limited,
                empty_targets,
                simples,
            });
        }
    }
    out
}

/// The `TagString`s of the `SimpleTag`s called `name` (exactly) at `level`,
/// in tags not limited to a UID, with no language or `und`.
fn values_at(file: &[u8], level: u64, name: &str) -> Vec<String> {
    tag_views(file)
        .iter()
        .filter(|tag| !tag.limited && tag.level == level)
        .flat_map(|tag| tag.simples.iter())
        .filter(|simple| simple.name == name)
        .filter(|simple| simple.language.as_deref().is_none_or(|l| l == "und"))
        .filter_map(|simple| simple.string.clone())
        .collect()
}

/// The `TagString`s of every `SimpleTag` called `name`, compared without
/// case, in tags not limited to a UID, at any level and in any language.
fn values_anywhere(file: &[u8], name: &str) -> Vec<String> {
    tag_views(file)
        .iter()
        .filter(|tag| !tag.limited)
        .flat_map(|tag| tag.simples.iter())
        .filter(|simple| simple.name.eq_ignore_ascii_case(name))
        .filter_map(|simple| simple.string.clone())
        .collect()
}

fn info_title(file: &[u8]) -> Option<String> {
    let (_, segment) = header_and_segment(file, "info title");
    info_title_of(file, &segment)
}

fn has_info_void(file: &[u8]) -> bool {
    let (_, segment) = header_and_segment(file, "info void");
    segment
        .all(id::INFO)
        .iter()
        .any(|info| info.first(id::VOID).is_some())
}

fn tags_elements(file: &[u8]) -> usize {
    let (_, segment) = header_and_segment(file, "tags");
    segment.all(id::TAGS).len()
}

/// Everything "What stays" names, `SimpleTag`s and UID tags included: the
/// structure, every tag limited to a UID in its order, and `kept` in order.
fn assert_all_kept(before: &[u8], after: &[u8], kept: &[Vec<u8>], label: &str) {
    assert_structure_kept(before, after, label);
    let (_, segment_before) = header_and_segment(before, label);
    let (_, segment_after) = header_and_segment(after, label);
    assert!(
        uid_tags(before, &segment_before) == uid_tags(after, &segment_after),
        "{label}: a tag limited to a UID changed, went or moved"
    );
    assert_in_order(&simple_tag_bytes(after, &segment_after), kept, label);
}

/// Room for the tags to grow in place: a `Void` before the first cluster.
/// With it, the writer does not move clusters (#1024). Without room, it
/// moves them to make some (#1028).
const ROOM: usize = 1024;

/// A file in the common encoder layout: the title in `Info`, the rest in one
/// tag with empty `Targets`, then a `Void` of [`ROOM`] bytes and the
/// clusters. No `SeekHead`.
fn common_file(title: Option<&str>, simples: &[Vec<u8>]) -> Vec<u8> {
    let mut children = vec![info_with_crc(title), tracks_with_crc()];
    if !simples.is_empty() {
        children.push(master_with_crc(id::TAGS, &[tag(targets_empty(), simples)]));
    }
    children.push(void_of_total_len(ROOM));
    children.extend(two_clusters());
    mka(&children)
}

/// A file in the standard layout with the given tags, then a `Void` of
/// [`ROOM`] bytes and the clusters. No `SeekHead`.
fn standard_file(tag_elements: &[Vec<u8>]) -> Vec<u8> {
    let mut children = vec![
        info_with_crc(None),
        tracks_with_crc(),
        master_with_crc(id::TAGS, tag_elements),
        void_of_total_len(ROOM),
    ];
    children.extend(two_clusters());
    mka(&children)
}

/// A file with no `Tags` and no `Info` `Title`: no Matroska block at all. Its
/// `SeekHead` has a `Void` after it, as the common encoder reserves, so it can
/// take an entry for new `Tags`.
fn untagged_file() -> Vec<u8> {
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(None),
        tracks_with_crc(),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::CUES],
        &CUE_TIMES,
    ))
}

/// Every field the app has, with values a file in either layout holds.
fn every_field() -> TagMap {
    let mut tags = map(&[
        (TagField::Title, "Новая песня"),
        (TagField::Album, "Альбом 日本語"),
        (TagField::TrackNumber, "4"),
        (TagField::TrackTotal, "11"),
        (TagField::DiscNumber, "2"),
        (TagField::DiscTotal, "3"),
        (TagField::Year, "2021-04-09"),
        (TagField::Comment, "A comment with an emoji 🎵"),
        (TagField::Publisher, "Label Two"),
        (TagField::Bpm, "126"),
        (TagField::Isrc, "USRC17607839"),
        (TagField::InitialKey, "11B"),
        (TagField::CatalogNumber, "CAT-002"),
        (TagField::Url, "https://example.com/release"),
        (TagField::MediaType, "CD"),
        (custom("MOOD"), "Dark"),
    ]);
    tags.insert(TagField::Artist, joined(&["Artist One", "Artist Two"]));
    tags.insert(TagField::AlbumArtist, "Various Artists".to_string());
    tags.insert(TagField::Genre, joined(&["House", "Techno"]));
    tags.insert(TagField::Composer, "Composer Ü".to_string());
    tags
}

// ---------------------------------------------------------------------------
// Criterion 1: each field reads back as written, in both layouts and in a
// file without tags
// ---------------------------------------------------------------------------

#[test]
fn every_field_round_trips_in_the_common_layout() {
    let rich = rich_common(false);
    let file = Temp::new("common-all.mka", &rich.bytes);
    // The custom fields the file already has stay in the map, as read.
    let mut tags = every_field();
    for (field, value) in read(file.path()) {
        if matches!(field, TagField::Custom(_)) {
            tags.entry(field).or_insert(value);
        }
    }
    write_and_read_back(file.path(), &tags, "common layout");
    let after = file.bytes();
    assert_all_kept(&rich.bytes, &after, &[], "common layout");
}

#[test]
fn every_field_round_trips_in_the_standard_layout() {
    let rich = rich_standard(false);
    let file = Temp::new("standard-all.mka", &rich.bytes);
    // Disc fields aside: a standard file without a level 40 tag has no disc,
    // see the test of the level 40 tag below.
    let mut tags = every_field();
    tags.remove(&TagField::DiscNumber);
    tags.remove(&TagField::DiscTotal);
    write_and_read_back(file.path(), &tags, "standard layout");
    let after = file.bytes();
    assert_all_kept(&rich.bytes, &after, &[], "standard layout");
}

#[test]
fn every_field_round_trips_in_a_file_without_tags() {
    let original = untagged_file();
    let file = Temp::new("untagged-all.mka", &original);
    assert!(read(file.path()).is_empty(), "the fixture has fields");
    write_and_read_back(file.path(), &every_field(), "file without tags");
    let after = file.bytes();
    assert_all_kept(&original, &after, &[], "file without tags");
}

#[test]
fn every_field_round_trips_in_a_file_with_an_unknown_segment_size() {
    for (name, rich) in [
        ("common", rich_common(true)),
        ("standard", rich_standard(true)),
    ] {
        let file = Temp::new(&format!("{name}-unknown-all.mka"), &rich.bytes);
        let mut tags = every_field();
        if name == "standard" {
            tags.remove(&TagField::DiscNumber);
            tags.remove(&TagField::DiscTotal);
        } else {
            tags.insert(custom("ENCODER"), "Lavf61.7.100".to_string());
        }
        write_and_read_back(file.path(), &tags, name);
        assert_all_kept(&rich.bytes, &file.bytes(), &[], name);
    }
}

/// A standard file with a track total at level 50 and no level 40 tag: a
/// new disc number must not take the track total with it. The table of #1023
/// reads the track total at 40 once a level 40 tag exists.
#[test]
fn a_new_disc_in_a_standard_file_keeps_the_track_total() {
    let original = standard_file(&[
        tag(
            targets_level(50),
            &[simple("TITLE", "The Album"), simple("TOTAL_PARTS", "12")],
        ),
        tag(
            targets_level(30),
            &[simple("TITLE", "Track Title"), simple("PART_NUMBER", "3")],
        ),
    ]);
    for (label, disc) in [
        ("number", vec![(TagField::DiscNumber, "1")]),
        (
            "number and total",
            vec![(TagField::DiscNumber, "1"), (TagField::DiscTotal, "2")],
        ),
    ] {
        let file = Temp::new("standard-disc.mka", &original);
        let mut tags = read(file.path());
        assert_eq!(
            tags.get(&TagField::TrackTotal).map(String::as_str),
            Some("12")
        );
        for (field, value) in disc {
            tags.insert(field, value.to_string());
        }
        write_and_read_back(file.path(), &tags, label);
        assert_structure_kept(&original, &file.bytes(), label);
    }
}

#[test]
fn number_pairs_vinyl_positions_and_dates_round_trip_in_both_layouts() {
    let cases: [(&str, &str, &str, &str, &str); 3] = [
        ("A1", "12", "1", "2", "1999"),
        ("7", "", "", "", "2019-05-03"),
        ("12", "12", "2", "", "1987-11"),
    ];
    for (layout, bytes) in [
        ("common", common_file(Some("T"), &[simple("ARTIST", "A")])),
        (
            "standard",
            standard_file(&[tag(targets_level(30), &[simple("TITLE", "T")])]),
        ),
        ("untagged", untagged_file()),
    ] {
        for (track, total, disc, disc_total, year) in cases {
            // The standard layout keeps a disc only with a level 40 tag;
            // its round trip is the test above.
            if layout == "standard" && !disc.is_empty() {
                continue;
            }
            let label = format!("{layout}: {track}/{total}, disc {disc}/{disc_total}, {year}");
            let file = Temp::new("pairs.mka", &bytes);
            let mut tags = read(file.path());
            for (field, value) in [
                (TagField::TrackNumber, track),
                (TagField::TrackTotal, total),
                (TagField::DiscNumber, disc),
                (TagField::DiscTotal, disc_total),
                (TagField::Year, year),
            ] {
                if value.is_empty() {
                    tags.remove(&field);
                } else {
                    tags.insert(field, value.to_string());
                }
            }
            write_and_read_back(file.path(), &tags, &label);
        }
    }
}

// ---------------------------------------------------------------------------
// Where a new value goes
// ---------------------------------------------------------------------------

/// "Common encoder layout, and a file without tags: into the one Tag with
/// empty Targets, under the names of that column. Track number and total go
/// into one PART_NUMBER as 3/12, disc number and total into one DISC as 1/2."
#[test]
fn a_file_without_tags_gets_one_tag_with_empty_targets_and_the_common_names() {
    let original = untagged_file();
    let file = Temp::new("untagged-names.mka", &original);
    let tags = map(&[
        (TagField::Title, "Title T"),
        (TagField::Artist, "Artist A"),
        (TagField::Album, "Album B"),
        (TagField::AlbumArtist, "Album Artist C"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::DiscNumber, "1"),
        (TagField::DiscTotal, "2"),
        (TagField::Year, "2019"),
        (TagField::Genre, "Genre G"),
        (TagField::Comment, "Comment C"),
        (TagField::Composer, "Composer D"),
        (TagField::Bpm, "124"),
        (TagField::Isrc, "GBAYE0601498"),
        (TagField::Url, "https://example.com/u"),
        (TagField::Publisher, "Publisher P"),
        (TagField::InitialKey, "8A"),
        (TagField::CatalogNumber, "CAT-1"),
        (TagField::MediaType, "Vinyl"),
        (custom("MOOD"), "Calm"),
    ]);
    write_and_read_back(file.path(), &tags, "untagged");
    let after = file.bytes();
    assert_structure_kept(&original, &after, "untagged");

    let views = tag_views(&after);
    assert_eq!(views.len(), 1, "not one Tag: {views:#?}");
    let only = &views[0];
    assert!(only.empty_targets, "the Tag's Targets are not empty");
    let mut names: Vec<(&str, &str)> = only
        .simples
        .iter()
        .map(|s| (s.name.as_str(), s.string.as_deref().unwrap_or("")))
        .collect();
    names.sort_unstable();
    let mut expected = vec![
        ("TITLE", "Title T"),
        ("ARTIST", "Artist A"),
        ("ALBUM", "Album B"),
        ("ALBUM_ARTIST", "Album Artist C"),
        ("PART_NUMBER", "3/12"),
        ("DISC", "1/2"),
        ("DATE", "2019"),
        ("GENRE", "Genre G"),
        ("COMMENT", "Comment C"),
        ("COMPOSER", "Composer D"),
        ("BPM", "124"),
        ("ISRC", "GBAYE0601498"),
        ("URL", "https://example.com/u"),
        ("PUBLISHER", "Publisher P"),
        ("INITIAL_KEY", "8A"),
        ("CATALOG_NUMBER", "CAT-1"),
        ("ORIGINAL_MEDIA_TYPE", "Vinyl"),
        ("MOOD", "Calm"),
    ];
    expected.sort_unstable();
    assert_eq!(names, expected);
}

#[test]
fn new_fields_in_the_common_layout_go_into_its_tag_with_the_number_pairs() {
    let original = common_file(Some("Song Title"), &[simple("ARTIST", "Artist A")]);
    let file = Temp::new("common-new.mka", &original);
    edit(file.path(), |tags| {
        tags.insert(TagField::Album, "Album B".to_string());
        tags.insert(TagField::AlbumArtist, "Album Artist C".to_string());
        tags.insert(TagField::TrackNumber, "3".to_string());
        tags.insert(TagField::TrackTotal, "12".to_string());
        tags.insert(TagField::DiscNumber, "1".to_string());
        tags.insert(TagField::DiscTotal, "2".to_string());
        tags.insert(TagField::Year, "2019".to_string());
        tags.insert(TagField::Publisher, "Publisher P".to_string());
    });
    let after = file.bytes();
    assert_structure_kept(&original, &after, "common");
    let views = tag_views(&after);
    assert_eq!(views.len(), 1, "a Tag was added: {views:#?}");
    assert!(views[0].empty_targets);
    for (name, value) in [
        ("ARTIST", "Artist A"),
        ("ALBUM", "Album B"),
        ("ALBUM_ARTIST", "Album Artist C"),
        ("PART_NUMBER", "3/12"),
        ("DISC", "1/2"),
        ("DATE", "2019"),
        ("PUBLISHER", "Publisher P"),
    ] {
        assert_eq!(values_at(&after, 50, name), vec![value], "{name}");
    }
    for name in [
        "TOTAL_PARTS",
        "DATE_RELEASED",
        "LABEL",
        "ALBUM_TITLE",
        "DISC_NUMBER",
    ] {
        assert!(values_anywhere(&after, name).is_empty(), "{name} written");
    }
}

/// "Standard layout: track fields into the level 30 Tag, album fields into
/// the level 50 Tag, the way the table reads them. A missing Tag of that
/// level is added. A level 50 Tag comes before the level 30 Tag."
#[test]
fn new_fields_in_the_standard_layout_go_to_level_30_and_to_a_new_level_50_tag_before_it() {
    let original = standard_file(&[tag(
        targets_level_named(30, "TRACK"),
        &[
            simple("TITLE", "Track Title"),
            simple("ARTIST", "Track Artist"),
        ],
    )]);
    let file = Temp::new("standard-new.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Album, "The Album".to_string());
        tags.insert(TagField::AlbumArtist, "Album Artist".to_string());
        tags.insert(TagField::TrackNumber, "3".to_string());
        tags.insert(TagField::TrackTotal, "12".to_string());
        tags.insert(TagField::Year, "2019-05-03".to_string());
        tags.insert(TagField::Genre, "House".to_string());
        tags.insert(TagField::Comment, "Comment".to_string());
        tags.insert(TagField::Composer, "Composer".to_string());
        tags.insert(TagField::Bpm, "124".to_string());
        tags.insert(TagField::Isrc, "GBAYE0601498".to_string());
        tags.insert(TagField::Url, "https://example.com/u".to_string());
        tags.insert(TagField::Publisher, "Label One".to_string());
        tags.insert(TagField::CatalogNumber, "CAT-001".to_string());
        tags.insert(TagField::MediaType, "Vinyl".to_string());
        tags.insert(TagField::InitialKey, "8A".to_string());
        tags.insert(custom("MOOD"), "Calm".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_structure_kept(&original, &after, "standard");

    let views = tag_views(&after);
    let levels: Vec<u64> = views
        .iter()
        .filter(|t| !t.limited)
        .map(|t| t.level)
        .collect();
    assert_eq!(
        levels,
        vec![50, 30],
        "a level 50 Tag before the level 30 Tag"
    );
    // At 50: the album fields.
    for (name, value) in [
        ("TITLE", "The Album"),
        ("ARTIST", "Album Artist"),
        ("TOTAL_PARTS", "12"),
        ("DATE_RELEASED", "2019-05-03"),
        ("LABEL", "Label One"),
        // The levels the table leaves open, decided during implementation.
        ("CATALOG_NUMBER", "CAT-001"),
        ("ORIGINAL_MEDIA_TYPE", "Vinyl"),
    ] {
        assert_eq!(values_at(&after, 50, name), vec![value], "{name} at 50");
    }
    // At 30: the track fields, the custom field at the level of the title.
    for (name, value) in [
        ("TITLE", "Track Title"),
        ("ARTIST", "Track Artist"),
        ("PART_NUMBER", "3"),
        ("GENRE", "House"),
        ("COMMENT", "Comment"),
        ("COMPOSER", "Composer"),
        ("BPM", "124"),
        ("ISRC", "GBAYE0601498"),
        ("URL", "https://example.com/u"),
        ("MOOD", "Calm"),
        ("INITIAL_KEY", "8A"),
    ] {
        assert_eq!(values_at(&after, 30, name), vec![value], "{name} at 30");
    }
    // Not the names of the common layout.
    for name in ["ALBUM", "ALBUM_ARTIST", "DATE", "DISC", "PUBLISHER"] {
        assert!(values_anywhere(&after, name).is_empty(), "{name} written");
    }
}

#[test]
fn a_standard_file_with_a_level_40_tag_gets_its_disc_and_track_total_there() {
    let original = standard_file(&[
        tag(
            targets_level(50),
            &[simple("TITLE", "The Album"), simple("TOTAL_PARTS", "2")],
        ),
        tag(
            targets_level(40),
            &[simple("PART_NUMBER", "1"), simple("TOTAL_PARTS", "12")],
        ),
        tag(
            targets_level(30),
            &[simple("TITLE", "Track Title"), simple("PART_NUMBER", "3")],
        ),
    ]);
    let file = Temp::new("level40.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::DiscNumber, "2".to_string());
        tags.insert(TagField::DiscTotal, "3".to_string());
        tags.insert(TagField::TrackTotal, "14".to_string());
        tags.insert(TagField::TrackNumber, "5".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(values_at(&after, 40, "PART_NUMBER"), vec!["2"]);
    assert_eq!(values_at(&after, 40, "TOTAL_PARTS"), vec!["14"]);
    assert_eq!(values_at(&after, 50, "TOTAL_PARTS"), vec!["3"]);
    assert_eq!(values_at(&after, 30, "PART_NUMBER"), vec!["5"]);
    let levels: Vec<u64> = tag_views(&after).iter().map(|t| t.level).collect();
    assert_eq!(
        levels,
        vec![50, 40, 30],
        "the tags moved or a tag was added"
    );
}

// ---------------------------------------------------------------------------
// A field the file already has is written where it is
// ---------------------------------------------------------------------------

#[test]
fn the_common_layout_keeps_label_and_date_released_where_they_are() {
    let original = common_file(
        Some("Song Title"),
        &[
            simple("ARTIST", "Artist A"),
            simple("LABEL", "Label One"),
            simple("DATE_RELEASED", "2019"),
        ],
    );
    let file = Temp::new("common-own-names.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Publisher, "Label Two".to_string());
        tags.insert(TagField::Year, "2020".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(values_at(&after, 50, "LABEL"), vec!["Label Two"]);
    assert_eq!(values_at(&after, 50, "DATE_RELEASED"), vec!["2020"]);
    assert!(values_anywhere(&after, "PUBLISHER").is_empty());
    assert!(values_anywhere(&after, "DATE").is_empty());
}

#[test]
fn the_common_layout_keeps_a_total_parts_where_it_is() {
    let original = common_file(
        Some("Song Title"),
        &[simple("PART_NUMBER", "3"), simple("TOTAL_PARTS", "10")],
    );
    let file = Temp::new("common-total-parts.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::TrackTotal, "12".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(values_at(&after, 50, "TOTAL_PARTS"), vec!["12"]);
    // No stale total anywhere else.
    for value in values_anywhere(&after, "PART_NUMBER") {
        if let Some((_, total)) = value.split_once('/') {
            assert_eq!(total, "12", "PART_NUMBER {value:?}");
        }
    }
}

#[test]
fn the_standard_layout_keeps_a_field_at_the_level_it_is_at() {
    // GENRE at 50 only, PUBLISHER (not LABEL) at 30, DATE_RELEASED at 30.
    let original = standard_file(&[
        tag(
            targets_level(50),
            &[simple("TITLE", "The Album"), simple("GENRE", "Album Genre")],
        ),
        tag(
            targets_level(30),
            &[
                simple("TITLE", "Track Title"),
                simple("PUBLISHER", "Publisher P"),
                simple("DATE_RELEASED", "2001"),
            ],
        ),
    ]);
    let file = Temp::new("standard-own-level.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Genre, "New Genre".to_string());
        tags.insert(TagField::Publisher, "Publisher Q".to_string());
        tags.insert(TagField::Year, "2002".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(values_at(&after, 50, "GENRE"), vec!["New Genre"]);
    assert!(
        values_at(&after, 30, "GENRE").is_empty(),
        "GENRE added at 30"
    );
    assert_eq!(values_at(&after, 30, "PUBLISHER"), vec!["Publisher Q"]);
    assert!(values_anywhere(&after, "LABEL").is_empty(), "LABEL added");
    assert_eq!(values_at(&after, 30, "DATE_RELEASED"), vec!["2002"]);
    assert!(values_at(&after, 50, "DATE_RELEASED").is_empty());
}

#[test]
fn a_name_in_another_case_is_written_under_its_own_spelling() {
    // Names compare without case (#1023), so `Mood` is the custom field MOOD
    // and `artist` the artist.
    let original = common_file(
        Some("Song Title"),
        &[simple("artist", "Artist A"), simple("Mood", "Calm")],
    );
    let file = Temp::new("own-case.mka", &original);
    let mut tags = read(file.path());
    let mood = tags
        .keys()
        .find(|f| matches!(f, TagField::Custom(n) if n.eq_ignore_ascii_case("MOOD")))
        .cloned()
        .expect("the custom field reads");
    tags.insert(mood, "Dark".to_string());
    tags.insert(TagField::Artist, "Artist B".to_string());
    write_and_read_back(file.path(), &tags, "own case");
    let after = file.bytes();
    assert_eq!(values_anywhere(&after, "ARTIST"), vec!["Artist B"]);
    assert_eq!(values_anywhere(&after, "MOOD"), vec!["Dark"]);
}

/// A field at two levels is written at the first level the table reads it
/// from; the copy at the other level stays (decided during implementation).
#[test]
fn a_field_at_two_levels_is_written_at_the_level_it_is_read_from() {
    let original = standard_file(&[
        tag(
            targets_level(50),
            &[simple("TITLE", "The Album"), simple("GENRE", "Album Genre")],
        ),
        tag(
            targets_level(30),
            &[
                simple("TITLE", "Track Title"),
                simple("GENRE", "Track Genre"),
            ],
        ),
    ]);
    let file = Temp::new("two-levels.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Genre, "New Genre".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(values_at(&after, 30, "GENRE"), vec!["New Genre"]);
    assert_eq!(values_at(&after, 50, "GENRE"), vec!["Album Genre"]);
}

/// A rewritten SimpleTag keeps the SimpleTags nested in it (decided during
/// implementation).
#[test]
fn a_rewritten_simple_tag_keeps_its_nested_simple_tags() {
    let rich = rich_standard(false);
    let file = Temp::new("nested.mka", &rich.bytes);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Composer, "New Composer".to_string());
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    let composer: Vec<Simple> = tag_views(&after)
        .into_iter()
        .filter(|t| !t.limited && t.level == 30)
        .flat_map(|t| t.simples)
        .filter(|s| s.name == "COMPOSER")
        .collect();
    assert_eq!(composer.len(), 1, "{composer:?}");
    assert_eq!(composer[0].string.as_deref(), Some("New Composer"));
    assert_eq!(composer[0].nested, 1, "the nested SimpleTag went");
    let nested = simple("SORT_WITH", "Composer, Track");
    assert!(
        after.windows(nested.len()).any(|w| w == nested.as_slice()),
        "the nested SimpleTag changed"
    );
    // Everything else stays, the old COMPOSER aside.
    let kept: Vec<Vec<u8>> = rich
        .kept_simples
        .iter()
        .filter(|s| !s.windows(8).any(|w| w == b"COMPOSER"))
        .cloned()
        .collect();
    assert_all_kept(&rich.bytes, &after, &kept, "nested");
}

// ---------------------------------------------------------------------------
// Cleared fields and several values
// ---------------------------------------------------------------------------

#[test]
fn a_cleared_field_removes_its_simple_tags_in_the_common_layout() {
    let original = common_file(
        Some("Song Title"),
        &[
            simple("ARTIST", "Artist One"),
            simple("ARTIST", "Artist Two"),
            simple("ALBUM", "Album X"),
            simple("PART_NUMBER", "3/12"),
            simple("DISC", "1/2"),
            simple("MOOD", "Calm"),
            simple("GENRE", "House"),
        ],
    );
    let file = Temp::new("common-clear.mka", &original);
    let written = edit(file.path(), |tags| {
        for field in [
            TagField::Artist,
            TagField::Album,
            TagField::TrackNumber,
            TagField::TrackTotal,
            TagField::DiscNumber,
            TagField::DiscTotal,
            custom("MOOD"),
        ] {
            tags.remove(&field);
        }
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(
        written,
        map(&[(TagField::Title, "Song Title"), (TagField::Genre, "House")])
    );
    for name in ["ARTIST", "ALBUM", "PART_NUMBER", "DISC", "MOOD"] {
        assert!(values_anywhere(&after, name).is_empty(), "{name} stayed");
    }
    assert_eq!(values_anywhere(&after, "GENRE"), vec!["House"]);
    assert_structure_kept(&original, &after, "cleared");
}

#[test]
fn a_cleared_field_removes_its_simple_tags_in_the_standard_layout() {
    let rich = rich_standard(false);
    let file = Temp::new("standard-clear.mka", &rich.bytes);
    let written = edit(file.path(), |tags| {
        tags.remove(&TagField::Album);
        tags.remove(&TagField::Year);
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    // The album is TITLE at 50; the track title at 30 stays.
    assert!(
        values_at(&after, 50, "TITLE").is_empty(),
        "the album stayed"
    );
    assert_eq!(values_at(&after, 30, "TITLE"), vec!["Track Title"]);
    assert_eq!(values_at(&after, 30, "ARTIST"), vec!["Track Artist"]);
    assert!(values_anywhere(&after, "DATE_RELEASED").is_empty());
    assert_all_kept(&rich.bytes, &after, &rich.kept_simples, "standard cleared");
}

/// A write whose fields would not read back as the map passed in is refused
/// with an error that names them, and the file does not change (decided
/// during implementation). Clearing the artist of a standard file with an
/// ARTIST at level 50 would read the album artist as the artist (the table of
/// #1023 reads it at 30, else at 50).
#[test]
fn clearing_an_artist_that_would_read_the_album_artist_is_refused() {
    for (label, track) in [
        ("no ARTIST at 30", vec![simple("TITLE", "T")]),
        (
            "ARTIST at 30 and at 50",
            vec![simple("TITLE", "T"), simple("ARTIST", "Track Artist")],
        ),
    ] {
        let original = standard_file(&[
            tag(
                targets_level(50),
                &[simple("TITLE", "Alb"), simple("ARTIST", "AA")],
            ),
            tag(targets_level(30), &track),
        ]);
        assert_refused_naming(label, &original, &["artist"], |tags| {
            tags.remove(&TagField::Artist);
        });
    }
}

/// Clearing a field whose undetermined-language SimpleTags go while a copy
/// in another language stays would read that copy (#1023: the plain value
/// first, the localised one as the fallback): refused (decided during
/// implementation).
#[test]
fn clearing_a_field_with_a_copy_in_another_language_is_refused() {
    assert_refused_naming("jpn ALBUM", &rich_common(false).bytes, &["album"], |tags| {
        tags.remove(&TagField::Album);
    });
    // The review's case: an artist in English only.
    let original = common_file(
        Some("Song Title"),
        &[simple_lang("ARTIST", "eng", "English Artist")],
    );
    assert_refused_naming("eng ARTIST only", &original, &["artist"], |tags| {
        assert_eq!(
            tags.get(&TagField::Artist).map(String::as_str),
            Some("English Artist")
        );
        tags.remove(&TagField::Artist);
    });
}

/// [`assert_refused`], with an error that names each of `fields` (compared
/// without case).
fn assert_refused_naming(
    label: &str,
    original: &[u8],
    fields: &[&str],
    change: impl FnOnce(&mut TagMap),
) {
    let file = Temp::new("refused.mka", original);
    let mut tags = read(file.path());
    change(&mut tags);
    let result = write(file.path(), &tags);
    let after = file.bytes();
    let error = match result {
        Ok(()) => panic!("{label}: the write went through"),
        Err(error) => error.to_string().to_lowercase(),
    };
    for field in fields {
        assert!(
            error.contains(field),
            "{label}: the error does not name {field}: {error}"
        );
    }
    assert!(after == original, "{label}: the file changed");
}

/// A number cleared with its total kept: PART_NUMBER "/12" and DISC "/2",
/// which read back as no number and the total (decided during
/// implementation).
#[test]
fn a_cleared_number_keeps_its_total_after_the_slash() {
    let original = common_file(
        Some("Song Title"),
        &[simple("PART_NUMBER", "3/12"), simple("DISC", "1/2")],
    );
    let file = Temp::new("number-cleared.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.remove(&TagField::TrackNumber);
        tags.remove(&TagField::DiscNumber);
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_eq!(
        written,
        map(&[
            (TagField::Title, "Song Title"),
            (TagField::TrackTotal, "12"),
            (TagField::DiscTotal, "2"),
        ])
    );
    assert_eq!(values_at(&after, 50, "PART_NUMBER"), vec!["/12"]);
    assert_eq!(values_at(&after, 50, "DISC"), vec!["/2"]);
}

/// "Multiple values of one field: in the standard layout they become several
/// SimpleTags with the same name, as the specification has it. In the common
/// encoder layout and in a file without tags they stay one SimpleTag, joined
/// with the multi-value separator."
#[test]
fn several_values_are_several_simple_tags_in_the_standard_layout_and_one_in_the_common() {
    let artists = joined(&["Artist One", "Artist Two"]);
    let genres = joined(&["House", "Techno", "Dub"]);
    let composers = joined(&["Composer One", "Composer Two"]);
    for (layout, bytes, level, several) in [
        (
            "common",
            common_file(Some("Song Title"), &[simple("ARTIST", "Old")]),
            50,
            false,
        ),
        (
            "standard",
            standard_file(&[tag(targets_level(30), &[simple("TITLE", "T")])]),
            30,
            true,
        ),
        ("untagged", untagged_file(), 50, false),
    ] {
        let file = Temp::new("several.mka", &bytes);
        let written = edit(file.path(), |tags| {
            tags.insert(TagField::Artist, artists.clone());
            tags.insert(TagField::Genre, genres.clone());
            tags.insert(TagField::Composer, composers.clone());
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{layout}");
        let expected = |values: &[&str], whole: &str| -> Vec<String> {
            if several {
                values.iter().map(|v| (*v).to_string()).collect()
            } else {
                vec![whole.to_string()]
            }
        };
        assert_eq!(
            values_at(&after, level, "ARTIST"),
            expected(&["Artist One", "Artist Two"], &artists),
            "{layout}"
        );
        assert_eq!(
            values_at(&after, level, "GENRE"),
            expected(&["House", "Techno", "Dub"], &genres),
            "{layout}"
        );
        assert_eq!(
            values_at(&after, level, "COMPOSER"),
            expected(&["Composer One", "Composer Two"], &composers),
            "{layout}"
        );
        // One Tag holds the values of one field.
        for name in ["ARTIST", "GENRE", "COMPOSER"] {
            let tags_with: usize = tag_views(&after)
                .iter()
                .filter(|t| t.simples.iter().any(|s| s.name == name))
                .count();
            assert_eq!(tags_with, 1, "{layout}: {name} in {tags_with} tags");
        }
    }
}

#[test]
fn a_value_with_the_separator_in_a_single_value_field_reads_back_whole() {
    let file = Temp::new("separator.mka", &untagged_file());
    let title = joined(&["Hello", "Goodbye"]);
    let album = joined(&["Part One", "Part Two"]);
    let tags = map(&[(TagField::Title, &title), (TagField::Album, &album)]);
    write_and_read_back(file.path(), &tags, "separator");
}

/// Two SimpleTags of one name in a common file, the field untouched by the
/// write: a field that does not change is not touched at all, so they stay
/// two (decided during implementation).
#[test]
fn several_values_that_stay_the_same_keep_their_simple_tags() {
    let original = common_file(
        Some("Song Title"),
        &[
            simple("MOOD", "Calm"),
            simple("MOOD", "Dark"),
            simple("ARTIST", "Artist One"),
            simple("ARTIST", "Artist Two"),
        ],
    );
    let file = Temp::new("several-kept.mka", &original);
    let before = read(file.path());
    assert_eq!(
        before.get(&custom("MOOD")).map(String::as_str),
        Some(joined(&["Calm", "Dark"]).as_str())
    );
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Album, "Album".to_string());
    });
    assert_eq!(read(file.path()), written);
    let after = file.bytes();
    assert_eq!(values_anywhere(&after, "MOOD"), vec!["Calm", "Dark"]);
    assert_eq!(
        values_anywhere(&after, "ARTIST"),
        vec!["Artist One", "Artist Two"]
    );
    assert_structure_kept(&original, &after, "several kept");
}

// ---------------------------------------------------------------------------
// The Info Title of the common encoder layout
// ---------------------------------------------------------------------------

/// A title that fits where the old one is changes `Info` `Title`, and no
/// `TITLE` is added to the tag (decided during implementation). "Fits" is the
/// `Info` element and the `Void`s directly after it, rewritten with the title
/// changed. A file whose only block is the `Info` `Title` is in the common
/// layout too.
#[test]
fn a_title_that_fits_changes_the_info_title_only() {
    for (label, simples, title) in [
        (
            "same length",
            vec![simple("ARTIST", "Artist A")],
            "Other Song",
        ),
        ("shorter", vec![simple("ARTIST", "Artist A")], "Song"),
        ("one letter", vec![simple("ARTIST", "Artist A")], "S"),
        ("no tags, same length", Vec::new(), "Other Song"),
        ("no tags, shorter", Vec::new(), "Song"),
    ] {
        let original = common_file(Some("Song Title"), &simples);
        let file = Temp::new("title-fits.mka", &original);
        edit(file.path(), |tags| {
            tags.insert(TagField::Title, title.to_string());
        });
        let after = file.bytes();
        assert_eq!(
            read(file.path()).get(&TagField::Title).map(String::as_str),
            Some(title),
            "{label}"
        );
        assert_eq!(info_title(&after).as_deref(), Some(title), "{label}");
        assert!(
            values_anywhere(&after, "TITLE").is_empty(),
            "{label}: a TITLE was added to the tag"
        );
        assert_structure_kept(&original, &after, label);
    }
}

/// A longer title fits when a `Void` directly after `Info` gives it room.
#[test]
fn a_longer_title_fits_into_a_void_after_info() {
    let title = "A Much Longer Song Title Than Before";
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        void_of_total_len(64),
        tracks_with_crc(),
        master_with_crc(
            id::TAGS,
            &[tag(targets_empty(), &[simple("ARTIST", "Artist A")])],
        ),
        void_of_total_len(ROOM),
    ];
    children.extend(two_clusters());
    let original = mka(&children);
    let file = Temp::new("title-void.mka", &original);
    edit(file.path(), |tags| {
        tags.insert(TagField::Title, title.to_string());
    });
    let after = file.bytes();
    assert_eq!(
        read(file.path()).get(&TagField::Title).map(String::as_str),
        Some(title)
    );
    assert_eq!(info_title(&after).as_deref(), Some(title));
    assert!(values_anywhere(&after, "TITLE").is_empty(), "TITLE added");
    assert_structure_kept(&original, &after, "longer into a void");
}

/// "If the new value does not fit where the old one is, Info Title is
/// replaced by an EBML Void element and the title goes into the tag as
/// TITLE." `Info` is followed by `Tracks` here, with no `Void` between.
#[test]
fn a_title_that_does_not_fit_leaves_info_for_the_tag() {
    for (label, simples, title) in [
        (
            "longer",
            vec![simple("ARTIST", "Artist A")],
            "A Much Longer Song Title Than Before, With Words",
        ),
        (
            "non-ascii",
            vec![simple("ARTIST", "Artist A")],
            "Песня номер один",
        ),
        ("no tags", Vec::new(), "A Much Longer Song Title"),
    ] {
        let original = common_file(Some("Song Title"), &simples);
        let file = Temp::new("title-other.mka", &original);
        edit(file.path(), |tags| {
            tags.insert(TagField::Title, title.to_string());
        });
        let after = file.bytes();
        assert_eq!(
            read(file.path()).get(&TagField::Title).map(String::as_str),
            Some(title),
            "{label}"
        );
        assert_eq!(info_title(&after), None, "{label}: Info kept a Title");
        assert!(
            has_info_void(&after),
            "{label}: the Info Title was not replaced by a Void"
        );
        assert_eq!(values_at(&after, 50, "TITLE"), vec![title], "{label}");
        assert_structure_kept(&original, &after, label);
    }
}

#[test]
fn a_cleared_title_removes_the_info_title_and_the_tag_title() {
    for (label, simples) in [
        ("info only", vec![simple("ARTIST", "Artist A")]),
        (
            "info and tag",
            vec![simple("TITLE", "Song Title"), simple("ARTIST", "Artist A")],
        ),
    ] {
        let original = common_file(Some("Song Title"), &simples);
        let file = Temp::new("title-clear.mka", &original);
        let written = edit(file.path(), |tags| {
            tags.remove(&TagField::Title);
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert!(!written.contains_key(&TagField::Title));
        assert_eq!(info_title(&after), None, "{label}: the Info Title stayed");
        assert!(
            values_anywhere(&after, "TITLE").is_empty(),
            "{label}: a TITLE stayed"
        );
        assert_structure_kept(&original, &after, label);
    }
}

#[test]
fn a_title_in_both_the_tag_and_info_changes_in_both() {
    let original = common_file(
        Some("Song Title"),
        &[simple("TITLE", "Song Title"), simple("ARTIST", "Artist A")],
    );
    for title in ["Other Song", "A Title Much Longer Than The Old One"] {
        let file = Temp::new("title-both.mka", &original);
        edit(file.path(), |tags| {
            tags.insert(TagField::Title, title.to_string());
        });
        let after = file.bytes();
        assert_eq!(values_at(&after, 50, "TITLE"), vec![title]);
        // The same length fits in Info; the longer one does not, and Info
        // then has no Title.
        let info = info_title(&after);
        let expected = (title.len() == "Song Title".len()).then_some(title);
        assert_eq!(info.as_deref(), expected, "{title}");
    }
}

#[test]
fn a_title_in_a_file_with_only_an_info_title_reads_back_after_other_writes() {
    // Several writes, the title untouched: it stays, in Info or in the tag.
    let original = common_file(Some("Song Title"), &[]);
    let file = Temp::new("title-untouched.mka", &original);
    for n in 0..3 {
        edit(file.path(), |tags| {
            tags.insert(TagField::Artist, format!("Artist {n}"));
        });
        assert_eq!(
            read(file.path()).get(&TagField::Title).map(String::as_str),
            Some("Song Title"),
            "write {n}"
        );
    }
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

#[test]
fn text_is_written_as_utf8_and_reads_back_the_same() {
    let long_title: String = "Długi tytuł ".repeat(30).trim_end().to_string();
    let values = [
        ("cyrillic", "Кино — Группа крови"),
        ("cjk", "東京事変 – 群青日和"),
        ("emoji", "🎵🎶 Song 🎧"),
        ("combining", "Cafe\u{301} Del Mar"),
        ("rtl", "שלום עולם"),
        ("long", long_title.as_str()),
    ];
    for (label, value) in values {
        let file = Temp::new("utf8.mka", &untagged_file());
        let tags = map(&[(TagField::Artist, value), (custom("NOTE"), value)]);
        write_and_read_back(file.path(), &tags, label);
        let after = file.bytes();
        let (_, segment) = header_and_segment(&after, label);
        // The TagString is the value's UTF-8, nothing more (RFC 9559).
        let strings: Vec<Vec<u8>> = segment
            .all(id::TAGS)
            .iter()
            .flat_map(|t| t.all(id::TAG))
            .flat_map(|t| t.all(id::SIMPLE_TAG))
            .filter_map(|s| s.first(id::TAG_STRING))
            .map(|s| {
                let body = s.body(&after);
                let len = body.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1);
                body[..len].to_vec()
            })
            .collect();
        assert_eq!(
            strings,
            vec![value.as_bytes().to_vec(), value.as_bytes().to_vec()],
            "{label}"
        );
    }
}

// ---------------------------------------------------------------------------
// Criterion 3: what stays
// ---------------------------------------------------------------------------

#[test]
fn a_write_to_a_standard_file_keeps_everything_else() {
    for unknown in [false, true] {
        let rich = rich_standard(unknown);
        let label = format!("standard, unknown size: {unknown}");
        let file = Temp::new("standard-keep.mka", &rich.bytes);
        let written = edit(file.path(), |tags| {
            tags.insert(TagField::Title, "A New Track Title".to_string());
            tags.insert(TagField::Artist, "New Artist".to_string());
            tags.insert(TagField::Album, "A New Album Title".to_string());
            tags.insert(TagField::Genre, "House".to_string());
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert_all_kept(&rich.bytes, &after, &rich.kept_simples, &label);
        // The German title stays, the plain one is the new one.
        assert_eq!(values_at(&after, 30, "TITLE"), vec!["A New Track Title"]);
        // Only the common layout changes Info Title (decided during
        // implementation).
        assert_eq!(
            info_title(&after).as_deref(),
            Some("Info Title Of A Standard File"),
            "{label}"
        );
    }
}

#[test]
fn a_write_to_a_common_file_keeps_everything_else() {
    for unknown in [false, true] {
        let rich = rich_common(unknown);
        let label = format!("common, unknown size: {unknown}");
        let file = Temp::new("common-keep.mka", &rich.bytes);
        let written = edit(file.path(), |tags| {
            tags.insert(TagField::Artist, "New Artist".to_string());
            tags.insert(TagField::Album, "A New Album".to_string());
            tags.insert(TagField::Genre, "House".to_string());
            tags.insert(TagField::Comment, "Comment".to_string());
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert_all_kept(&rich.bytes, &after, &rich.kept_simples, &label);
        assert_eq!(info_title(&after).as_deref(), Some("Song Title"), "{label}");
    }
}

#[test]
fn several_writes_in_a_row_keep_everything_else() {
    for (layout, rich) in [
        ("common", rich_common(false)),
        ("standard", rich_standard(false)),
        ("common, unknown size", rich_common(true)),
    ] {
        let file = Temp::new("several-writes.mka", &rich.bytes);
        let long = "x".repeat(5000);
        let steps: Vec<Step> = vec![
            Box::new(|tags| {
                tags.insert(TagField::Artist, "Short".to_string());
            }),
            Box::new(|tags| {
                tags.insert(TagField::Comment, long.clone());
            }),
            Box::new(|tags| {
                tags.insert(TagField::Comment, "c".to_string());
                tags.insert(TagField::Genre, joined(&["A", "B"]));
            }),
            Box::new(|tags| {
                tags.remove(&TagField::Comment);
                tags.insert(TagField::Album, "Альбом".to_string());
            }),
            Box::new(|tags| {
                tags.insert(TagField::Title, "A Title Of Some Length".to_string());
            }),
            Box::new(|tags| {
                tags.insert(TagField::Comment, long.repeat(3));
                tags.insert(TagField::Year, "2024".to_string());
            }),
        ];
        for (n, step) in steps.iter().enumerate() {
            let label = format!("{layout}, write {n}");
            let written = edit(file.path(), step);
            let after = file.bytes();
            assert_eq!(read(file.path()), written, "{label}");
            assert_all_kept(&rich.bytes, &after, &rich.kept_simples, &label);
        }
    }
}

fn grow_tags_element() -> Vec<u8> {
    master_with_crc(
        id::TAGS,
        &[
            tag(targets_empty(), &[simple("ARTIST", "A")]),
            chapter_tag(),
        ],
    )
}

fn grow_head() -> Vec<Vec<u8>> {
    vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        chapters(EDITION_UID_1, CHAPTER_UID_1, "Intro"),
        attachments_with_crc(),
    ]
}

/// The children of a segment with the tags right before the first cluster,
/// `room` a `Void` between them (none when `None`).
fn tags_before_clusters(room: Option<usize>) -> Vec<Vec<u8>> {
    let mut children = grow_head();
    children.push(grow_tags_element());
    if let Some(room) = room {
        children.push(void_of_total_len(room));
    }
    children.extend(two_clusters());
    children.push(cues_of_two());
    children
}

/// The children of a segment with the tags at its end, after the cues.
fn tags_at_the_end() -> Vec<Vec<u8>> {
    let mut children = grow_head();
    children.extend(two_clusters());
    children.push(cues_of_two());
    children.push(grow_tags_element());
    children
}

const SEEK_ALL: [u32; 6] = [
    id::INFO,
    id::TRACKS,
    id::CHAPTERS,
    id::ATTACHMENTS,
    id::TAGS,
    id::CUES,
];

/// `children` behind a `SeekHead` for `targets` with a `Void` of `room`
/// bytes after it, as the common encoder reserves.
fn with_seek_room(children: &[Vec<u8>], targets: &[u32], room: usize) -> Vec<Vec<u8>> {
    let mut all = vec![void_of_total_len(room)];
    all.extend(children.iter().cloned());
    segment_children(&all, targets, &CUE_TIMES)
}

/// Tags that grow by about 24 KB where the file has room for them: a
/// `SeekHead` with a `Void` after it (the tags can go to the end), tags that
/// are at the end already, or a `Void` before the first cluster that is big
/// enough.
#[test]
fn tags_that_grow_past_their_space_keep_everything_else() {
    let cases = [
        (
            "before the clusters, seek head with room",
            mka(&with_seek_room(&tags_before_clusters(None), &SEEK_ALL, 64)),
        ),
        (
            "at the end, seek head",
            mka(&segment_children(&tags_at_the_end(), &SEEK_ALL, &CUE_TIMES)),
        ),
        (
            "at the end, no seek head",
            mka(&segment_children(&tags_at_the_end(), &[], &CUE_TIMES)),
        ),
        (
            "before the clusters, a big void after them, no seek head",
            mka(&segment_children(
                &tags_before_clusters(Some(30_000)),
                &[],
                &CUE_TIMES,
            )),
        ),
        (
            "before the clusters, seek head with room, unknown size",
            mka_unknown_segment_size(&with_seek_room(&tags_before_clusters(None), &SEEK_ALL, 64)),
        ),
    ];
    for (label, original) in cases {
        let file = Temp::new("grow.mka", &original);
        let written = edit(file.path(), |tags| {
            tags.insert(TagField::Comment, "grown ".repeat(4000));
            tags.insert(TagField::Album, "An Album".to_string());
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert_all_kept(&original, &after, &[], label);
        // And back down again.
        let written = edit(file.path(), |tags| {
            tags.remove(&TagField::Comment);
        });
        assert_eq!(read(file.path()), written, "{label}: shrunk");
        assert_all_kept(&original, &file.bytes(), &[], label);
    }
}

/// A write the file has no room for goes through since #1028, which
/// replaced the decision of #1024 (the writer never moves the audio, and
/// refuses such a write): the fields read back, and "What stays" holds, the
/// clusters byte for byte and in their order and the `Cues` pointing at the
/// same clusters. What else a write without room must do is in
/// `mka_make_room.rs`.
fn assert_written_without_room(label: &str, original: &[u8], change: impl FnOnce(&mut TagMap)) {
    let file = Temp::new("no-room.mka", original);
    let mut tags = read(file.path());
    change(&mut tags);
    write(file.path(), &tags).unwrap_or_else(|error| panic!("{label}: the write failed: {error}"));
    assert_eq!(
        read(file.path()),
        tags,
        "{label}: the fields do not read back"
    );
    assert_structure_kept(original, &file.bytes(), label);
}

/// Case (1) of #1028, which replaced decision (1) of #1024: the tags would
/// have to move past the first cluster, and no `SeekHead` could point at
/// them there. The write goes through.
#[test]
fn tags_that_must_move_past_the_clusters_without_a_seek_head_are_written() {
    let original = mka(&segment_children(
        &tags_before_clusters(None),
        &[],
        &CUE_TIMES,
    ));
    assert_written_without_room("no seek head", &original, |tags| {
        tags.insert(TagField::Comment, "grown ".repeat(4000));
    });
    // A Void before the clusters that is too small.
    let original = mka(&segment_children(
        &tags_before_clusters(Some(64)),
        &[],
        &CUE_TIMES,
    ));
    assert_written_without_room("a small void", &original, |tags| {
        tags.insert(TagField::Comment, "grown ".repeat(4000));
    });
}

/// Case (2) of #1028, which replaced decision (2) of #1024: new tags need an
/// entry in a `SeekHead` that has no room for one: no `Void` after it, and
/// none before the first cluster either. The write goes through.
#[test]
fn a_new_seek_head_entry_without_room_is_written() {
    let mut children = vec![info_with_crc(None), tracks_with_crc()];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let original = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::CUES],
        &CUE_TIMES,
    ));
    assert_written_without_room("no room in the seek head", &original, |tags| {
        tags.insert(TagField::Artist, "Artist".to_string());
        tags.insert(TagField::Comment, "c".repeat(3000));
    });
}

/// Case (3) of #1028, which replaced decision (3) of #1024: a segment whose
/// size field is two bytes long can state 16382 bytes at most (RFC 8794).
/// Tags that make it bigger go through: the size field is made wider, and
/// the segment size is right.
#[test]
fn a_segment_that_outgrows_its_size_field_is_written() {
    let children = with_seek_room(&tags_at_the_end(), &SEEK_ALL, 64);
    let original = mka_with_segment_size_len(&children, 2);
    assert!(original.len() < 16_000);
    assert_written_without_room("a two-byte segment size", &original, |tags| {
        tags.insert(TagField::Comment, "y".repeat(20_000));
    });
}

/// A `Cluster` of unknown size is written (decided during implementation):
/// RFC 9559 allows one, and it ends where the next top-level element starts.
#[test]
fn a_file_with_a_cluster_of_unknown_size_is_written() {
    let mut block = vec![0x81, 0x00, 0x00, 0x80];
    block.extend(audio_bytes(4, 300));
    let live_cluster = el_with_size(
        id::CLUSTER,
        &UNKNOWN_SIZE_8,
        &[uint(id::TIMESTAMP, 0), el(id::SIMPLE_BLOCK, &block)].concat(),
    );
    let tags_element = || {
        master_with_crc(
            id::TAGS,
            &[tag(targets_empty(), &[simple("ARTIST", "Artist A")])],
        )
    };
    let cases = [
        (
            "tags before the cluster",
            mka(&[
                info_with_crc(Some("Song Title")),
                tracks_with_crc(),
                tags_element(),
                void_of_total_len(ROOM),
                live_cluster.clone(),
            ]),
        ),
        (
            "tags after the cluster",
            mka(&[
                info_with_crc(Some("Song Title")),
                tracks_with_crc(),
                live_cluster.clone(),
                tags_element(),
            ]),
        ),
    ];
    for (label, original) in cases {
        let file = Temp::new("live.mka", &original);
        let written = edit(file.path(), |tags| {
            tags.insert(TagField::Artist, "Artist B".to_string());
            tags.insert(TagField::Album, "Album".to_string());
        });
        assert_eq!(read(file.path()), written, "{label}");
        assert_structure_kept(&original, &file.bytes(), label);
    }
}

#[test]
fn a_write_leaves_the_other_files_alone() {
    let dir = TempDir::new("others");
    let rich = rich_common(false);
    let target = dir.file("a.mka", &rich.bytes);
    let sibling = dir.file("b.mka", &rich.bytes);
    let other = dir.file("c.txt", b"not audio");
    edit(&target, |tags| {
        tags.insert(TagField::Comment, "z".repeat(3000));
    });
    assert!(std::fs::read(&sibling).unwrap() == rich.bytes);
    assert!(std::fs::read(&other).unwrap() == b"not audio");
    let names: Vec<String> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 3, "files left behind: {names:?}");
}

#[test]
fn a_write_of_the_fields_as_read_changes_no_field() {
    for (layout, rich) in [
        ("common", rich_common(false)),
        ("standard", rich_standard(false)),
    ] {
        let file = Temp::new("unchanged.mka", &rich.bytes);
        let before = read(file.path());
        write(file.path(), &before).unwrap();
        assert_eq!(read(file.path()), before, "{layout}");
        assert_all_kept(&rich.bytes, &file.bytes(), &rich.kept_simples, layout);
    }
}

// ---------------------------------------------------------------------------
// Criterion 4: removing the block
// ---------------------------------------------------------------------------

fn assert_removed(original: &[u8], after: &[u8], path: &Path, label: &str) {
    assert_eq!(tags_elements(after), 0, "{label}: a Tags element stayed");
    assert_eq!(info_title(after), None, "{label}: the Info Title stayed");
    assert_structure_kept(original, after, label);
    let read = TagEngine::read_with_props(path).unwrap();
    assert!(read.file.tags.is_empty(), "{label}: {:?}", read.file.tags);
    assert!(read.blocks.is_empty(), "{label}: {:?}", read.blocks);
}

#[test]
fn removing_the_block_leaves_no_tags_and_no_info_title() {
    let info_only = {
        let mut children = vec![info_with_crc(Some("Only A Title")), tracks_with_crc()];
        children.extend(two_clusters());
        mka(&children)
    };
    for (label, original) in [
        ("common", rich_common(false).bytes),
        ("standard", rich_standard(false).bytes),
        ("common, unknown size", rich_common(true).bytes),
        ("info title only", info_only),
    ] {
        let file = Temp::new("remove.mka", &original);
        TagEngine::remove_block(file.path(), TagBlockKind::Matroska)
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        assert_removed(&original, &file.bytes(), file.path(), label);
    }
}

/// Removing the block from a file that has none goes through and changes
/// nothing (decided during implementation).
#[test]
fn removing_the_block_from_a_file_without_one_changes_nothing() {
    let original = untagged_file();
    let file = Temp::new("remove-none.mka", &original);
    TagEngine::remove_block(file.path(), TagBlockKind::Matroska)
        .expect("the removal of no block goes through");
    assert!(file.bytes() == original, "the file changed");
}

#[test]
fn a_file_without_tags_is_written_after_a_removal() {
    let original = rich_standard(false).bytes;
    let file = Temp::new("remove-then-write.mka", &original);
    TagEngine::remove_block(file.path(), TagBlockKind::Matroska).unwrap();
    let tags = map(&[(TagField::Title, "T"), (TagField::Album, "B")]);
    write_and_read_back(file.path(), &tags, "after removal");
    assert_structure_kept(&original, &file.bytes(), "after removal");
}

// ---------------------------------------------------------------------------
// The block as a whole: write_block
// ---------------------------------------------------------------------------

#[test]
fn write_block_writes_the_fields_of_the_block() {
    let content = TagBlockContent {
        tags: map(&[
            (TagField::Title, "Block Title"),
            (TagField::Artist, "Block Artist"),
            (TagField::TrackNumber, "2"),
            (TagField::TrackTotal, "9"),
        ]),
        covers: Vec::new(),
    };
    let original = untagged_file();
    let file = Temp::new("write-block.mka", &original);
    TagEngine::write_block(file.path(), TagBlockKind::Matroska, None, &content).unwrap();
    assert_eq!(read(file.path()), content.tags);
    assert_eq!(
        TagEngine::read_block(file.path(), TagBlockKind::Matroska)
            .unwrap()
            .map(|block| block.tags),
        Some(content.tags.clone())
    );
    assert_structure_kept(&original, &file.bytes(), "write_block");
}

// ---------------------------------------------------------------------------
// Criterion 6: files the reader does not fully understand are not written
// ---------------------------------------------------------------------------

fn damaged_files() -> Vec<(&'static str, Vec<u8>)> {
    let head = || vec![info_with_crc(Some("Song Title")), tracks_with_crc()];
    let good_tags = || {
        master_with_crc(
            id::TAGS,
            &[tag(targets_empty(), &[simple("ARTIST", "Artist A")])],
        )
    };
    let mut out = Vec::new();

    // A SimpleTag whose TagString runs past its parent.
    let mut children = head();
    children.push(tags(&[tag(
        targets_empty(),
        &[master(
            id::SIMPLE_TAG,
            &[
                string(id::TAG_NAME, "ARTIST"),
                el_with_size(id::TAG_STRING, &size_vint_of_len(500, 2), b"short"),
            ],
        )],
    )]));
    children.extend(two_clusters());
    out.push(("a size past its parent", mka(&children)));

    // A TagString that states 2^56 - 2 bytes.
    let mut children = head();
    children.push(tags(&[tag(
        targets_empty(),
        &[master(
            id::SIMPLE_TAG,
            &[
                string(id::TAG_NAME, "ARTIST"),
                el_with_size(id::TAG_STRING, &size_vint_of_len(HUGE_SIZE, 8), b"x"),
            ],
        )],
    )]));
    children.extend(two_clusters());
    out.push(("a huge size", mka(&children)));

    // A file cut short in its last cluster: the segment and the cluster run
    // past the end of the file.
    let mut children = head();
    children.push(good_tags());
    children.extend(two_clusters());
    let whole = mka(&children);
    out.push(("cut short", whole[..whole.len() - 100].to_vec()));

    // A Tags element that runs past the end of the segment.
    let mut children = head();
    children.extend(two_clusters());
    let tags_body = tag(targets_empty(), &[simple("ARTIST", "Artist A")]);
    children.push(el_with_size(
        id::TAGS,
        &size_vint_of_len(tags_body.len() as u64 + 40, 8),
        &tags_body,
    ));
    out.push(("tags past the segment", mka(&children)));

    // An invalid ID (a first byte of zero) between Tracks and the clusters.
    let mut children = head();
    children.push(good_tags());
    children.push(vec![0x00, 0x81, 0x00]);
    children.extend(two_clusters());
    out.push(("an invalid ID", mka(&children)));

    // An invalid size (a first byte of zero) in the Tags.
    let mut children = head();
    let mut broken = good_tags();
    let at = id_bytes(id::TAGS).len();
    broken[at] = 0x00;
    children.push(broken);
    children.extend(two_clusters());
    out.push(("an invalid size", mka(&children)));

    // A Tags element inside a cluster, besides the real one.
    let mut children = head();
    children.push(good_tags());
    let mut block = vec![0x81, 0x00, 0x00, 0x80];
    block.extend(audio_bytes(3, 100));
    children.push(master(
        id::CLUSTER,
        &[
            uint(id::TIMESTAMP, 0),
            el(id::SIMPLE_BLOCK, &block),
            tags(&[tag(targets_empty(), &[simple("TITLE", "Hidden")])]),
        ],
    ));
    out.push(("tags inside a cluster", mka(&children)));

    // The same with no other Tags.
    let mut children = head();
    children.push(master(
        id::CLUSTER,
        &[
            uint(id::TIMESTAMP, 0),
            el(id::SIMPLE_BLOCK, &block),
            tags(&[tag(targets_empty(), &[simple("TITLE", "Hidden")])]),
        ],
    ));
    out.push(("only tags inside a cluster", mka(&children)));

    // Two Tags elements in one segment (decided during implementation).
    let mut children = head();
    children.push(good_tags());
    children.push(master_with_crc(
        id::TAGS,
        &[tag(targets_empty(), &[simple("ALBUM", "Album B")])],
    ));
    children.push(void_of_total_len(1024));
    children.extend(two_clusters());
    out.push(("two tags elements", mka(&children)));

    // Two Segments after one EBML header.
    let mut children = head();
    children.push(good_tags());
    children.extend(two_clusters());
    let mut two = mka(&children);
    two.extend(el8(id::SEGMENT, &children.concat()));
    out.push(("two segments", two));

    // Two whole files one after the other.
    let one = mka(&children);
    out.push(("two documents", [one.clone(), one].concat()));

    out
}

#[test]
fn a_file_the_reader_does_not_fully_understand_is_not_written() {
    let content = TagBlockContent {
        tags: map(&[(TagField::Title, "New")]),
        covers: Vec::new(),
    };
    for (label, original) in damaged_files() {
        let file = Temp::new("damaged.mka", &original);
        let tags = TagEngine::read(file.path())
            .map(|f| f.tags)
            .unwrap_or_default();
        let mut tags = tags;
        tags.insert(TagField::Title, "New".to_string());
        tags.insert(TagField::Comment, "c".repeat(2000));

        let written = write(file.path(), &tags);
        assert!(written.is_err(), "{label}: the write went through");
        assert!(
            !written.unwrap_err().to_string().trim().is_empty(),
            "{label}: no message"
        );
        assert!(
            file.bytes() == original,
            "{label}: the write changed the file"
        );

        let removed = TagEngine::remove_block(file.path(), TagBlockKind::Matroska);
        assert!(removed.is_err(), "{label}: the removal went through");
        assert!(
            file.bytes() == original,
            "{label}: the removal changed the file"
        );

        let block = TagEngine::write_block(file.path(), TagBlockKind::Matroska, None, &content);
        assert!(block.is_err(), "{label}: the block write went through");
        assert!(
            file.bytes() == original,
            "{label}: the block write changed the file"
        );
    }
}

/// "A failed or interrupted write leaves the file as it was": a file and a
/// folder that cannot be written to.
#[cfg(unix)]
#[test]
fn a_write_that_cannot_be_done_leaves_the_file_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("read-only");
    let original = rich_common(false).bytes;
    let path = dir.file("locked.mka", &original);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    // A user who can write anyway (root) cannot test this.
    let can_write = std::fs::OpenOptions::new().write(true).open(&path).is_ok();
    let result = if can_write {
        None
    } else {
        let mut tags = read(&path);
        tags.insert(TagField::Comment, "c".repeat(5000));
        Some(write(&path, &tags))
    };
    let after = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let Some(result) = result else {
        eprintln!("skipped: this user can write a read-only file");
        return;
    };
    assert!(result.is_err(), "the write went through");
    assert!(after == original, "the file changed");
}

// ---------------------------------------------------------------------------
// Criterion 5: undo, through the executor
// ---------------------------------------------------------------------------

fn field_plan(path: &Path, changes: Vec<FieldChange>) -> ChangePlan {
    ChangePlan {
        description: "edit".to_string(),
        changes: vec![FileChange {
            path: path.to_path_buf(),
            tag_changes: changes,
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    }
}

fn change(tags: &TagMap, field: TagField, new: Option<&str>) -> FieldChange {
    FieldChange {
        old: tags.get(&field).cloned(),
        field,
        new: new.map(str::to_string),
    }
}

#[test]
fn undo_of_a_field_write_gives_back_every_field() {
    for (label, rich) in [
        ("common", rich_common(false)),
        ("standard", rich_standard(false)),
        ("common, unknown size", rich_common(true)),
    ] {
        let dir = TempDir::new("undo-edit");
        let path = dir.file("track.mka", &rich.bytes);
        let before = read(&path);
        let plan = field_plan(
            &path,
            vec![
                change(
                    &before,
                    TagField::Title,
                    Some("A Brand New And Longer Title"),
                ),
                change(&before, TagField::Artist, Some("New Artist")),
                change(&before, TagField::Year, None),
                change(&before, TagField::Genre, Some("House")),
                change(&before, TagField::Comment, Some(&"w".repeat(6000))),
            ],
        );
        let mut journal = VecJournal::new();
        let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        let applied = read(&path);
        assert_eq!(
            applied.get(&TagField::Artist).map(String::as_str),
            Some("New Artist"),
            "{label}"
        );
        assert!(!applied.contains_key(&TagField::Year), "{label}");

        Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        assert_eq!(read(&path), before, "{label}: undone");
        let after = std::fs::read(&path).unwrap();
        assert_all_kept(&rich.bytes, &after, &rich.kept_simples, label);
        assert!(journal.batches().unwrap().is_empty());
    }
}

#[test]
fn undo_of_a_field_write_to_a_file_without_tags_gives_back_no_fields() {
    let dir = TempDir::new("undo-untagged");
    let original = untagged_file();
    let path = dir.file("track.mka", &original);
    let before = read(&path);
    let plan = field_plan(
        &path,
        vec![
            change(&before, TagField::Title, Some("Title")),
            change(&before, TagField::Artist, Some("Artist")),
        ],
    );
    let mut journal = VecJournal::new();
    let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0)).unwrap();
    Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0)).unwrap();
    assert_eq!(read(&path), before);
    assert_structure_kept(&original, &std::fs::read(&path).unwrap(), "untagged");
}

/// A removal as a journal without the block's bytes holds it: undo rebuilds
/// the block from its fields. The removal with the bytes is in
/// `mka_snapshot.rs`.
fn removal_plan(path: &Path) -> ChangePlan {
    let content = TagEngine::read_block(path, TagBlockKind::Matroska)
        .unwrap()
        .expect("the file has a block");
    let block = BlockChange::removal(TagBlockKind::Matroska, content);
    ChangePlan {
        description: "remove".to_string(),
        changes: vec![FileChange {
            path: path.to_path_buf(),
            block_changes: vec![block],
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    }
}

#[test]
fn undo_of_a_block_removal_without_its_bytes_gives_back_every_field() {
    {
        for (layout, rich) in [
            ("common", rich_common(false)),
            ("standard", rich_standard(false)),
        ] {
            let label = layout.to_string();
            let dir = TempDir::new("undo-remove");
            let path = dir.file("track.mka", &rich.bytes);
            let before = read(&path);
            let plan = removal_plan(&path);
            let mut journal = VecJournal::new();
            let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            let removed = std::fs::read(&path).unwrap();
            assert_removed(&rich.bytes, &removed, &path, &label);

            Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
                .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
            assert_eq!(read(&path), before, "{label}: undone");
            assert_structure_kept(&rich.bytes, &std::fs::read(&path).unwrap(), &label);
        }
    }
}

/// A batch over three files whose last one cannot be written: the first two
/// are put back (#441), the third is not touched.
#[test]
fn a_batch_that_fails_on_its_last_file_leaves_every_mka_as_it_was() {
    let dir = TempDir::new("batch-fails");
    let rich = rich_common(false);
    let a = dir.file("a.mka", &rich.bytes);
    let b = dir.file("b.mka", &rich_standard(false).bytes);
    let damaged = damaged_files()
        .into_iter()
        .find(|(label, _)| *label == "tags inside a cluster")
        .unwrap()
        .1;
    let c = dir.file("c.mka", &damaged);
    let before: Vec<(PathBuf, TagMap, Vec<u8>)> = [&a, &b, &c]
        .iter()
        .map(|p| ((*p).clone(), read(p), std::fs::read(p).unwrap()))
        .collect();
    let plan = ChangePlan {
        description: "edit".to_string(),
        changes: before
            .iter()
            .map(|(path, tags, _)| FileChange {
                path: path.clone(),
                tag_changes: vec![
                    change(tags, TagField::Artist, Some("Batch Artist")),
                    change(tags, TagField::Comment, Some(&"b".repeat(4000))),
                ],
                ..FileChange::default()
            })
            .collect(),
        ..ChangePlan::default()
    };
    let mut journal = VecJournal::new();
    let result = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0));
    assert!(result.is_err(), "the batch went through");
    for (path, tags, bytes) in &before {
        let label = path.display().to_string();
        assert_eq!(&read(path), tags, "{label}");
        assert_structure_kept(bytes, &std::fs::read(path).unwrap(), &label);
    }
    assert!(
        std::fs::read(&c).unwrap() == damaged,
        "the damaged file changed"
    );
    assert!(journal.batches().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Cases from the review of the implementation (#1024)
// ---------------------------------------------------------------------------

/// Review 1: the artist of a standard file is inherited from level 50. A new
/// album artist must not take the artist with it.
#[test]
fn a_new_album_artist_keeps_an_inherited_artist() {
    let original = standard_file(&[
        tag(
            targets_level(50),
            &[simple("TITLE", "Alb"), simple("ARTIST", "AA")],
        ),
        tag(targets_level(30), &[simple("TITLE", "T")]),
    ]);
    let file = Temp::new("inherited-artist.mka", &original);
    let written = edit(file.path(), |tags| {
        assert_eq!(tags.get(&TagField::Artist).map(String::as_str), Some("AA"));
        tags.insert(TagField::AlbumArtist, "Various Artists".to_string());
    });
    let back = read(file.path());
    assert_eq!(back, written);
    assert_eq!(back.get(&TagField::Artist).map(String::as_str), Some("AA"));
    assert_eq!(
        back.get(&TagField::AlbumArtist).map(String::as_str),
        Some("Various Artists")
    );
    assert_structure_kept(&original, &file.bytes(), "inherited artist");
}

/// Review 2: a disc total alone in a standard file without numbers, through
/// the executor, and its undo.
#[test]
fn a_disc_total_alone_in_a_standard_file_reads_back_and_undoes() {
    let dir = TempDir::new("disc-total");
    let original = standard_file(&[
        tag(targets_level(50), &[simple("TITLE", "Alb")]),
        tag(targets_level(30), &[simple("TITLE", "T")]),
    ]);
    let path = dir.file("track.mka", &original);
    let before = read(&path);
    let plan = field_plan(&path, vec![change(&before, TagField::DiscTotal, Some("2"))]);
    let mut journal = VecJournal::new();
    let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
        .unwrap_or_else(|error| panic!("{error}"));
    let applied = read(&path);
    assert_eq!(
        applied.get(&TagField::DiscTotal).map(String::as_str),
        Some("2")
    );
    assert!(!applied.contains_key(&TagField::TrackTotal), "{applied:?}");
    Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
        .unwrap_or_else(|error| panic!("undo: {error}"));
    let undone = read(&path);
    assert!(!undone.contains_key(&TagField::DiscTotal), "{undone:?}");
    assert!(!undone.contains_key(&TagField::TrackTotal), "{undone:?}");
    assert_eq!(undone, before);
}

/// Review 4: a file with its tags inside the segment, and a second whole
/// `Tags` element after the end of the `Segment` (of known size), which a
/// cut-off write can leave behind. Nothing points at the stray one and the
/// reader reads inside the segment only, so it is never read. A small write
/// goes through; once the tags outgrow their space, nothing but `Void`
/// follows the segment, the stray tags are gone, and "What stays" holds.
#[test]
fn tags_after_the_end_of_the_segment_are_never_read_and_go_on_a_write() {
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::TAGS,
            &[tag(
                targets_empty(),
                &[simple("ARTIST", "Artist A"), simple("ALBUM", "Album X")],
            )],
        ),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let mut original = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::TAGS, id::CUES],
        &CUE_TIMES,
    ));
    original.extend(master_with_crc(
        id::TAGS,
        &[tag(
            targets_empty(),
            &[simple("ARTIST", "Stray"), simple("ALBUM", "Stray Album")],
        )],
    ));
    let file = Temp::new("tags-after-segment.mka", &original);
    let tags = read(file.path());
    assert_eq!(
        tags.get(&TagField::Artist).map(String::as_str),
        Some("Artist A")
    );
    assert_eq!(
        tags.get(&TagField::Album).map(String::as_str),
        Some("Album X")
    );

    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Genre, "House".to_string());
    });
    assert_eq!(read(file.path()), written, "small write");
    assert_eq!(
        written.get(&TagField::Artist).map(String::as_str),
        Some("Artist A")
    );

    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Comment, "g".repeat(20_000));
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written, "grown");
    assert_eq!(
        written.get(&TagField::Artist).map(String::as_str),
        Some("Artist A")
    );
    // Only Void after the segment, and "What stays".
    assert_structure_kept_after_trailing(&original, &after, "grown");
    let (_, segment) = header_and_segment_then(&after, "grown", |id| id == id::VOID);
    let simples = simple_tag_bytes(&after, &segment);
    assert!(!simples.is_empty(), "no tags inside the segment");
    assert!(
        !simples.iter().any(|s| s.windows(5).any(|w| w == b"Stray")),
        "the stray tags came into the segment"
    );
}

/// Review 6: the statistics a muxer writes for the audio track are no fields
/// and cannot be written as custom fields.
#[test]
fn a_statistics_name_is_no_storable_custom_field() {
    let dir = TempDir::new("statistics");
    let rich = rich_standard(false);
    let path = dir.file("track.mka", &rich.bytes);
    let bitrate = TagEngine::read_with_props(&path)
        .unwrap()
        .props
        .bitrate_kbps;
    assert_eq!(bitrate, Some(1411), "the fixture states its bitrate");
    assert!(!is_storable_custom_name_at(&path, "BPS"));

    let before = read(&path);
    let plan = field_plan(&path, vec![change(&before, custom("BPS"), Some("320000"))]);
    let mut journal = VecJournal::new();
    let result = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0));
    assert!(result.is_err(), "the write of BPS went through");
    assert!(
        std::fs::read(&path).unwrap() == rich.bytes,
        "the file changed"
    );
    assert_eq!(
        TagEngine::read_with_props(&path)
            .unwrap()
            .props
            .bitrate_kbps,
        bitrate
    );
}

/// Review 7: the names of the common layout are custom fields in a standard
/// file (the table of #1023 does not read them there), and fields of their
/// own in a common one.
#[test]
fn common_layout_names_are_custom_fields_in_a_standard_file_only() {
    let names = ["ALBUM", "ALBUM_ARTIST", "DATE", "DISC"];
    let dir = TempDir::new("custom-names");
    let standard = dir.file(
        "standard.mka",
        &standard_file(&[tag(targets_level(30), &[simple("TITLE", "T")])]),
    );
    let common = dir.file(
        "common.mka",
        &common_file(Some("Song Title"), &[simple("ARTIST", "A")]),
    );
    for name in names {
        assert!(is_storable_custom_name_at(&standard, name), "{name}");
        assert!(!is_storable_custom_name_at(&common, name), "{name}");
    }
    let written = edit(&standard, |tags| {
        for name in names {
            tags.insert(custom(name), format!("value of {name}"));
        }
    });
    assert_eq!(read(&standard), written);
}

/// Review 8: a `SeekHead` with no room after it, and room before the
/// clusters: tags that grow stay before the clusters.
#[test]
fn tags_grow_into_a_void_before_the_clusters_behind_a_full_seek_head() {
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        master_with_crc(id::TAGS, &[tag(targets_empty(), &[simple("ARTIST", "A")])]),
        tracks_with_crc(),
        void_of_total_len(300),
    ];
    children.extend(two_clusters());
    let original = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS],
        &CUE_TIMES,
    ));
    let file = Temp::new("full-seek-head.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(
            TagField::Artist,
            "A Much Longer Artist Name Than Before".to_string(),
        );
    });
    let after = file.bytes();
    assert_eq!(read(file.path()), written);
    assert_structure_kept(&original, &after, "full seek head");
    let (_, segment) = header_and_segment(&after, "full seek head");
    let first_cluster = segment.all(id::CLUSTER)[0].start;
    assert!(
        segment.all(id::TAGS).iter().all(|t| t.end <= first_cluster),
        "the tags moved past the clusters"
    );
}

/// Review 10: clusters with more than 2,000,000 blocks, more elements than
/// the reader walks in one read. Each block is six bytes, so the file is
/// about 12 MB.
#[test]
fn a_file_with_more_than_two_million_blocks_is_written() {
    const BLOCKS: usize = 2_000_100;
    let block = el(id::SIMPLE_BLOCK, &[0x81, 0x00, 0x00, 0x80]);
    let mut body = uint(id::TIMESTAMP, 0);
    body.reserve(block.len() * BLOCKS);
    for _ in 0..BLOCKS {
        body.extend_from_slice(&block);
    }
    let big_cluster = el8(id::CLUSTER, &body);
    drop(body);
    let original = mka(&[
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(id::TAGS, &[tag(targets_empty(), &[simple("ARTIST", "A")])]),
        void_of_total_len(ROOM),
        big_cluster,
    ]);
    let file = Temp::new("many-blocks.mka", &original);
    let written = edit(file.path(), |tags| {
        tags.insert(TagField::Artist, "Artist B".to_string());
        tags.insert(TagField::Album, "Album".to_string());
    });
    assert_eq!(read(file.path()), written);
    let after = file.bytes();
    let shallow = |file: &[u8]| -> Vec<u8> {
        let top = parse_ebml_shallow(file).unwrap();
        assert_eq!(
            top.iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![id::EBML, id::SEGMENT]
        );
        assert_eq!(top[1].end, file.len());
        let clusters = top[1].all(id::CLUSTER);
        assert_eq!(clusters.len(), 1);
        clusters[0].bytes(file).to_vec()
    };
    assert!(shallow(&original) == shallow(&after), "the cluster changed");
}

/// A custom value longer than the 1 MiB the reader keeps (#1023): a write of
/// another field keeps it byte for byte. What the reader shows of it is not
/// under test here.
#[test]
fn a_value_longer_than_the_reader_keeps_stays_byte_for_byte() {
    let lyrics: String = (0..(1 << 20) + 10)
        .map(|i| (b'a' + (i % 26) as u8) as char)
        .collect();
    assert_eq!(lyrics.len(), 1_048_586);
    let long = simple("LYRICS", &lyrics);
    let original = common_file(Some("Song Title"), &[simple("ARTIST", "A"), long.clone()]);
    let file = Temp::new("long-lyrics.mka", &original);
    edit(file.path(), |tags| {
        tags.insert(TagField::Artist, "Artist B".to_string());
    });
    let after = file.bytes();
    assert_eq!(
        read(file.path()).get(&TagField::Artist).map(String::as_str),
        Some("Artist B")
    );
    let (_, segment) = header_and_segment(&after, "long lyrics");
    assert_in_order(&simple_tag_bytes(&after, &segment), &[long], "long lyrics");
    assert_structure_kept(&original, &after, "long lyrics");
}
