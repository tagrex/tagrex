//! Writing, replacing and removing the covers of MKA files, with undo
//! (#1025).
//!
//! Every file is built here from bytes by `mka_fixture`. The expected values
//! come from #1025 (the scope, "Names and reading", "Refused writes" and the
//! acceptance criteria), from "What stays" and the refusal rules of #1024,
//! from the no-room cases #1028 lists, from the cover reading of #1023, and
//! from RFC 9559 (the elements an `AttachedFile` must have, a `FileUID` that
//! is not 0). The structure of each written file is read back with the strict
//! reader of `mka_fixture`, not with the app's reader.

mod mka_fixture;

use std::path::{Path, PathBuf};

use mka_fixture::*;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{
    AudioFormat, CoverArt, CoverKind, TagEngine, TagField, TagIoError, TagMap, TrackFile,
};
use tagrex_core::plan::{ChangePlan, CoverChange, Executor, FileChange};

const PREFIX: &str = "mka-covers";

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

fn art(kind: CoverKind, mime: &str, data: Vec<u8>, description: &str) -> CoverArt {
    CoverArt {
        mime: mime.to_string(),
        data,
        kind,
        description: description.to_string(),
    }
}

fn jpeg_art(kind: CoverKind, seed: u8) -> CoverArt {
    art(
        kind,
        "image/jpeg",
        jpeg_of_len(seed, 200 + seed as usize),
        "",
    )
}

fn png_art(kind: CoverKind, seed: u8) -> CoverArt {
    art(kind, "image/png", png_of_len(seed, 300 + seed as usize), "")
}

fn covers(path: &Path) -> Vec<CoverArt> {
    TagEngine::read_covers(path)
        .unwrap_or_else(|error| panic!("the covers of {} do not read: {error}", path.display()))
}

fn put(path: &Path, set: &[CoverArt], label: &str) {
    TagEngine::write_covers(path, set)
        .unwrap_or_else(|error| panic!("{label}: the cover write failed: {error}"));
}

fn read(path: &Path) -> TagMap {
    TagEngine::read(path)
        .unwrap_or_else(|error| panic!("{} does not read: {error}", path.display()))
        .tags
}

fn write_tags(path: &Path, tags: &TagMap) -> Result<(), TagIoError> {
    TagEngine::write(&TrackFile {
        path: path.to_path_buf(),
        format: AudioFormat::Matroska,
        tags: tags.clone(),
    })
}

/// A short view of a set, for messages: kind, mime, size, description.
fn show(set: &[CoverArt]) -> Vec<(CoverKind, String, usize, String)> {
    set.iter()
        .map(|c| (c.kind, c.mime.clone(), c.data.len(), c.description.clone()))
        .collect()
}

fn assert_same_set(actual: &[CoverArt], wanted: &[CoverArt], label: &str) {
    assert!(
        actual == wanted,
        "{label}: the covers read back as {:?}, written as {:?}",
        show(actual),
        show(wanted)
    );
}

/// The attachments that are not covers, as bytes, in order.
fn other_attachments(file: &[u8]) -> Vec<Vec<u8>> {
    attachment_views(file)
        .into_iter()
        .filter(|view| !view.is_image())
        .map(|view| view.bytes)
        .collect()
}

/// What every cover write must leave: everything "What stays" in #1024 names
/// (`Tags` byte for byte included), the attachments that are not covers
/// byte for byte in their order, no empty `Attachments`, and an
/// `AttachedFile` with exactly one of each element RFC 9559 requires and a
/// `FileUID` that is not 0 and that no other attachment has.
fn assert_cover_write_kept(before: &[u8], after: &[u8], label: &str) {
    assert_structure_kept_but_attachments(before, after, label);
    assert!(
        other_attachments(before) == other_attachments(after),
        "{label}: an attachment that is not a cover changed, went or moved"
    );
    let (_, empty) = attachments_elements(after);
    assert_eq!(empty, 0, "{label}: an Attachments element with no file");
    let views = attachment_views(after);
    let mut uids = Vec::new();
    for view in &views {
        assert_eq!(
            view.counts,
            [1, 1, 1, 1],
            "{label}: {:?} does not have one FileName, FileMediaType, FileData and FileUID",
            view.name
        );
        assert!(view.descriptions <= 1, "{label}: two FileDescriptions");
        let uid = view.uid.unwrap();
        assert_ne!(uid, 0, "{label}: {:?} has the FileUID 0", view.name);
        assert!(
            !uids.contains(&uid),
            "{label}: two attachments with the FileUID {uid:#x}"
        );
        uids.push(uid);
    }
}

/// The image attachment that holds `data`.
fn image_with(file: &[u8], data: &[u8], label: &str) -> AttachmentView {
    let found: Vec<AttachmentView> = attachment_views(file)
        .into_iter()
        .filter(|view| view.data.as_deref() == Some(data))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "{label}: {} attachments hold the image of {} bytes",
        found.len(),
        data.len()
    );
    found.into_iter().next().unwrap()
}

/// The name #1025 gives a written cover of `kind`, without a number.
fn type_name(kind: CoverKind) -> &'static str {
    match kind {
        CoverKind::Front => "cover",
        CoverKind::Back => "back",
        CoverKind::Media => "media",
        CoverKind::Leaflet => "leaflet",
        CoverKind::Artist => "artist",
        CoverKind::Logo => "logo",
        CoverKind::Icon => "icon",
        CoverKind::Other => "other",
    }
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        other => panic!("no extension for {other}"),
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// The tags of the small fixtures, with a `CRC-32`.
fn small_tags() -> Vec<u8> {
    master_with_crc(
        id::TAGS,
        &[tag(
            targets_empty(),
            &[simple("ARTIST", "Artist A"), simple("ALBUM", "Album X")],
        )],
    )
}

/// A file with no attachments and a `SeekHead` with a `Void` after it, as
/// the common encoder reserves: a new `Attachments` gets an entry there.
fn bare_file(unknown_size: bool) -> Vec<u8> {
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        small_tags(),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let children = segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::TAGS, id::CUES],
        &CUE_TIMES,
    );
    if unknown_size {
        mka_unknown_segment_size(&children)
    } else {
        mka(&children)
    }
}

const FONT_UID: u64 = 0xA77A_C000_0000_0010;
const OLD_BACK_UID: u64 = 0xA77A_C000_0000_0011;
const GIF_UID: u64 = 0xA77A_C000_0000_0012;
const PDF_UID: u64 = 0xA77A_C000_0000_0013;

/// Attachments of every kind: a font, a cover, a text file, a back cover, an
/// animated GIF (an image, but not a cover) and a PDF booklet, behind a
/// `SeekHead` with a `Void` after it.
fn mixed_file() -> Vec<u8> {
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[
                attached_file(
                    "font.ttf",
                    "application/x-truetype-font",
                    FONT_UID,
                    b"FONTDATA",
                ),
                attached_file("cover.jpg", "image/jpeg", COVER_UID, &jpeg_bytes(5)),
                attached_file("notes.txt", "text/plain", NOTES_UID, b"liner notes"),
                attached_file("back.png", "image/png", OLD_BACK_UID, &png_bytes(6)),
                attached_file("anim.gif", "image/gif", GIF_UID, b"GIF89a-not-a-cover"),
                attached_file_described(
                    "booklet.pdf",
                    "application/pdf",
                    PDF_UID,
                    b"%PDF-1.4 booklet",
                    "The booklet",
                ),
            ],
        ),
        small_tags(),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::ATTACHMENTS, id::TAGS, id::CUES],
        &CUE_TIMES,
    ))
}

/// The files every write case runs over.
fn layouts() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("no attachments", bare_file(false)),
        ("no attachments, unknown size", bare_file(true)),
        ("common", rich_common(false).bytes),
        ("standard", rich_standard(false).bytes),
        ("common, unknown size", rich_common(true).bytes),
        ("standard, unknown size", rich_standard(true).bytes),
        ("mixed attachments", mixed_file()),
    ]
}

// ---------------------------------------------------------------------------
// Criterion 1 and "Names and reading": what a written cover is
// ---------------------------------------------------------------------------

/// Criterion 1: a front cover reads back the same, JPEG and PNG, and is an
/// attachment named `cover.jpg` or `cover.png` with the media type of the
/// image (what `ffprobe` shows as its type).
#[test]
fn a_front_cover_reads_back_the_same_in_every_layout() {
    for (layout, original) in layouts() {
        for front in [
            jpeg_art(CoverKind::Front, 40),
            png_art(CoverKind::Front, 41),
        ] {
            let label = format!("{layout}, {}", front.mime);
            let file = Temp::new("front.mka", &original);
            put(file.path(), std::slice::from_ref(&front), &label);
            let after = file.bytes();
            assert_same_set(&covers(file.path()), std::slice::from_ref(&front), &label);
            assert_eq!(
                TagEngine::read_cover(file.path()).unwrap(),
                Some(front.clone()),
                "{label}"
            );
            let view = image_with(&after, &front.data, &label);
            assert_eq!(
                view.name.as_deref(),
                Some(format!("cover.{}", extension(&front.mime)).as_str()),
                "{label}"
            );
            assert_eq!(view.media_type.as_deref(), Some(front.mime.as_str()));
            assert_cover_write_kept(&original, &after, &label);
        }
    }
}

/// "Names and reading": each picture type gets its name and the extension of
/// its image type, and the whole set reads back the same, in its order.
#[test]
fn every_picture_type_is_named_by_its_type_and_reads_back() {
    let kinds = [
        CoverKind::Front,
        CoverKind::Back,
        CoverKind::Media,
        CoverKind::Leaflet,
        CoverKind::Artist,
        CoverKind::Logo,
        CoverKind::Icon,
        CoverKind::Other,
    ];
    let set: Vec<CoverArt> = kinds
        .iter()
        .enumerate()
        .map(|(n, kind)| {
            if n % 2 == 0 {
                jpeg_art(*kind, n as u8 + 10)
            } else {
                png_art(*kind, n as u8 + 10)
            }
        })
        .collect();
    for (layout, original) in layouts() {
        let file = Temp::new("types.mka", &original);
        put(file.path(), &set, layout);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, layout);
        for cover in &set {
            let view = image_with(&after, &cover.data, layout);
            let wanted = format!("{}.{}", type_name(cover.kind), extension(&cover.mime));
            assert_eq!(
                view.name.as_deref(),
                Some(wanted.as_str()),
                "{layout}: the {:?} picture",
                cover.kind
            );
            assert_eq!(
                view.media_type.as_deref(),
                Some(cover.mime.as_str()),
                "{layout}: the {:?} picture",
                cover.kind
            );
        }
        assert_cover_write_kept(&original, &after, layout);
    }
}

/// "A second picture of the same type gets a number: `back-2.jpg`." The
/// number goes with the picture type, whatever the image type.
#[test]
fn a_second_picture_of_one_type_gets_a_number() {
    let set = vec![
        jpeg_art(CoverKind::Front, 1),
        jpeg_art(CoverKind::Back, 2),
        png_art(CoverKind::Back, 3),
        png_art(CoverKind::Other, 4),
        jpeg_art(CoverKind::Other, 5),
    ];
    let wanted = [
        "cover.jpg",
        "back.jpg",
        "back-2.png",
        "other.png",
        "other-2.jpg",
    ];
    for (layout, original) in layouts() {
        let file = Temp::new("numbered.mka", &original);
        put(file.path(), &set, layout);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, layout);
        for (cover, name) in set.iter().zip(wanted) {
            assert_eq!(
                image_with(&after, &cover.data, layout).name.as_deref(),
                Some(name),
                "{layout}"
            );
        }
        let names: Vec<Option<String>> = attachment_views(&after)
            .into_iter()
            .map(|view| view.name)
            .collect();
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{layout}: two names alike");
        assert_cover_write_kept(&original, &after, layout);
    }
}

/// "A cover's description is written as `FileDescription`, and an empty one
/// is left out." Non-ASCII text is UTF-8 (RFC 9559: `FileDescription` is a
/// UTF-8 string).
#[test]
fn a_description_is_a_file_description_and_an_empty_one_is_left_out() {
    let set = vec![
        art(
            CoverKind::Front,
            "image/jpeg",
            jpeg_of_len(7, 500),
            "Front of the sleeve, Обложка, 封面",
        ),
        art(CoverKind::Back, "image/png", png_of_len(8, 400), ""),
        art(
            CoverKind::Media,
            "image/png",
            png_of_len(9, 400),
            &"d".repeat(300),
        ),
    ];
    for (layout, original) in layouts() {
        let file = Temp::new("described.mka", &original);
        put(file.path(), &set, layout);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, layout);
        for cover in &set {
            let view = image_with(&after, &cover.data, layout);
            if cover.description.is_empty() {
                assert_eq!(
                    view.descriptions, 0,
                    "{layout}: an empty description is written"
                );
            } else {
                assert_eq!(view.descriptions, 1, "{layout}");
                assert_eq!(
                    view.description.as_deref(),
                    Some(cover.description.as_str()),
                    "{layout}"
                );
            }
        }
        assert_cover_write_kept(&original, &after, layout);
    }
}

/// "Each new `AttachedFile` gets a random `FileUID` that no other attachment
/// in the file has." The same set written into two copies of one file gets
/// other UIDs in each: a counter or a hash of the image would give the same.
#[test]
fn new_attachments_get_random_uids_no_other_attachment_has() {
    let set = vec![
        jpeg_art(CoverKind::Front, 21),
        png_art(CoverKind::Back, 22),
        png_art(CoverKind::Media, 23),
    ];
    let mut uids_per_copy: Vec<Vec<u64>> = Vec::new();
    for copy in 0..2 {
        let original = mixed_file();
        let file = Temp::new("uids.mka", &original);
        put(file.path(), &set, "uids");
        let after = file.bytes();
        let existing = [
            FONT_UID,
            NOTES_UID,
            GIF_UID,
            PDF_UID,
            COVER_UID,
            OLD_BACK_UID,
        ];
        let uids: Vec<u64> = set
            .iter()
            .map(|cover| image_with(&after, &cover.data, "uids").uid.unwrap())
            .collect();
        for uid in &uids {
            assert!(
                !existing.contains(uid),
                "copy {copy}: a new attachment has the old FileUID {uid:#x}"
            );
        }
        assert_cover_write_kept(&original, &after, "uids");
        uids_per_copy.push(uids);
    }
    for uid in &uids_per_copy[0] {
        assert!(
            !uids_per_copy[1].contains(uid),
            "both copies got the FileUID {uid:#x}: the UIDs are not random"
        );
    }
}

// ---------------------------------------------------------------------------
// Criteria 2 and 3: replace and remove
// ---------------------------------------------------------------------------

/// Criterion 2: only the image attachments TagRex reads as covers are
/// replaced. The font, the text file, the GIF and the PDF stay byte for
/// byte, in their order.
#[test]
fn replacing_covers_keeps_the_other_attachments_byte_for_byte() {
    let original = mixed_file();
    let old = {
        let file = Temp::new("mixed-read.mka", &original);
        covers(file.path())
    };
    assert_eq!(old.len(), 2, "the fixture has two covers: {:?}", show(&old));
    for (label, set) in [
        (
            "two new",
            vec![
                png_art(CoverKind::Front, 31),
                jpeg_art(CoverKind::Media, 32),
            ],
        ),
        ("one new", vec![jpeg_art(CoverKind::Back, 33)]),
        (
            "bigger",
            vec![art(
                CoverKind::Front,
                "image/jpeg",
                jpeg_of_len(34, 50_000),
                "",
            )],
        ),
    ] {
        let file = Temp::new("replace.mka", &original);
        put(file.path(), &set, label);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, label);
        for cover in &old {
            assert!(
                attachment_views(&after)
                    .iter()
                    .all(|view| view.data.as_deref() != Some(&cover.data[..])),
                "{label}: the old {:?} cover stayed",
                cover.kind
            );
        }
        assert_cover_write_kept(&original, &after, label);
    }
}

/// An attachment of media type `image/jpg` reads as a cover (#1023), so a
/// new set replaces it too: else it would read back beside the new set.
#[test]
fn an_image_jpg_attachment_is_a_cover_and_is_replaced_too() {
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[
                attached_file(
                    "font.ttf",
                    "application/x-truetype-font",
                    FONT_UID,
                    b"FONTDATA",
                ),
                attached_file("cover.jpg", "image/jpg", COVER_UID, &jpeg_bytes(3)),
            ],
        ),
        void_of_total_len(2048),
    ];
    children.extend(two_clusters());
    let original = mka(&children);
    let file = Temp::new("image-jpg.mka", &original);
    assert_eq!(covers(file.path()).len(), 1, "the fixture has one cover");
    let set = vec![png_art(CoverKind::Front, 4)];
    put(file.path(), &set, "image/jpg");
    let after = file.bytes();
    assert_same_set(&covers(file.path()), &set, "image/jpg");
    assert_cover_write_kept(&original, &after, "image/jpg");
}

/// A cover whose mime is `image/jpg` is written, not refused: the mime is
/// normalised to `image/jpeg` (decided by the coordinator for #1025: the
/// mime decides, the bytes are not checked). It reads back as `image/jpeg`,
/// with the rest of it as written, and the file says `image/jpeg`.
#[test]
fn an_image_jpg_cover_is_written_as_image_jpeg() {
    let set = vec![
        art(CoverKind::Front, "image/jpg", jpeg_of_len(1, 400), "Front"),
        art(CoverKind::Back, "image/jpg", jpeg_of_len(2, 300), ""),
        png_art(CoverKind::Media, 3),
    ];
    let wanted: Vec<CoverArt> = set
        .iter()
        .map(|cover| CoverArt {
            mime: if cover.mime == "image/jpg" {
                "image/jpeg".to_string()
            } else {
                cover.mime.clone()
            },
            ..cover.clone()
        })
        .collect();
    for (layout, original) in layouts() {
        let file = Temp::new("write-image-jpg.mka", &original);
        put(file.path(), &set, layout);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &wanted, layout);
        for cover in &wanted {
            let view = image_with(&after, &cover.data, layout);
            assert_eq!(
                view.media_type.as_deref(),
                Some(cover.mime.as_str()),
                "{layout}: the {:?} picture",
                cover.kind
            );
            let name = format!("{}.{}", type_name(cover.kind), extension(&cover.mime));
            assert_eq!(view.name.as_deref(), Some(name.as_str()), "{layout}");
        }
        assert_cover_write_kept(&original, &after, layout);
    }
}

/// Criterion 3: removing all covers removes those image attachments; the
/// others stay, in the `Attachments` element they are in.
#[test]
fn removing_all_covers_keeps_the_other_attachments() {
    for (layout, original) in [
        ("common", rich_common(false).bytes),
        ("standard, unknown size", rich_standard(true).bytes),
        ("mixed attachments", mixed_file()),
    ] {
        let file = Temp::new("remove.mka", &original);
        put(file.path(), &[], layout);
        let after = file.bytes();
        assert!(covers(file.path()).is_empty(), "{layout}");
        assert_eq!(TagEngine::read_cover(file.path()).unwrap(), None);
        assert!(
            attachment_views(&after).iter().all(|view| !view.is_image()),
            "{layout}: an image attachment stayed"
        );
        assert_eq!(attachments_elements(&after), (1, 0), "{layout}");
        assert_cover_write_kept(&original, &after, layout);
    }
}

/// Criterion 3: an `Attachments` element left with no `AttachedFile` is
/// removed, and no `SeekHead` entry points at it any more.
#[test]
fn removing_all_covers_removes_an_attachments_element_left_empty() {
    let only_covers = || {
        master_with_crc(
            id::ATTACHMENTS,
            &[
                attached_file("cover.jpg", "image/jpeg", COVER_UID, &jpeg_bytes(1)),
                attached_file("back.png", "image/png", OLD_BACK_UID, &png_bytes(2)),
            ],
        )
    };
    let with_seek_head = |unknown: bool| {
        let mut children = vec![
            void_of_total_len(96),
            info_with_crc(Some("Song Title")),
            tracks_with_crc(),
            only_covers(),
            small_tags(),
        ];
        children.extend(two_clusters());
        children.push(cues_of_two());
        let children = segment_children(
            &children,
            &[id::INFO, id::TRACKS, id::ATTACHMENTS, id::TAGS, id::CUES],
            &CUE_TIMES,
        );
        if unknown {
            mka_unknown_segment_size(&children)
        } else {
            mka(&children)
        }
    };
    let at_the_end = {
        let mut children = vec![
            void_of_total_len(96),
            info_with_crc(None),
            tracks_with_crc(),
            small_tags(),
        ];
        children.extend(two_clusters());
        children.push(cues_of_two());
        children.push(only_covers());
        mka(&segment_children(
            &children,
            &[id::INFO, id::TRACKS, id::TAGS, id::CUES, id::ATTACHMENTS],
            &CUE_TIMES,
        ))
    };
    let no_seek_head = {
        let mut children = vec![
            info_with_crc(Some("Song Title")),
            tracks_with_crc(),
            only_covers(),
            small_tags(),
            void_of_total_len(1024),
        ];
        children.extend(two_clusters());
        mka(&children)
    };
    for (label, original) in [
        ("seek head", with_seek_head(false)),
        ("seek head, unknown size", with_seek_head(true)),
        ("at the end", at_the_end),
        ("no seek head", no_seek_head),
    ] {
        let file = Temp::new("remove-all.mka", &original);
        assert_eq!(covers(file.path()).len(), 2, "{label}: the fixture");
        let tags = read(file.path());
        put(file.path(), &[], label);
        let after = file.bytes();
        assert!(covers(file.path()).is_empty(), "{label}");
        assert_eq!(
            attachments_elements(&after),
            (0, 0),
            "{label}: the Attachments element stayed"
        );
        // The SeekHead entries are checked here too: one for the removed
        // Attachments would point at an element that is not there.
        assert_cover_write_kept(&original, &after, label);
        assert_eq!(read(file.path()), tags, "{label}: the tags");
    }
}

// ---------------------------------------------------------------------------
// Criterion 5: "What stays" of #1024 for covers
// ---------------------------------------------------------------------------

/// Criterion 5 over every layout: a cover set that fits, one that grows the
/// attachments, and none. `Tags` (with the `Tag` limited to the old cover's
/// UID), `Info`, `Tracks`, `Chapters`, `Cues` and the clusters stay, every
/// `CRC-32` is right, the `SeekHead` points right and the segment size fits.
#[test]
fn a_cover_write_keeps_everything_else() {
    let sets: Vec<(&str, Vec<CoverArt>)> = vec![
        ("a small front", vec![jpeg_art(CoverKind::Front, 50)]),
        (
            "a big front and back",
            vec![
                art(CoverKind::Front, "image/jpeg", jpeg_of_len(51, 40_000), ""),
                art(CoverKind::Back, "image/png", png_of_len(52, 30_000), ""),
            ],
        ),
        ("none", Vec::new()),
    ];
    for (layout, original) in layouts() {
        for (what, set) in &sets {
            let label = format!("{layout}, {what}");
            let file = Temp::new("kept.mka", &original);
            put(file.path(), set, &label);
            let after = file.bytes();
            assert_same_set(&covers(file.path()), set, &label);
            assert_cover_write_kept(&original, &after, &label);
        }
    }
}

/// The places the attachments can grow into without moving a cluster
/// (#1024; the audio moves only when there is no room, #1028): the end of the
/// segment behind a `SeekHead` with room, the end where they are already, a
/// big `Void` before the first cluster.
#[test]
fn covers_that_grow_past_their_space_keep_everything_else() {
    let head = || vec![info_with_crc(Some("Song Title")), tracks_with_crc()];
    let old_attachments = || {
        master_with_crc(
            id::ATTACHMENTS,
            &[
                attached_file("cover.jpg", "image/jpeg", COVER_UID, &jpeg_bytes(1)),
                attached_file("notes.txt", "text/plain", NOTES_UID, b"liner notes"),
            ],
        )
    };
    let targets = [id::INFO, id::TRACKS, id::ATTACHMENTS, id::TAGS, id::CUES];
    let before_clusters = |room_after_seek_head: usize| {
        let mut children = vec![void_of_total_len(room_after_seek_head)];
        children.extend(head());
        children.push(old_attachments());
        children.push(small_tags());
        children.extend(two_clusters());
        children.push(cues_of_two());
        segment_children(&children, &targets, &CUE_TIMES)
    };
    let at_the_end = |seek_head: bool| {
        let mut children = Vec::new();
        if seek_head {
            children.push(void_of_total_len(96));
        }
        children.extend(head());
        children.push(small_tags());
        children.extend(two_clusters());
        children.push(cues_of_two());
        children.push(old_attachments());
        segment_children(
            &children,
            if seek_head { &targets[..] } else { &[] },
            &CUE_TIMES,
        )
    };
    let big_void_no_seek_head = {
        let mut children = head();
        children.push(old_attachments());
        children.push(small_tags());
        children.push(void_of_total_len(400_000));
        children.extend(two_clusters());
        children
    };
    let new_into_big_void = {
        let mut children = head();
        children.push(small_tags());
        children.push(void_of_total_len(400_000));
        children.extend(two_clusters());
        children
    };
    let cases = [
        (
            "before the clusters, seek head with room",
            mka(&before_clusters(96)),
        ),
        (
            "before the clusters, seek head with room, unknown size",
            mka_unknown_segment_size(&before_clusters(96)),
        ),
        ("at the end, seek head", mka(&at_the_end(true))),
        ("at the end, no seek head", mka(&at_the_end(false))),
        (
            "before a big void, no seek head",
            mka(&big_void_no_seek_head),
        ),
        (
            "new, into a big void, no seek head",
            mka(&new_into_big_void),
        ),
        ("new, seek head with room", bare_file(false)),
    ];
    let big = vec![
        art(CoverKind::Front, "image/jpeg", jpeg_of_len(60, 200_000), ""),
        art(CoverKind::Back, "image/png", png_of_len(61, 50_000), "Back"),
    ];
    let small = vec![png_art(CoverKind::Back, 62)];
    for (label, original) in cases {
        let file = Temp::new("grow.mka", &original);
        put(file.path(), &big, label);
        assert_same_set(&covers(file.path()), &big, label);
        assert_cover_write_kept(&original, &file.bytes(), label);
        // And back down again.
        put(file.path(), &small, label);
        assert_same_set(&covers(file.path()), &small, &format!("{label}, shrunk"));
        assert_cover_write_kept(&original, &file.bytes(), &format!("{label}, shrunk"));
    }
}

/// Criterion 5 after several writes in a row: add, grow, retype, reorder,
/// remove, add again.
#[test]
fn several_cover_writes_in_a_row_keep_everything_else() {
    let front = jpeg_art(CoverKind::Front, 70);
    let back = png_art(CoverKind::Back, 71);
    let big_front = art(CoverKind::Front, "image/jpeg", jpeg_of_len(72, 60_000), "");
    let media = art(
        CoverKind::Media,
        "image/png",
        png_of_len(73, 900),
        "The disc",
    );
    let steps: Vec<Vec<CoverArt>> = vec![
        vec![front.clone()],
        vec![front.clone(), back.clone()],
        vec![big_front.clone(), back.clone()],
        vec![back.clone(), big_front.clone(), media.clone()],
        vec![media.clone(), back.clone()],
        vec![
            CoverArt {
                kind: CoverKind::Other,
                ..media.clone()
            },
            back.clone(),
        ],
        Vec::new(),
        vec![front.clone()],
    ];
    for (layout, original) in layouts() {
        let file = Temp::new("in-a-row.mka", &original);
        let tags = read(file.path());
        for (n, set) in steps.iter().enumerate() {
            let label = format!("{layout}, write {n}");
            put(file.path(), set, &label);
            let after = file.bytes();
            assert_same_set(&covers(file.path()), set, &label);
            assert_cover_write_kept(&original, &after, &label);
            assert_eq!(read(file.path()), tags, "{label}: the tags");
        }
    }
}

// ---------------------------------------------------------------------------
// Criterion 6 and the reading rule
// ---------------------------------------------------------------------------

/// Criterion 6: a set without a front cover reads back the same; no image
/// becomes the front.
#[test]
fn a_set_without_a_front_cover_reads_back_the_same() {
    let sets: Vec<Vec<CoverArt>> = vec![
        vec![jpeg_art(CoverKind::Back, 80)],
        vec![png_art(CoverKind::Other, 81)],
        vec![png_art(CoverKind::Media, 82), jpeg_art(CoverKind::Back, 83)],
        vec![
            jpeg_art(CoverKind::Leaflet, 84),
            png_art(CoverKind::Artist, 85),
            jpeg_art(CoverKind::Logo, 86),
            png_art(CoverKind::Icon, 87),
            jpeg_art(CoverKind::Other, 88),
        ],
    ];
    for (layout, original) in layouts() {
        for set in &sets {
            let label = format!("{layout}, {:?}", show(set));
            let file = Temp::new("no-front.mka", &original);
            put(file.path(), set, &label);
            let read_back = covers(file.path());
            assert_same_set(&read_back, set, &label);
            assert!(
                read_back.iter().all(|c| c.kind != CoverKind::Front),
                "{label}: an image became the front cover"
            );
            assert_cover_write_kept(&original, &file.bytes(), &label);
        }
    }
}

fn read_kinds(files: &[(&str, &str, Vec<u8>)]) -> Vec<(Vec<u8>, CoverKind)> {
    let attached: Vec<Vec<u8>> = files
        .iter()
        .enumerate()
        .map(|(n, (name, media, data))| attached_file(name, media, n as u64 + 1, data))
        .collect();
    let mut children = standard_head(Some("T"), Some(1000.0));
    children.push(attachments(&attached));
    children.push(cluster(1, 64));
    let file = Temp::new("read-rule.mka", &mka(&children));
    covers(file.path())
        .into_iter()
        .map(|cover| (cover.data, cover.kind))
        .collect()
}

fn front_of(files: &[(&str, &str, Vec<u8>)]) -> Option<String> {
    let kinds = read_kinds(files);
    assert_eq!(kinds.len(), files.len(), "every image reads as a cover");
    let fronts: Vec<String> = files
        .iter()
        .filter(|(_, _, data)| {
            kinds
                .iter()
                .any(|(read, kind)| read == data && *kind == CoverKind::Front)
        })
        .map(|(name, _, _)| name.to_string())
        .collect();
    assert!(fronts.len() <= 1, "two front covers: {fronts:?}");
    fronts.into_iter().next()
}

/// "Names and reading": the front cover is the image whose name starts with
/// `cover`, else the first image whose name says no picture type. A file
/// whose images all say a type has no front cover.
#[test]
fn the_front_cover_is_named_cover_else_the_first_image_whose_name_says_no_type() {
    let jpeg = |seed: u8| ("image/jpeg", jpeg_of_len(seed, 100));
    let png = |seed: u8| ("image/png", png_of_len(seed, 100));
    let files = |list: &[(&'static str, (&'static str, Vec<u8>))]| {
        list.iter()
            .map(|(name, (media, data))| (*name, *media, data.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        front_of(&files(&[
            ("back.jpg", jpeg(1)),
            ("scan.png", png(2)),
            ("folder.jpg", jpeg(3)),
        ])),
        Some("scan.png".to_string()),
        "the first image whose name says no type"
    );
    assert_eq!(
        front_of(&files(&[("folder.jpg", jpeg(4)), ("cover.png", png(5))])),
        Some("cover.png".to_string()),
        "a name that starts with cover comes first"
    );
    assert_eq!(
        front_of(&files(&[("front.jpg", jpeg(6))])),
        Some("front.jpg".to_string()),
        "one image whose name says no type"
    );
    for prefix in [
        "back", "disc", "cd", "media", "leaflet", "booklet", "artist", "logo", "icon", "other",
    ] {
        let one = format!("{prefix}.jpg");
        let numbered = format!("{prefix}2.png");
        let list = vec![
            (one.as_str(), "image/jpeg", jpeg_of_len(7, 100)),
            (numbered.as_str(), "image/png", png_of_len(8, 100)),
        ];
        assert_eq!(front_of(&list), None, "{prefix}: names that say a type");
    }
    // A written set of the types the names say reads back with those types.
    let kinds = read_kinds(&[
        ("back.jpg", "image/jpeg", jpeg_of_len(9, 100)),
        ("media.png", "image/png", png_of_len(10, 100)),
        ("leaflet.jpg", "image/jpeg", jpeg_of_len(11, 100)),
        ("artist.png", "image/png", png_of_len(12, 100)),
        ("logo.jpg", "image/jpeg", jpeg_of_len(13, 100)),
        ("icon.png", "image/png", png_of_len(14, 100)),
        ("other.jpg", "image/jpeg", jpeg_of_len(15, 100)),
        ("back-2.png", "image/png", png_of_len(16, 100)),
    ]);
    let wanted = [
        CoverKind::Back,
        CoverKind::Media,
        CoverKind::Leaflet,
        CoverKind::Artist,
        CoverKind::Logo,
        CoverKind::Icon,
        CoverKind::Other,
        CoverKind::Back,
    ];
    assert_eq!(
        kinds.iter().map(|(_, kind)| *kind).collect::<Vec<_>>(),
        wanted
    );
}

// ---------------------------------------------------------------------------
// Refused writes
// ---------------------------------------------------------------------------

/// A refused cover write fails with a message and leaves the file byte for
/// byte as it was.
fn assert_refused(label: &str, original: &[u8], set: &[CoverArt]) {
    let file = Temp::new("refused.mka", original);
    let result = TagEngine::write_covers(file.path(), set);
    let after = file.bytes();
    let error = match result {
        Ok(()) => panic!("{label}: the write went through"),
        Err(error) => error.to_string(),
    };
    assert!(!error.trim().is_empty(), "{label}: no message");
    assert!(after == original, "{label}: the file changed");
}

/// "A cover write that would not read back as entered is refused": two front
/// covers, an image that is not JPEG or PNG, an image with no bytes (which
/// the reader does not take as a cover).
#[test]
fn a_cover_set_that_would_not_read_back_is_refused() {
    let cases: Vec<(&str, Vec<CoverArt>)> = vec![
        (
            "two front covers",
            vec![jpeg_art(CoverKind::Front, 1), png_art(CoverKind::Front, 2)],
        ),
        (
            "two front covers among others",
            vec![
                png_art(CoverKind::Back, 3),
                jpeg_art(CoverKind::Front, 4),
                jpeg_art(CoverKind::Front, 5),
            ],
        ),
        (
            "a GIF",
            vec![art(
                CoverKind::Front,
                "image/gif",
                b"GIF89a\x01\x00\x01\x00".to_vec(),
                "",
            )],
        ),
        (
            "a WebP beside a JPEG",
            vec![
                jpeg_art(CoverKind::Front, 6),
                art(
                    CoverKind::Back,
                    "image/webp",
                    b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec(),
                    "",
                ),
            ],
        ),
        (
            "an image of no bytes",
            vec![art(CoverKind::Front, "image/jpeg", Vec::new(), "")],
        ),
    ];
    for (layout, original) in [
        ("common", rich_common(false).bytes),
        ("no attachments", bare_file(false)),
    ] {
        for (what, set) in &cases {
            assert_refused(&format!("{layout}, {what}"), &original, set);
        }
    }
}

/// "An image larger than the reader takes" is refused. The reader takes an
/// image of at most 64 MiB (`MAX_COVER` of the #1023 reader).
#[test]
fn an_image_larger_than_the_reader_takes_is_refused() {
    let huge = art(
        CoverKind::Front,
        "image/jpeg",
        jpeg_of_len(1, (64 << 20) + 1),
        "",
    );
    assert_refused(
        "a huge front",
        &bare_file(false),
        std::slice::from_ref(&huge),
    );
    let mut beside = vec![jpeg_art(CoverKind::Back, 2)];
    beside.push(CoverArt {
        kind: CoverKind::Other,
        ..huge
    });
    assert_refused(
        "a huge other beside a back",
        &rich_common(false).bytes,
        &beside,
    );
}

/// "A file with more than one `Attachments` element is not written",
/// neither a new set nor a removal.
#[test]
fn a_file_with_two_attachments_elements_is_not_written() {
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[attached_file(
                "cover.jpg",
                "image/jpeg",
                COVER_UID,
                &jpeg_bytes(1),
            )],
        ),
        master_with_crc(
            id::ATTACHMENTS,
            &[attached_file(
                "back.png",
                "image/png",
                OLD_BACK_UID,
                &png_bytes(2),
            )],
        ),
        small_tags(),
        void_of_total_len(4096),
    ];
    children.extend(two_clusters());
    let original = mka(&children);
    assert_refused("a new set", &original, &[jpeg_art(CoverKind::Front, 3)]);
    assert_refused("a removal", &original, &[]);
    let file = Temp::new("two-attachments.mka", &original);
    let same = covers(file.path());
    assert_refused("the same set", &original, &same);
}

/// A cover write to a file without room goes through (#1028): the covers
/// read back and everything else stays.
fn assert_written_without_room(label: &str, original: &[u8], set: &[CoverArt]) {
    let file = Temp::new("no-room.mka", original);
    put(file.path(), set, label);
    assert_same_set(&covers(file.path()), set, label);
    assert_cover_write_kept(original, &file.bytes(), label);
}

/// The "no room" cases that #1024 refused, which #1028 replaced: a cover
/// write goes through when the attachments would have to move past the
/// clusters with no `SeekHead` to point at them, when a new `Attachments`
/// needs a `SeekHead` entry the `SeekHead` has no room for, and when the
/// segment would outgrow its size field. The covers read back and "What
/// stays" holds. What else a write without room must do is in
/// `mka_make_room.rs`.
#[test]
fn covers_without_room_are_written() {
    let head = || vec![info_with_crc(Some("Song Title")), tracks_with_crc()];
    let old_attachments = || {
        master_with_crc(
            id::ATTACHMENTS,
            &[attached_file(
                "cover.jpg",
                "image/jpeg",
                COVER_UID,
                &jpeg_bytes(1),
            )],
        )
    };
    let big = vec![art(
        CoverKind::Front,
        "image/jpeg",
        jpeg_of_len(2, 30_000),
        "",
    )];

    // No SeekHead, the attachments right before the clusters.
    let mut children = head();
    children.push(old_attachments());
    children.push(small_tags());
    children.extend(two_clusters());
    children.push(cues_of_two());
    let no_seek_head = mka(&segment_children(&children, &[], &CUE_TIMES));
    assert_written_without_room("no seek head", &no_seek_head, &big);

    // The same with a Void before the clusters that is too small.
    let mut children = head();
    children.push(old_attachments());
    children.push(small_tags());
    children.push(void_of_total_len(64));
    children.extend(two_clusters());
    children.push(cues_of_two());
    let small_void = mka(&segment_children(&children, &[], &CUE_TIMES));
    assert_written_without_room("a small void", &small_void, &big);

    // A new Attachments, a SeekHead with no room after it and none before
    // the clusters.
    let mut children = head();
    children.push(small_tags());
    children.extend(two_clusters());
    children.push(cues_of_two());
    let full_seek_head = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::TAGS, id::CUES],
        &CUE_TIMES,
    ));
    assert_written_without_room("no room in the seek head", &full_seek_head, &big);

    // A segment size in two bytes states 16382 bytes at most (RFC 8794).
    let mut children = vec![void_of_total_len(96)];
    children.extend(head());
    children.push(small_tags());
    children.extend(two_clusters());
    children.push(cues_of_two());
    children.push(old_attachments());
    let children = segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::TAGS, id::CUES, id::ATTACHMENTS],
        &CUE_TIMES,
    );
    let two_byte_size = mka_with_segment_size_len(&children, 2);
    assert!(two_byte_size.len() < 16_000);
    assert_written_without_room("a two-byte segment size", &two_byte_size, &big);
}

/// "This is the rule of #1024": a file whose structure the reader does not
/// fully understand is not written.
#[test]
fn a_file_the_reader_does_not_fully_understand_is_not_written() {
    let head = || {
        vec![
            info_with_crc(Some("Song Title")),
            tracks_with_crc(),
            attachments_with_crc(),
            small_tags(),
            void_of_total_len(1024),
        ]
    };
    let mut cases = Vec::new();

    // A Tags element inside a cluster, besides the real one (#1024).
    let mut children = head();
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
    cases.push(("tags inside a cluster", mka(&children)));

    // Two Segments after one EBML header.
    let mut children = head();
    children.extend(two_clusters());
    let mut two = mka(&children);
    two.extend(el8(id::SEGMENT, &children.concat()));
    cases.push(("two segments", two));

    // A FileData that runs past its parent.
    let mut children = vec![info_with_crc(None), tracks_with_crc()];
    children.push(master(
        id::ATTACHMENTS,
        &[master(
            id::ATTACHED_FILE,
            &[
                string(id::FILE_NAME, "cover.jpg"),
                string(id::FILE_MEDIA_TYPE, "image/jpeg"),
                el_with_size(id::FILE_DATA, &size_vint_of_len(5000, 2), &jpeg_bytes(1)),
                uint(id::FILE_UID, 1),
            ],
        )],
    ));
    children.push(void_of_total_len(1024));
    children.extend(two_clusters());
    cases.push(("a size past its parent", mka(&children)));

    // Cut short in its last cluster.
    let mut children = head();
    children.extend(two_clusters());
    let whole = mka(&children);
    cases.push(("cut short", whole[..whole.len() - 100].to_vec()));

    for (label, original) in cases {
        assert_refused(label, &original, &[jpeg_art(CoverKind::Front, 5)]);
        assert_refused(&format!("{label}, removal"), &original, &[]);
    }
}

/// A file that cannot be written to and a file that is not there fail and
/// change nothing.
#[cfg(unix)]
#[test]
fn a_cover_write_that_cannot_be_done_leaves_the_file_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("read-only");
    let original = rich_common(false).bytes;
    let path = dir.file("locked.mka", &original);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    let can_write = std::fs::OpenOptions::new().write(true).open(&path).is_ok();
    let result = if can_write {
        None
    } else {
        Some(TagEngine::write_covers(
            &path,
            &[art(
                CoverKind::Front,
                "image/jpeg",
                jpeg_of_len(1, 20_000),
                "",
            )],
        ))
    };
    let after = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let missing = dir.0.join("missing.mka");
    assert!(
        TagEngine::write_covers(&missing, &[jpeg_art(CoverKind::Front, 2)]).is_err(),
        "a write to a missing file went through"
    );
    assert!(!missing.exists(), "the write made a file");
    let Some(result) = result else {
        eprintln!("skipped: this user can write a read-only file");
        return;
    };
    assert!(result.is_err(), "the write went through");
    assert!(after == original, "the file changed");
}

// ---------------------------------------------------------------------------
// Criterion 4: undo, through the executor
// ---------------------------------------------------------------------------

fn cover_plan(path: &Path, old: Vec<CoverArt>, new: Vec<CoverArt>) -> ChangePlan {
    ChangePlan {
        description: "covers".to_string(),
        changes: vec![FileChange {
            path: path.to_path_buf(),
            cover_change: Some(CoverChange { old, new }),
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    }
}

/// Criterion 4: undo gives back the covers as they were, after a
/// replacement, an addition to a file without attachments, a removal of
/// all, and a set that grows the attachments past their space.
#[test]
fn undo_gives_back_the_covers_as_they_were() {
    let sets: Vec<(&str, Vec<CoverArt>)> = vec![
        (
            "replace",
            vec![png_art(CoverKind::Front, 90), jpeg_art(CoverKind::Back, 91)],
        ),
        (
            "grow",
            vec![art(
                CoverKind::Front,
                "image/jpeg",
                jpeg_of_len(92, 120_000),
                "Big",
            )],
        ),
        ("remove all", Vec::new()),
        ("only a back", vec![jpeg_art(CoverKind::Back, 93)]),
    ];
    for (layout, original) in layouts() {
        for (what, set) in &sets {
            let label = format!("{layout}, {what}");
            let dir = TempDir::new("undo");
            let path = dir.file("track.mka", &original);
            let before = covers(&path);
            let tags = read(&path);
            if before == *set {
                continue;
            }
            let plan = cover_plan(&path, before.clone(), set.clone());
            let mut journal = VecJournal::new();
            let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_same_set(&covers(&path), set, &label);

            Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
                .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
            let after = std::fs::read(&path).unwrap();
            assert_same_set(&covers(&path), &before, &format!("{label}, undone"));
            assert_eq!(read(&path), tags, "{label}: the tags");
            assert_cover_write_kept(&original, &after, &format!("{label}, undone"));
            if attachment_views(&original).is_empty() {
                assert_eq!(
                    attachments_elements(&after),
                    (0, 0),
                    "{label}: the undo left an Attachments element"
                );
            }
            assert!(journal.batches().unwrap().is_empty(), "{label}");
        }
    }
}

/// A batch over three files whose last one is not written (two
/// `Attachments` elements): the first two are put back (#441), the third is
/// not touched.
#[test]
fn a_cover_batch_that_fails_on_its_last_file_leaves_every_mka_as_it_was() {
    let dir = TempDir::new("batch-fails");
    let a = dir.file("a.mka", &rich_common(false).bytes);
    let b = dir.file("b.mka", &mixed_file());
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        attachments_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[attached_file(
                "back.png",
                "image/png",
                OLD_BACK_UID,
                &png_bytes(2),
            )],
        ),
        void_of_total_len(4096),
    ];
    children.extend(two_clusters());
    let two_attachments = mka(&children);
    let c = dir.file("c.mka", &two_attachments);
    let before: Vec<(PathBuf, Vec<CoverArt>, Vec<u8>)> = [&a, &b, &c]
        .iter()
        .map(|p| ((*p).clone(), covers(p), std::fs::read(p).unwrap()))
        .collect();
    let new = vec![
        art(CoverKind::Front, "image/jpeg", jpeg_of_len(1, 40_000), ""),
        png_art(CoverKind::Back, 2),
    ];
    let plan = ChangePlan {
        description: "covers".to_string(),
        changes: before
            .iter()
            .map(|(path, old, _)| FileChange {
                path: path.clone(),
                cover_change: Some(CoverChange {
                    old: old.clone(),
                    new: new.clone(),
                }),
                ..FileChange::default()
            })
            .collect(),
        ..ChangePlan::default()
    };
    let mut journal = VecJournal::new();
    let result = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0));
    assert!(result.is_err(), "the batch went through");
    for (path, old, bytes) in &before {
        let label = path.display().to_string();
        assert_same_set(&covers(path), old, &label);
        if path != &c {
            assert_cover_write_kept(bytes, &std::fs::read(path).unwrap(), &label);
        }
    }
    assert!(
        std::fs::read(&c).unwrap() == two_attachments,
        "the file with two Attachments changed"
    );
    assert!(journal.batches().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Criterion 7: covers and tags, one write after the other
// ---------------------------------------------------------------------------

/// Criterion 7: a cover write keeps the tags, and a tag write keeps the
/// covers, in both orders, also when the tags or the attachments outgrow
/// their space.
#[test]
fn a_cover_write_and_a_tag_write_keep_each_others_data() {
    let set = vec![
        art(
            CoverKind::Front,
            "image/jpeg",
            jpeg_of_len(1, 30_000),
            "Front",
        ),
        png_art(CoverKind::Back, 2),
    ];
    let other_set = vec![png_art(CoverKind::Media, 3)];
    for (layout, original) in layouts() {
        let file = Temp::new("both.mka", &original);
        let others = other_attachments(&original);

        // Covers, then tags.
        put(file.path(), &set, layout);
        let mut tags = read(file.path());
        tags.insert(TagField::Title, "A New Title".to_string());
        tags.insert(TagField::Comment, "c".repeat(6000));
        tags.insert(TagField::Album, "Альбом".to_string());
        write_tags(file.path(), &tags)
            .unwrap_or_else(|error| panic!("{layout}: the tag write failed: {error}"));
        assert_same_set(
            &covers(file.path()),
            &set,
            &format!("{layout}: covers, tags"),
        );
        assert_eq!(read(file.path()), tags, "{layout}: covers, tags");
        assert!(
            other_attachments(&file.bytes()) == others,
            "{layout}: the tag write changed an attachment that is not a cover"
        );

        // Tags, then covers.
        tags.insert(TagField::Genre, "House".to_string());
        tags.remove(&TagField::Comment);
        write_tags(file.path(), &tags)
            .unwrap_or_else(|error| panic!("{layout}: the tag write failed: {error}"));
        put(file.path(), &other_set, layout);
        assert_same_set(
            &covers(file.path()),
            &other_set,
            &format!("{layout}: tags, covers"),
        );
        assert_eq!(read(file.path()), tags, "{layout}: tags, covers");
        assert!(
            other_attachments(&file.bytes()) == others,
            "{layout}: the cover write changed an attachment that is not a cover"
        );
    }
}

// ---------------------------------------------------------------------------
// What else must stay the same
// ---------------------------------------------------------------------------

#[test]
fn a_cover_write_leaves_the_other_files_alone() {
    let dir = TempDir::new("others");
    let original = rich_common(false).bytes;
    let target = dir.file("a.mka", &original);
    let sibling = dir.file("b.mka", &original);
    let image = dir.file("cover.jpg", &jpeg_bytes(5));
    put(
        &target,
        &[art(
            CoverKind::Front,
            "image/jpeg",
            jpeg_of_len(1, 50_000),
            "",
        )],
        "others",
    );
    assert!(std::fs::read(&sibling).unwrap() == original);
    assert!(std::fs::read(&image).unwrap() == jpeg_bytes(5));
    let names: Vec<String> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 3, "files left behind: {names:?}");
}

/// The set as read, written back, reads back the same and keeps everything
/// else. A cover that stays the same "may keep its attachment as it is".
#[test]
fn writing_the_covers_as_read_changes_no_cover() {
    for (layout, original) in layouts() {
        let file = Temp::new("as-read.mka", &original);
        let before = covers(file.path());
        put(file.path(), &before, layout);
        assert_same_set(&covers(file.path()), &before, layout);
        assert_cover_write_kept(&original, &file.bytes(), layout);
    }
}

// ---------------------------------------------------------------------------
// Cases settled in the review of #1025
// ---------------------------------------------------------------------------

/// Whether the file has exactly one `Attachments` element, and it starts
/// before the first `Cluster`.
fn attachments_before_the_clusters(file: &[u8], label: &str) -> bool {
    let (_, segment) = header_and_segment(file, label);
    let attachments = segment.all(id::ATTACHMENTS);
    let first_cluster = segment
        .first(id::CLUSTER)
        .unwrap_or_else(|| panic!("{label}: no cluster"))
        .start;
    attachments.len() == 1 && attachments[0].start < first_cluster
}

/// One image of 3000 bytes in an `Attachments` element right before the
/// first cluster, with no `Void` after it unless `room` says so, and a
/// `SeekHead` that names it when `seek_head` says so. The `SeekHead` has no
/// `Void` after it.
fn tight_attachments_file(seek_head: bool, room: Option<usize>) -> Vec<u8> {
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[attached_file(
                "a.jpg",
                "image/jpeg",
                COVER_UID,
                &jpeg_of_len(9, 3000),
            )],
        ),
    ];
    if let Some(room) = room {
        children.push(void_of_total_len(room));
    }
    children.extend(two_clusters());
    children.push(cues_of_two());
    let targets: &[u32] = if seek_head {
        &[id::INFO, id::TRACKS, id::ATTACHMENTS, id::CUES]
    } else {
        &[]
    };
    mka(&segment_children(&children, targets, &CUE_TIMES))
}

/// Where the undone `Attachments` must be.
enum Place {
    /// Before the first cluster: a file without a `SeekHead`.
    BeforeTheClusters,
    /// Anywhere, with the `SeekHead`'s `Attachments` entry pointing at it.
    WhereTheSeekHeadPoints,
    /// Where a reader that stops at the first cluster finds it (#1028): before
    /// the first cluster, or named by a `SeekHead` before the first cluster.
    FoundBeforeTheFirstCluster,
}

/// Whether the file has exactly one `Attachments` element, and it starts
/// before the first cluster or a `SeekHead` that starts before the first
/// cluster has an entry that points at it.
fn attachments_found_before_the_first_cluster(file: &[u8], label: &str) -> bool {
    let (_, segment) = header_and_segment(file, label);
    let attachments = segment.all(id::ATTACHMENTS);
    let first_cluster = segment
        .first(id::CLUSTER)
        .unwrap_or_else(|| panic!("{label}: no cluster"))
        .start;
    if attachments.len() != 1 {
        return false;
    }
    if attachments[0].start < first_cluster {
        return true;
    }
    let at = (attachments[0].start - segment.data) as u64;
    segment
        .all(id::SEEK_HEAD)
        .iter()
        .filter(|head| head.start < first_cluster)
        .any(|head| {
            head.all(id::SEEK).iter().any(|seek| {
                seek.first(id::SEEK_ID)
                    .is_some_and(|n| n.uint(file) == u64::from(id::ATTACHMENTS))
                    && seek
                        .first(id::SEEK_POSITION)
                        .is_some_and(|n| n.uint(file) == at)
            })
        })
}

/// Whether the file has exactly one `Attachments` element and a `SeekHead`
/// entry for `Attachments` that points at its start.
fn seek_head_points_at_the_attachments(file: &[u8], label: &str) -> bool {
    let (_, segment) = header_and_segment(file, label);
    let attachments = segment.all(id::ATTACHMENTS);
    if attachments.len() != 1 {
        return false;
    }
    let at = (attachments[0].start - segment.data) as u64;
    segment.all(id::SEEK_HEAD).iter().any(|head| {
        head.all(id::SEEK).iter().any(|seek| {
            seek.first(id::SEEK_ID)
                .is_some_and(|n| n.uint(file) == u64::from(id::ATTACHMENTS))
                && seek
                    .first(id::SEEK_POSITION)
                    .is_some_and(|n| n.uint(file) == at)
        })
    })
}

/// Apply `new` through the executor, check it, undo, and check that the
/// covers are as before and the `Attachments` are where `place` says.
fn apply_and_undo(original: &[u8], new: Vec<CoverArt>, place: Place, label: &str) {
    let dir = TempDir::new("undo-in-place");
    let path = dir.file("track.mka", original);
    let before = covers(&path);
    assert_eq!(before.len(), 1, "{label}: the fixture has one cover");
    let plan = cover_plan(&path, before.clone(), new.clone());
    let mut journal = VecJournal::new();
    let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
        .unwrap_or_else(|error| panic!("{label}: {error}"));
    let written = std::fs::read(&path).unwrap();
    assert_same_set(&covers(&path), &new, label);
    assert_cover_write_kept(original, &written, label);

    Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
        .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
    let undone = std::fs::read(&path).unwrap();
    let label = format!("{label}, undone");
    assert_same_set(&covers(&path), &before, &label);
    match place {
        Place::BeforeTheClusters => assert!(
            attachments_before_the_clusters(&undone, &label),
            "{label}: not one Attachments element before the first cluster"
        ),
        Place::WhereTheSeekHeadPoints => assert!(
            seek_head_points_at_the_attachments(&undone, &label),
            "{label}: not one Attachments element with a SeekHead entry at it"
        ),
        Place::FoundBeforeTheFirstCluster => assert!(
            attachments_found_before_the_first_cluster(&undone, &label),
            "{label}: not one Attachments element that a reader stopping at the \
             first cluster finds"
        ),
    }
    assert_cover_write_kept(original, &undone, &label);
}

/// Review 1: a smaller cover in a file whose `SeekHead` names the
/// `Attachments`, which fill their space before the cluster. Undo gives the
/// old cover back in one `Attachments` element, which may go after the
/// clusters: the `SeekHead` entry points at it (decided in the review).
#[test]
fn undo_after_a_smaller_cover_gives_back_attachments_the_seek_head_points_at() {
    let original = tight_attachments_file(true, None);
    assert!(attachments_before_the_clusters(&original, "fixture"));
    assert!(seek_head_points_at_the_attachments(&original, "fixture"));
    apply_and_undo(
        &original,
        vec![art(CoverKind::Front, "image/jpeg", jpeg_of_len(1, 500), "")],
        Place::WhereTheSeekHeadPoints,
        "seek head, no room",
    );
}

/// Review 2: the same file without a `SeekHead`. #1025 refused the write
/// with no room after the `Attachments`, as an undo could not put the old
/// set back before the audio; #1028 replaced that decision: the write and
/// the undo go through, and the undone `Attachments` are found by a reader
/// that stops at the first cluster. With a `Void` of 200 bytes after them,
/// room for the old set rebuilt with new names, the write and the undo go
/// through too.
#[test]
fn without_a_seek_head_a_cover_write_and_its_undo_go_through() {
    let smaller = vec![art(CoverKind::Front, "image/jpeg", jpeg_of_len(1, 500), "")];
    apply_and_undo(
        &tight_attachments_file(false, None),
        smaller.clone(),
        Place::FoundBeforeTheFirstCluster,
        "no seek head, no room",
    );
    let original = tight_attachments_file(false, Some(200));
    assert!(attachments_before_the_clusters(&original, "fixture"));
    apply_and_undo(
        &original,
        smaller,
        Place::BeforeTheClusters,
        "no seek head, a void of 200 bytes",
    );
}

/// Review 3: a tag write goes through on a file with two `Attachments`
/// elements and on a file with an attachment of more than 64 MiB, and the
/// attachments stay byte for byte.
#[test]
fn a_tag_write_keeps_attachments_the_cover_writer_does_not_take() {
    let two_elements = {
        let mut children = vec![
            info_with_crc(Some("Song Title")),
            tracks_with_crc(),
            attachments_with_crc(),
            master_with_crc(
                id::ATTACHMENTS,
                &[attached_file(
                    "back.png",
                    "image/png",
                    OLD_BACK_UID,
                    &png_bytes(2),
                )],
            ),
            small_tags(),
            void_of_total_len(1024),
        ];
        children.extend(two_clusters());
        mka(&children)
    };
    let huge_font = {
        let font = vec![0x5Au8; (64 << 20) + 1];
        let mut children = vec![
            info_with_crc(Some("Song Title")),
            tracks_with_crc(),
            master(
                id::ATTACHMENTS,
                &[attached_file(
                    "font.ttf",
                    "application/x-truetype-font",
                    FONT_UID,
                    &font,
                )],
            ),
            small_tags(),
            void_of_total_len(1024),
        ];
        children.extend(two_clusters());
        mka(&children)
    };
    for (label, original) in [
        ("two Attachments elements", two_elements),
        ("a font of more than 64 MiB", huge_font),
    ] {
        let file = Temp::new("tags-only.mka", &original);
        let mut tags = read(file.path());
        tags.insert(TagField::Artist, "Artist B".to_string());
        tags.insert(TagField::Genre, "House".to_string());
        write_tags(file.path(), &tags)
            .unwrap_or_else(|error| panic!("{label}: the tag write failed: {error}"));
        assert_eq!(read(file.path()), tags, "{label}");
        // Attachments, Tracks, Info but its Title, clusters: byte for byte.
        assert_structure_kept(&original, &file.bytes(), label);
    }
}

/// Review 4: a whole `Attachments` element after the end of the segment, as
/// a cut-off write leaves, and a `SeekHead` with room. A cover write and a
/// tag write go through, the stray image never reads as a cover, and once
/// the attachments outgrow their space only `Void` follows the segment.
#[test]
fn attachments_after_the_end_of_the_segment_do_not_stop_a_write() {
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        attachments_with_crc(),
        small_tags(),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let mut original = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::ATTACHMENTS, id::TAGS, id::CUES],
        &CUE_TIMES,
    ));
    let stray = png_of_len(77, 600);
    original.extend(master_with_crc(
        id::ATTACHMENTS,
        &[attached_file("stray.png", "image/png", 0x57A7, &stray)],
    ));
    let notes = attachment_views(&original)
        .into_iter()
        .find(|view| view.name.as_deref() == Some("notes.txt"))
        .expect("the fixture has notes.txt")
        .bytes;
    let file = Temp::new("attachments-after-segment.mka", &original);
    let no_stray = |label: &str| {
        assert!(
            covers(file.path()).iter().all(|cover| cover.data != stray),
            "{label}: the stray image reads as a cover"
        );
        assert!(
            attachment_views(&file.bytes())
                .iter()
                .any(|view| view.bytes == notes),
            "{label}: notes.txt changed or went"
        );
    };

    let small = vec![png_art(CoverKind::Front, 1)];
    put(file.path(), &small, "small cover write");
    assert_same_set(&covers(file.path()), &small, "small cover write");
    no_stray("small cover write");

    let mut tags = read(file.path());
    tags.insert(TagField::Genre, "House".to_string());
    write_tags(file.path(), &tags).unwrap_or_else(|error| panic!("the tag write failed: {error}"));
    assert_eq!(read(file.path()), tags, "tag write");
    assert_same_set(&covers(file.path()), &small, "tag write");
    no_stray("tag write");

    let big = vec![
        art(CoverKind::Front, "image/jpeg", jpeg_of_len(2, 80_000), ""),
        png_art(CoverKind::Back, 3),
    ];
    // The tag write changed the Tags, so the grown write is checked
    // against the file just before it.
    let before_grown = file.bytes();
    put(file.path(), &big, "grown cover write");
    let after = file.bytes();
    assert_same_set(&covers(file.path()), &big, "grown cover write");
    assert_eq!(read(file.path()), tags, "grown cover write");
    no_stray("grown cover write");
    assert_structure_kept_but_attachments_after_trailing(&before_grown, &after, "grown");
}

/// Review 5: a font whose `AttachedFile` and children have 8-byte size
/// fields stays byte for byte through cover writes that shrink and grow the
/// attachments.
#[test]
fn an_attachment_with_wide_size_fields_stays_byte_for_byte() {
    let font = el8(
        id::ATTACHED_FILE,
        &[
            el8(id::FILE_NAME, b"font.ttf"),
            el8(id::FILE_MEDIA_TYPE, b"application/x-truetype-font"),
            el8(id::FILE_DATA, b"FONTDATA wide sizes"),
            el8(id::FILE_UID, &FONT_UID.to_be_bytes()),
        ]
        .concat(),
    );
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[
                attached_file("cover.jpg", "image/jpeg", COVER_UID, &jpeg_of_len(4, 2000)),
                font.clone(),
            ],
        ),
        small_tags(),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let original = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::ATTACHMENTS, id::TAGS, id::CUES],
        &CUE_TIMES,
    ));
    for (label, set) in [
        ("smaller", vec![jpeg_art(CoverKind::Front, 5)]),
        (
            "grown",
            vec![
                art(CoverKind::Front, "image/jpeg", jpeg_of_len(6, 60_000), ""),
                png_art(CoverKind::Back, 7),
            ],
        ),
        ("none", Vec::new()),
    ] {
        let file = Temp::new("wide-font.mka", &original);
        put(file.path(), &set, label);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, label);
        assert!(
            attachment_views(&after)
                .iter()
                .any(|view| view.bytes == font),
            "{label}: the font changed or went"
        );
        assert_cover_write_kept(&original, &after, label);
    }
}

/// Review 6: a description longer than 1 MiB would not read back as entered
/// (the reader takes text of at most 1 MiB), so the write is refused.
#[test]
fn a_description_longer_than_the_reader_takes_is_refused() {
    let long = art(
        CoverKind::Front,
        "image/jpeg",
        jpeg_of_len(1, 500),
        &"d".repeat((1 << 20) + 1),
    );
    for (layout, original) in [
        ("common", rich_common(false).bytes),
        ("no attachments", bare_file(false)),
    ] {
        assert_refused(layout, &original, std::slice::from_ref(&long));
    }
}
