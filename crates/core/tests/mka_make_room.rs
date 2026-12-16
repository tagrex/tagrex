//! Making room for the tags and covers of MKA files by moving the audio when
//! the file has no free space (#1028).
//!
//! Every file is built here from bytes by `mka_fixture`. The expected values
//! come from #1028 (the three no-room cases, the positions it lists and its
//! acceptance criteria 1 to 10), from "What stays" of #1024, from the cover
//! rules of #1025, and from RFC 9559 (Matroska: a segment position counts
//! from the start of the segment's data; the elements that hold one) and
//! RFC 8794 (EBML: sizes, `CRC-32`, the largest size of a size field). The
//! structure of each written file is read back with the strict reader of
//! `mka_fixture`, not with the app's reader.
//!
//! The tests do not depend on how the room is made: where the `Void` goes,
//! how big it is beyond the 4 KiB of criterion 5, whether the tags or the
//! covers go before or after the clusters. They check only what the issue
//! names.

mod mka_fixture;
mod mka_room_fixture;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use mka_fixture::*;
use mka_room_fixture::*;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{
    AudioFormat, CoverArt, CoverKind, TagEngine, TagField, TagIoError, TagMap, TrackFile,
};
use tagrex_core::plan::{ChangePlan, CoverChange, Executor, FieldChange, FileChange};

const PREFIX: &str = "mka-make-room";

/// The 4 KiB of criterion 5.
const GROWTH: usize = 4096;

/// One change of a map, as a step of several writes in a row.
type Step = Box<dyn Fn(&mut TagMap)>;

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
fn edit(path: &Path, label: &str, change: impl FnOnce(&mut TagMap)) -> TagMap {
    let mut tags = read(path);
    change(&mut tags);
    write(path, &tags).unwrap_or_else(|error| panic!("{label}: the write failed: {error}"));
    tags
}

/// Tags that grow by about 24 KB, more than any fixture here has room for.
fn grow(tags: &mut TagMap) {
    tags.insert(TagField::Comment, "grown ".repeat(4000));
    tags.insert(TagField::Album, "A New Album".to_string());
}

fn art(kind: CoverKind, mime: &str, data: Vec<u8>, description: &str) -> CoverArt {
    CoverArt {
        mime: mime.to_string(),
        data,
        kind,
        description: description.to_string(),
    }
}

/// A set of covers of about 32 KB, more than any fixture here has room for.
fn big_set() -> Vec<CoverArt> {
    vec![
        art(CoverKind::Front, "image/jpeg", jpeg_of_len(60, 30_000), ""),
        art(CoverKind::Back, "image/png", png_of_len(61, 2_000), "Back"),
    ]
}

fn covers(path: &Path) -> Vec<CoverArt> {
    TagEngine::read_covers(path)
        .unwrap_or_else(|error| panic!("the covers of {} do not read: {error}", path.display()))
}

fn put(path: &Path, set: &[CoverArt], label: &str) {
    TagEngine::write_covers(path, set)
        .unwrap_or_else(|error| panic!("{label}: the cover write failed: {error}"));
}

fn assert_same_set(actual: &[CoverArt], wanted: &[CoverArt], label: &str) {
    let show = |set: &[CoverArt]| -> Vec<(CoverKind, String, usize, String)> {
        set.iter()
            .map(|c| (c.kind, c.mime.clone(), c.data.len(), c.description.clone()))
            .collect()
    };
    assert!(
        actual == wanted,
        "{label}: the covers read back as {:?}, written as {:?}",
        show(actual),
        show(wanted)
    );
}

fn segment_of(file: &[u8], label: &str) -> Node {
    header_and_segment(file, label).1
}

/// Where each cluster starts in the file, counted from the first byte of the
/// file: if it changes, the audio moved.
fn cluster_starts(file: &[u8], label: &str) -> Vec<usize> {
    let segment = segment_of(file, label);
    segment.all(id::CLUSTER).iter().map(|c| c.start).collect()
}

/// The size of every element with `element` in the segment, together.
fn size_of_all(file: &[u8], element: u32, label: &str) -> usize {
    let segment = segment_of(file, label);
    segment
        .all(element)
        .iter()
        .map(|node| node.end - node.start)
        .sum()
}

/// Criterion 4: each element with `element` in the segment is found by a
/// reader that stops at the first cluster. It starts before the first
/// cluster, or a `SeekHead` that starts before the first cluster has an
/// entry for it that points at its start. At least one is in the file.
fn assert_found_before_the_first_cluster(file: &[u8], element: u32, name: &str, label: &str) {
    let segment = segment_of(file, label);
    let first_cluster = segment
        .first(id::CLUSTER)
        .unwrap_or_else(|| panic!("{label}: no cluster"))
        .start;
    let all = segment.all(element);
    assert!(!all.is_empty(), "{label}: no {name} element");
    for node in all {
        if node.start < first_cluster {
            continue;
        }
        let position = (node.start - segment.data) as u64;
        let named = segment
            .all(id::SEEK_HEAD)
            .iter()
            .filter(|head| head.start < first_cluster)
            .flat_map(|head| head.all(id::SEEK))
            .any(|seek| {
                seek.first(id::SEEK_ID)
                    .is_some_and(|n| n.uint(file) == u64::from(element))
                    && seek
                        .first(id::SEEK_POSITION)
                        .is_some_and(|n| n.uint(file) == position)
            });
        assert!(
            named,
            "{label}: the {name} at {} are after the first cluster, and no SeekHead \
             before the first cluster has an entry for them",
            node.start
        );
    }
}

// ---------------------------------------------------------------------------
// Positions: where each one points, independent of where the element is
// ---------------------------------------------------------------------------

/// What a segment position points at: the ID of the child of the segment
/// that holds it, the number of that child among the children with that ID,
/// and how far into it the position is. `None` when it points at nothing.
type Target = Option<(u32, usize, usize)>;

fn target(segment: &Node, position: u64) -> Target {
    let at = segment.data as u64 + position;
    let mut seen: HashMap<u32, usize> = HashMap::new();
    for child in &segment.children {
        let n = seen.entry(child.id).or_insert(0);
        if child.start as u64 <= at && at < child.end as u64 {
            return Some((child.id, *n, (at - child.start as u64) as usize));
        }
        *n += 1;
    }
    None
}

/// One `CueTrackPositions`, with every segment position as what it points
/// at.
#[derive(Debug, PartialEq)]
struct CueView {
    time: Option<u64>,
    track: Option<u64>,
    cluster: Option<Target>,
    relative: Option<u64>,
    codec_state: Option<Target>,
    /// Each `CueReference`: its `CueRefTime` and where its `CueRefCluster`
    /// points.
    references: Vec<(Option<u64>, Option<Target>)>,
}

fn cue_views(file: &[u8], label: &str) -> Vec<CueView> {
    let segment = segment_of(file, label);
    let mut out = Vec::new();
    for cues in segment.all(id::CUES) {
        for point in cues.all(id::CUE_POINT) {
            let time = point.first(id::CUE_TIME).map(|n| n.uint(file));
            for positions in point.all(id::CUE_TRACK_POSITIONS) {
                let value = |element: u32| positions.first(element).map(|n| n.uint(file));
                let references = positions
                    .all(more_id::CUE_REFERENCE)
                    .iter()
                    .map(|reference| {
                        // The fixture's reader does not go into a
                        // CueReference, so its children are read here.
                        let body = reference.body(file);
                        let children = parse_ebml(body)
                            .unwrap_or_else(|error| panic!("{label}: a CueReference: {error}"));
                        let child = |element: u32| {
                            children
                                .iter()
                                .find(|n| n.id == element)
                                .map(|n| n.uint(body))
                        };
                        (
                            child(more_id::CUE_REF_TIME),
                            child(more_id::CUE_REF_CLUSTER).map(|p| target(&segment, p)),
                        )
                    })
                    .collect();
                out.push(CueView {
                    time,
                    track: value(id::CUE_TRACK),
                    cluster: value(id::CUE_CLUSTER_POSITION).map(|p| target(&segment, p)),
                    relative: value(more_id::CUE_RELATIVE_POSITION),
                    codec_state: value(more_id::CUE_CODEC_STATE).map(|p| target(&segment, p)),
                    references,
                });
            }
        }
    }
    out
}

/// Every `SeekHead` entry: the ID it names and where it points.
fn seek_entries(file: &[u8], label: &str) -> Vec<(u32, Target)> {
    let segment = segment_of(file, label);
    segment
        .all(id::SEEK_HEAD)
        .iter()
        .flat_map(|head| head.all(id::SEEK))
        .map(|seek| {
            let named = seek.first(id::SEEK_ID).map_or(0, |n| n.uint(file) as u32);
            let position = seek
                .first(id::SEEK_POSITION)
                .map_or(u64::MAX, |n| n.uint(file));
            (named, target(&segment, position))
        })
        .collect()
}

/// The content of each cluster, child by child, with its `CRC-32` left out
/// and its `Position` as a mark only: both must change when the cluster
/// moves. Everything else is the bytes of the child.
fn cluster_contents(file: &[u8], label: &str) -> Vec<Vec<Vec<u8>>> {
    let segment = segment_of(file, label);
    segment
        .all(id::CLUSTER)
        .iter()
        .map(|cluster| {
            cluster
                .children
                .iter()
                .filter(|child| child.id != id::CRC32)
                .map(|child| {
                    if child.id == more_id::CLUSTER_POSITION {
                        b"Position".to_vec()
                    } else {
                        child.bytes(file).to_vec()
                    }
                })
                .collect()
        })
        .collect()
}

/// Criterion 3: after the write every position points at the same element
/// as before. Each `CuePoint` points at the same cluster, its codec state and
/// its references at the same element; each `SeekHead` entry of before is
/// still there and points at the element it names; each cluster's
/// `Position` is its own position. Criterion 2: each cluster holds the same
/// children as before, in the same order (its `Position` and `CRC-32` aside).
/// Every `CRC-32` is right.
fn assert_positions_kept(before: &[u8], after: &[u8], label: &str) {
    assert_eq!(
        cue_views(before, label),
        cue_views(after, label),
        "{label}: the Cues no longer point at the same elements"
    );
    let entries_after = seek_entries(after, label);
    for entry in seek_entries(before, label) {
        assert!(
            entries_after.contains(&entry),
            "{label}: the SeekHead entry {entry:x?} is gone or points elsewhere: {entries_after:x?}"
        );
    }
    let segment = segment_of(after, label);
    assert_seeks(after, &segment, label);
    for cluster in segment.all(id::CLUSTER) {
        if let Some(position) = cluster.first(more_id::CLUSTER_POSITION) {
            assert_eq!(
                position.uint(after),
                (cluster.start - segment.data) as u64,
                "{label}: the Position of the cluster at {} is not its position",
                cluster.start
            );
        }
    }
    assert!(
        cluster_contents(before, label) == cluster_contents(after, label),
        "{label}: a cluster changed, went or moved out of its order"
    );
    assert_crcs(after, &segment, label);
}

/// Everything "What stays" in #1024 names that a write of `what` must keep,
/// for a file whose clusters may hold a `Position`: the EBML header, one
/// `Segment` whose size is right (an unknown size stays unknown), `Info`
/// except its `Title`, `Tracks`, `Chapters`, the `Attachments` (tag writes)
/// or the `Tags` and `Info` `Title` (cover writes), and every position.
fn assert_kept(before: &[u8], after: &[u8], what: What, label: &str) {
    let (header_before, segment_before) = header_and_segment(before, label);
    let (header_after, segment_after) = header_and_segment(after, label);
    assert!(
        header_before.bytes(before) == header_after.bytes(after),
        "{label}: the EBML header changed"
    );
    assert_eq!(
        segment_before.unknown_size, segment_after.unknown_size,
        "{label}: the segment size changed between known and unknown"
    );
    if !segment_after.unknown_size {
        assert_eq!(
            segment_after.end,
            after.len(),
            "{label}: the segment size does not reach the end of the file"
        );
    }
    assert!(
        info_kept(before, &segment_before) == info_kept(after, &segment_after),
        "{label}: Info changed in more than its Title"
    );
    let mut same = vec![(id::TRACKS, "Tracks"), (id::CHAPTERS, "Chapters")];
    match what {
        What::Tags => same.push((id::ATTACHMENTS, "Attachments")),
        What::Covers => {
            same.push((id::TAGS, "Tags"));
            assert_eq!(
                info_title_of(before, &segment_before),
                info_title_of(after, &segment_after),
                "{label}: the Info Title changed"
            );
        }
    }
    for (element, name) in same {
        assert!(
            segment_elements(before, &segment_before, element)
                == segment_elements(after, &segment_after, element),
            "{label}: {name} changed"
        );
    }
    assert_positions_kept(before, after, label);
}

#[derive(Clone, Copy)]
enum What {
    Tags,
    Covers,
}

/// The attachments that are not covers, as bytes, in order.
fn other_attachments(file: &[u8]) -> Vec<Vec<u8>> {
    attachment_views(file)
        .into_iter()
        .filter(|view| !view.is_image())
        .map(|view| view.bytes)
        .collect()
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// The SeekHead targets of a tight rich file: everything but `Tags` and
/// `Attachments`, which then need a new entry to go past the clusters.
const ALL_BUT_TAGS_AND_ATTACHMENTS: [u32; 4] = [id::INFO, id::TRACKS, id::CHAPTERS, id::CUES];

/// The rich files of #1024 with no room: their tags and attachments right
/// before the clusters, without a `SeekHead` or with one that has no entry
/// and no room for one.
fn tight_rich() -> Vec<(&'static str, Rich)> {
    let make = |rich: Rich, targets: &[u32], unknown: bool| Rich {
        bytes: tight(&rich.bytes, targets, unknown),
        kept_simples: rich.kept_simples,
    };
    vec![
        ("common, no seek head", make(rich_common(false), &[], false)),
        (
            "standard, no seek head",
            make(rich_standard(false), &[], false),
        ),
        (
            "common, no seek head, unknown size",
            make(rich_common(true), &[], true),
        ),
        (
            "common, full seek head",
            make(rich_common(false), &ALL_BUT_TAGS_AND_ATTACHMENTS, false),
        ),
        (
            "standard, full seek head",
            make(rich_standard(false), &ALL_BUT_TAGS_AND_ATTACHMENTS, false),
        ),
        (
            "standard, full seek head, unknown size",
            make(rich_standard(true), &ALL_BUT_TAGS_AND_ATTACHMENTS, true),
        ),
    ]
}

/// "What stays" for a tag write, `SimpleTag`s and UID tags included.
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

/// What every cover write must leave (#1025): "What stays" with `Tags` byte
/// for byte, the attachments that are not covers byte for byte in their
/// order, no empty `Attachments`, and attachments with distinct UIDs.
fn assert_cover_write_kept(before: &[u8], after: &[u8], label: &str) {
    assert_structure_kept_but_attachments(before, after, label);
    assert!(
        other_attachments(before) == other_attachments(after),
        "{label}: an attachment that is not a cover changed, went or moved"
    );
    let (_, empty) = attachments_elements(after);
    assert_eq!(empty, 0, "{label}: an Attachments element with no file");
    let mut uids = Vec::new();
    for view in attachment_views(after) {
        assert_eq!(view.counts, [1, 1, 1, 1], "{label}: {:?}", view.name);
        let uid = view.uid.unwrap();
        assert!(
            uid != 0 && !uids.contains(&uid),
            "{label}: FileUID {uid:#x}"
        );
        uids.push(uid);
    }
}

// ---------------------------------------------------------------------------
// Criteria 1 to 4, 9 and 10: tag writes without room
// ---------------------------------------------------------------------------

/// Criteria 1 to 4 and 9 for a tag write, in each of the three no-room
/// cases: the write goes through, the fields read back, every cluster keeps
/// its bytes and order, every position points at the same element, and the
/// tags are found by a reader that stops at the first cluster. An unknown
/// segment size stays unknown, a size field that was too short is wider and
/// right.
#[test]
fn tags_that_do_not_fit_are_written_in_each_no_room_case() {
    for (label, shape) in no_room_shapes() {
        let original = positions_file(shape);
        let file = Temp::new("tags.mka", &original);
        let written = edit(file.path(), label, grow);
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}: the fields");
        assert_kept(&original, &after, What::Tags, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
        if shape.size_len == 2 {
            let (_, segment) = header_and_segment(&after, label);
            assert!(
                segment.size_field(&after).len() > 2,
                "{label}: the segment size field was not made wider"
            );
        }
    }
}

/// Criterion 10: everything "What stays" in #1024 names, after a tag write
/// that does not fit, in both layouts: every other `SimpleTag` and every
/// `Tag` limited to a UID in their order, `Info`, `Tracks`, `Chapters`,
/// `Attachments` and the clusters byte for byte, the `Cues`, every `CRC-32`,
/// the `SeekHead` and the segment size.
#[test]
fn a_tag_write_without_room_keeps_everything_else() {
    for (label, rich) in tight_rich() {
        let file = Temp::new("rich-tags.mka", &rich.bytes);
        let written = edit(file.path(), label, |tags| {
            grow(tags);
            tags.insert(TagField::Title, "A New Track Title".to_string());
            tags.insert(TagField::Genre, "House".to_string());
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert_all_kept(&rich.bytes, &after, &rich.kept_simples, label);
        assert_positions_kept(&rich.bytes, &after, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
    }
}

/// New tags in a file without any: no room before the clusters, and no
/// `SeekHead`, or one with no room for a new entry. Criteria 1 and 4.
#[test]
fn new_tags_in_a_file_without_room_are_written() {
    let mut children = vec![info_with_crc(None), tracks_with_crc()];
    children.extend(two_clusters());
    children.push(cues_of_two());
    for (label, targets) in [
        ("no seek head", &[][..]),
        ("full seek head", &[id::INFO, id::TRACKS, id::CUES][..]),
    ] {
        let original = mka(&segment_children(&children, targets, &CUE_TIMES));
        let file = Temp::new("new-tags.mka", &original);
        let written = edit(file.path(), label, |tags| {
            tags.insert(TagField::Artist, "Artist".to_string());
            tags.insert(TagField::Title, "Title".to_string());
            tags.insert(TagField::Comment, "c".repeat(3000));
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert_structure_kept(&original, &after, label);
        assert_positions_kept(&original, &after, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
    }
}

/// Several writes in a row on a file without room: each reads back, and the
/// positions and clusters stay right after each one.
#[test]
fn several_tag_writes_in_a_row_without_room_keep_everything_else() {
    for (label, shape) in [
        ("no seek head", NO_SEEK_HEAD),
        ("full seek head", FULL_SEEK_HEAD),
    ] {
        let original = positions_file(shape);
        let file = Temp::new("in-a-row.mka", &original);
        let steps: Vec<Step> = vec![
            Box::new(grow),
            Box::new(|tags| {
                tags.insert(TagField::Comment, "short".to_string());
            }),
            Box::new(|tags| {
                tags.insert(TagField::Comment, "regrown ".repeat(20_000));
                tags.insert(TagField::Genre, "Техно".to_string());
            }),
            Box::new(|tags| {
                tags.remove(&TagField::Comment);
            }),
        ];
        for (n, step) in steps.iter().enumerate() {
            let label = format!("{label}, write {n}");
            let written = edit(file.path(), &label, step);
            let after = file.bytes();
            assert_eq!(read(file.path()), written, "{label}");
            assert_kept(&original, &after, What::Tags, &label);
            assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", &label);
        }
    }
}

/// Positions in the fewest bytes that need one more byte after the audio
/// moves: the clusters start past 65,535 bytes only after a move of more
/// than about 60 KB. The issue does not say whether the writer makes such a
/// field wider or refuses the file ("a file whose positions the writer
/// cannot all update is refused with a message"), so either passes: a
/// write whose every position points right, or a refusal with a message
/// that leaves the file byte for byte.
#[test]
fn positions_that_need_more_bytes_are_made_wider_or_the_write_is_refused() {
    let original = positions_file(Shape {
        wide: false,
        ..FULL_SEEK_HEAD
    });
    let file = Temp::new("wider.mka", &original);
    let mut tags = read(file.path());
    tags.insert(TagField::Comment, "w".repeat(70_000));
    match write(file.path(), &tags) {
        Ok(()) => {
            let after = file.bytes();
            assert_eq!(read(file.path()), tags);
            assert_kept(&original, &after, What::Tags, "wider");
            assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", "wider");
        }
        Err(error) => {
            assert!(!error.to_string().trim().is_empty(), "no message");
            assert!(
                file.bytes() == original,
                "the refused write changed the file"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Criteria 1 to 4, 9 and 10: cover writes without room
// ---------------------------------------------------------------------------

/// Criteria 1 to 4 and 9 for a cover write, in each of the three no-room
/// cases.
#[test]
fn covers_that_do_not_fit_are_written_in_each_no_room_case() {
    let set = big_set();
    for (label, shape) in no_room_shapes() {
        let original = positions_file(shape);
        let file = Temp::new("covers.mka", &original);
        let tags = read(file.path());
        put(file.path(), &set, label);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, label);
        assert_eq!(read(file.path()), tags, "{label}: the tags");
        assert!(
            other_attachments(&after) == other_attachments(&original),
            "{label}: notes.txt changed or went"
        );
        assert_kept(&original, &after, What::Covers, label);
        assert_found_before_the_first_cluster(&after, id::ATTACHMENTS, "Attachments", label);
        if shape.size_len == 2 {
            let (_, segment) = header_and_segment(&after, label);
            assert!(
                segment.size_field(&after).len() > 2,
                "{label}: the segment size field was not made wider"
            );
        }
    }
}

/// Criterion 10 for covers (#1025, criterion 5): "What stays" after a cover
/// write that does not fit, in both layouts and with other attachments.
#[test]
fn a_cover_write_without_room_keeps_everything_else() {
    let set = big_set();
    for (label, rich) in tight_rich() {
        let file = Temp::new("rich-covers.mka", &rich.bytes);
        put(file.path(), &set, label);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, label);
        assert_cover_write_kept(&rich.bytes, &after, label);
        assert_positions_kept(&rich.bytes, &after, label);
        assert_found_before_the_first_cluster(&after, id::ATTACHMENTS, "Attachments", label);
    }
}

/// New covers in a file without attachments: no room before the clusters,
/// and no `SeekHead`, or one with no room for a new entry.
#[test]
fn new_covers_in_a_file_without_room_are_written() {
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        positions_tags(),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let set = big_set();
    for (label, targets) in [
        ("no seek head", &[][..]),
        (
            "full seek head",
            &[id::INFO, id::TRACKS, id::TAGS, id::CUES][..],
        ),
    ] {
        let original = mka(&segment_children(&children, targets, &CUE_TIMES));
        let file = Temp::new("new-covers.mka", &original);
        put(file.path(), &set, label);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, label);
        assert_cover_write_kept(&original, &after, label);
        assert_positions_kept(&original, &after, label);
        assert_found_before_the_first_cluster(&after, id::ATTACHMENTS, "Attachments", label);
    }
}

/// A cover write and a tag write one after the other on a file without
/// room keep each other's data (#1025, criterion 7).
#[test]
fn a_cover_write_and_a_tag_write_without_room_keep_each_others_data() {
    let set = big_set();
    for (label, shape) in [
        ("no seek head", NO_SEEK_HEAD),
        ("full seek head", FULL_SEEK_HEAD),
    ] {
        let original = positions_file(shape);
        let file = Temp::new("both.mka", &original);
        put(file.path(), &set, label);
        let written = edit(file.path(), label, grow);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &set, label);
        assert_eq!(read(file.path()), written, "{label}");
        assert!(
            other_attachments(&after) == other_attachments(&original),
            "{label}: notes.txt changed or went"
        );
        assert_positions_kept(&original, &after, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
        assert_found_before_the_first_cluster(&after, id::ATTACHMENTS, "Attachments", label);
    }
}

// ---------------------------------------------------------------------------
// Criterion 5: room for later growth
// ---------------------------------------------------------------------------

/// Criterion 5 for tags: after a write that had to make room, a second
/// write whose tags are up to 4 KiB larger does not move the audio again.
#[test]
fn a_second_tag_write_up_to_4_kib_larger_does_not_move_the_audio() {
    for (label, shape) in no_room_shapes() {
        let original = positions_file(shape);
        let file = Temp::new("second-tags.mka", &original);
        edit(file.path(), label, grow);
        let first = file.bytes();
        let comment = read(file.path())[&TagField::Comment].clone();
        let written = edit(file.path(), label, |tags| {
            tags.insert(TagField::Comment, format!("{comment}{}", "m".repeat(4000)));
        });
        let second = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        let growth = size_of_all(&second, id::TAGS, label) as i64
            - size_of_all(&first, id::TAGS, label) as i64;
        assert!(
            growth <= GROWTH as i64,
            "{label}: the test grew the tags by {growth} bytes, more than 4 KiB"
        );
        assert_eq!(
            cluster_starts(&first, label),
            cluster_starts(&second, label),
            "{label}: the second write moved the audio again"
        );
        assert_kept(&original, &second, What::Tags, label);
    }
}

/// Criterion 5 for covers: after a cover write that had to make room, a
/// second set whose attachments are up to 4 KiB larger does not move the
/// audio again.
#[test]
fn a_second_cover_write_up_to_4_kib_larger_does_not_move_the_audio() {
    for (label, shape) in no_room_shapes() {
        let original = positions_file(shape);
        let file = Temp::new("second-covers.mka", &original);
        put(file.path(), &big_set(), label);
        let first = file.bytes();
        let mut larger = big_set();
        larger[0].data = jpeg_of_len(60, 30_000 + 4000);
        put(file.path(), &larger, label);
        let second = file.bytes();
        assert_same_set(&covers(file.path()), &larger, label);
        let growth = size_of_all(&second, id::ATTACHMENTS, label) as i64
            - size_of_all(&first, id::ATTACHMENTS, label) as i64;
        assert!(
            growth <= GROWTH as i64,
            "{label}: the test grew the attachments by {growth} bytes, more than 4 KiB"
        );
        assert_eq!(
            cluster_starts(&first, label),
            cluster_starts(&second, label),
            "{label}: the second write moved the audio again"
        );
        assert_kept(&original, &second, What::Covers, label);
    }
}

// ---------------------------------------------------------------------------
// Criterion 6: a file with room is written as before
// ---------------------------------------------------------------------------

/// Criterion 6: a file that has room is written without moving the audio,
/// for tags and for covers (no regression of #1024 and #1025).
#[test]
fn a_file_with_room_is_written_without_moving_the_audio() {
    for (label, shape) in room_shapes() {
        let original = positions_file(shape);
        let starts = cluster_starts(&original, label);

        let file = Temp::new("room-tags.mka", &original);
        let written = edit(file.path(), label, grow);
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}: tags");
        assert_eq!(
            cluster_starts(&after, label),
            starts,
            "{label}: a tag write moved the audio"
        );
        assert_kept(&original, &after, What::Tags, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);

        let file = Temp::new("room-covers.mka", &original);
        put(file.path(), &big_set(), label);
        let after = file.bytes();
        assert_same_set(&covers(file.path()), &big_set(), label);
        assert_eq!(
            cluster_starts(&after, label),
            starts,
            "{label}: a cover write moved the audio"
        );
        assert_kept(&original, &after, What::Covers, label);
    }
    // The rich files of #1024 and #1025 have room after their SeekHead.
    for (label, rich) in [
        ("rich common", rich_common(false)),
        ("rich standard, unknown size", rich_standard(true)),
    ] {
        let starts = cluster_starts(&rich.bytes, label);
        let file = Temp::new("room-rich.mka", &rich.bytes);
        edit(file.path(), label, grow);
        assert_eq!(cluster_starts(&file.bytes(), label), starts, "{label}");
        put(file.path(), &big_set(), label);
        assert_eq!(cluster_starts(&file.bytes(), label), starts, "{label}");
    }
}

// ---------------------------------------------------------------------------
// Criterion 7: undo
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

/// Criterion 7 for tags: undo of a field write that moved the audio gives
/// back every field. The audio may stay where the write put it; every
/// position must still point right.
#[test]
fn undo_of_a_tag_write_that_moved_the_audio_gives_back_every_field() {
    for (label, shape) in no_room_shapes() {
        let dir = TempDir::new("undo-tags");
        let original = positions_file(shape);
        let path = dir.file("track.mka", &original);
        let before = read(&path);
        let plan = field_plan(
            &path,
            vec![
                change(&before, TagField::Artist, Some("New Artist")),
                change(&before, TagField::Album, None),
                change(&before, TagField::Comment, Some(&"u".repeat(24_000))),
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
        assert!(!applied.contains_key(&TagField::Album), "{label}");

        Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        let undone = std::fs::read(&path).unwrap();
        assert_eq!(read(&path), before, "{label}: undone");
        assert_kept(&original, &undone, What::Tags, &format!("{label}, undone"));
        assert_found_before_the_first_cluster(&undone, id::TAGS, "Tags", label);
        assert!(journal.batches().unwrap().is_empty(), "{label}");
    }
    for (label, rich) in tight_rich() {
        let dir = TempDir::new("undo-rich-tags");
        let path = dir.file("track.mka", &rich.bytes);
        let before = read(&path);
        let plan = field_plan(
            &path,
            vec![
                change(&before, TagField::Title, Some("A Brand New Title")),
                change(&before, TagField::Year, None),
                change(&before, TagField::Comment, Some(&"u".repeat(24_000))),
            ],
        );
        let mut journal = VecJournal::new();
        let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        let undone = std::fs::read(&path).unwrap();
        assert_eq!(read(&path), before, "{label}: undone");
        assert_all_kept(&rich.bytes, &undone, &rich.kept_simples, label);
        assert_positions_kept(&rich.bytes, &undone, label);
    }
}

/// Criterion 7 for covers: undo of a cover write that moved the audio gives
/// back the covers as they were, and the tags stay.
#[test]
fn undo_of_a_cover_write_that_moved_the_audio_gives_back_the_covers() {
    for (label, shape) in no_room_shapes() {
        let dir = TempDir::new("undo-covers");
        let original = positions_file(shape);
        let path = dir.file("track.mka", &original);
        let before = covers(&path);
        let tags = read(&path);
        let plan = cover_plan(&path, before.clone(), big_set());
        let mut journal = VecJournal::new();
        let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        assert_same_set(&covers(&path), &big_set(), label);

        Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        let undone = std::fs::read(&path).unwrap();
        assert_same_set(&covers(&path), &before, &format!("{label}, undone"));
        assert_eq!(read(&path), tags, "{label}: the tags");
        assert!(
            other_attachments(&undone) == other_attachments(&original),
            "{label}: notes.txt changed or went"
        );
        assert_kept(
            &original,
            &undone,
            What::Covers,
            &format!("{label}, undone"),
        );
        assert_found_before_the_first_cluster(&undone, id::ATTACHMENTS, "Attachments", label);
        assert!(journal.batches().unwrap().is_empty(), "{label}");
    }
    for (label, rich) in tight_rich() {
        let dir = TempDir::new("undo-rich-covers");
        let path = dir.file("track.mka", &rich.bytes);
        let before = covers(&path);
        let plan = cover_plan(&path, before.clone(), big_set());
        let mut journal = VecJournal::new();
        let batch = Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0))
            .unwrap_or_else(|error| panic!("{label}: undo: {error}"));
        let undone = std::fs::read(&path).unwrap();
        assert_same_set(&covers(&path), &before, &format!("{label}, undone"));
        assert_cover_write_kept(&rich.bytes, &undone, label);
        assert_positions_kept(&rich.bytes, &undone, label);
    }
}

/// Criterion 7 through the functions undo uses: a snapshot of the Matroska
/// block taken before a write that moved the audio puts the fields back,
/// and `restore_covers` puts the covers back.
#[test]
fn the_undo_functions_put_back_what_a_write_that_moved_the_audio_changed() {
    for (label, shape) in no_room_shapes() {
        let original = positions_file(shape);
        let file = Temp::new("dump.mka", &original);
        let before = read(file.path());
        let dump = TagEngine::dump_matroska(file.path())
            .unwrap()
            .expect("the file has a block");
        edit(file.path(), label, grow);
        TagEngine::restore_matroska_bytes(file.path(), &dump)
            .unwrap_or_else(|error| panic!("{label}: restore: {error}"));
        assert_eq!(read(file.path()), before, "{label}: restored");
        assert_kept(&original, &file.bytes(), What::Tags, label);

        let file = Temp::new("restore-covers.mka", &original);
        let before = covers(file.path());
        put(file.path(), &big_set(), label);
        TagEngine::restore_covers(file.path(), &before)
            .unwrap_or_else(|error| panic!("{label}: restore covers: {error}"));
        assert_same_set(&covers(file.path()), &before, &format!("{label}, restored"));
        assert_kept(&original, &file.bytes(), What::Covers, label);
    }
}

/// A batch over files without room whose last file is not written: the
/// files before it, whose audio moved, are put back (#441) with their
/// fields; the last one is not touched.
#[test]
fn a_batch_that_fails_after_moving_the_audio_puts_every_file_back() {
    let dir = TempDir::new("batch-fails");
    let a = dir.file("a.mka", &positions_file(NO_SEEK_HEAD));
    let b = dir.file("b.mka", &positions_file(FULL_SEEK_HEAD));
    // A Tags element inside a cluster: a file the writer does not take
    // (#1024, criterion 6).
    let mut children = vec![info_with_crc(Some("Song Title")), tracks_with_crc()];
    children.push(positions_tags());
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
    let damaged = mka(&children);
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
                    change(tags, TagField::Comment, Some(&"b".repeat(24_000))),
                ],
                ..FileChange::default()
            })
            .collect(),
        ..ChangePlan::default()
    };
    // Before each step: whether a file before the damaged one was written,
    // so the rollback has a write without room to put back.
    let mut written = false;
    let mut journal = VecJournal::new();
    let result = Executor::apply_with(
        &plan,
        &mut journal,
        std::slice::from_ref(&dir.0),
        &mut |_| {
            for (path, _, bytes) in &before[..2] {
                let now = std::fs::read(path).unwrap();
                if now != *bytes {
                    written = true;
                }
            }
        },
        &std::sync::atomic::AtomicBool::new(false),
    );
    assert!(result.is_err(), "the batch went through");
    assert!(
        written,
        "no file before the damaged one was written: {result:?}"
    );
    for (path, tags, bytes) in &before[..2] {
        let label = path.display().to_string();
        assert_eq!(&read(path), tags, "{label}");
        assert_kept(bytes, &std::fs::read(path).unwrap(), What::Tags, &label);
    }
    assert!(
        std::fs::read(&c).unwrap() == damaged,
        "the damaged file changed"
    );
    assert!(journal.batches().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Criterion 8: refused writes
// ---------------------------------------------------------------------------

/// Criterion 8: a write to a file without room that is refused for another
/// reason leaves the file byte for byte, with a message. A tag write and a
/// cover write to a file the writer does not take, and a cover set that
/// would not read back (#1025).
#[test]
fn a_refused_write_to_a_file_without_room_leaves_it_byte_for_byte() {
    // Tags inside a cluster besides the real ones, no room, no SeekHead.
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        positions_attachments(),
        positions_tags(),
    ];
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
    let damaged = mka(&children);
    let file = Temp::new("refused.mka", &damaged);
    let mut tags = TagEngine::read(file.path())
        .map(|f| f.tags)
        .unwrap_or_default();
    grow(&mut tags);
    let result = write(file.path(), &tags);
    assert!(result.is_err(), "the tag write went through");
    assert!(!result.unwrap_err().to_string().trim().is_empty());
    assert!(
        file.bytes() == damaged,
        "the refused tag write changed the file"
    );
    let result = TagEngine::write_covers(file.path(), &big_set());
    assert!(result.is_err(), "the cover write went through");
    assert!(!result.unwrap_err().to_string().trim().is_empty());
    assert!(
        file.bytes() == damaged,
        "the refused cover write changed the file"
    );

    for (label, shape) in no_room_shapes() {
        let original = positions_file(shape);
        let file = Temp::new("refused-set.mka", &original);
        let mut two_fronts = big_set();
        two_fronts.push(art(CoverKind::Front, "image/png", png_of_len(9, 9000), ""));
        let result = TagEngine::write_covers(file.path(), &two_fronts);
        assert!(result.is_err(), "{label}: two front covers went through");
        assert!(
            file.bytes() == original,
            "{label}: the refused cover write changed the file"
        );
    }
}

/// Criterion 8: a write to a file without room that cannot be written to
/// fails and leaves the file byte for byte.
#[cfg(unix)]
#[test]
fn a_write_to_a_read_only_file_without_room_leaves_it_byte_for_byte() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("read-only");
    let original = positions_file(NO_SEEK_HEAD);
    let path = dir.file("locked.mka", &original);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    // A user who can write anyway (root) cannot test this.
    let can_write = std::fs::OpenOptions::new().write(true).open(&path).is_ok();
    let results = if can_write {
        None
    } else {
        let mut tags = read(&path);
        grow(&mut tags);
        let tag_result = write(&path, &tags);
        let tag_bytes = std::fs::read(&path).unwrap();
        let cover_result = TagEngine::write_covers(&path, &big_set());
        Some((tag_result, tag_bytes, cover_result))
    };
    let after = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let Some((tag_result, tag_bytes, cover_result)) = results else {
        eprintln!("skipped: this user can write a read-only file");
        return;
    };
    assert!(tag_result.is_err(), "the tag write went through");
    assert!(tag_bytes == original, "the tag write changed the file");
    assert!(cover_result.is_err(), "the cover write went through");
    assert!(after == original, "the cover write changed the file");
}

// ---------------------------------------------------------------------------
// Known limit: the audio moves inside the file itself (#620)
// ---------------------------------------------------------------------------

/// "The audio is moved inside the file itself (#620), so the file keeps its
/// mode, owner and links": after a write that moves the audio the file has
/// its mode, a hard link to it sees the new tags, and no other file is made
/// or changed.
#[cfg(unix)]
#[test]
fn a_write_that_moves_the_audio_keeps_the_file_its_mode_and_its_links() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = TempDir::new("in-place");
    let original = positions_file(NO_SEEK_HEAD);
    let path = dir.file("track.mka", &original);
    let link = dir.0.join("link.mka");
    std::fs::hard_link(&path, &link).unwrap();
    let sibling = dir.file("other.mka", &original);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let inode = std::fs::metadata(&path).unwrap().ino();

    let written = edit(&path, "in place", grow);
    put(&path, &big_set(), "in place");
    let after = std::fs::read(&path).unwrap();
    assert_eq!(read(&path), written);
    assert!(
        std::fs::read(&link).unwrap() == after,
        "the hard link does not see the write"
    );
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(meta.ino(), inode, "the write replaced the file");
    assert_eq!(meta.permissions().mode() & 0o777, 0o640, "the mode changed");
    assert!(std::fs::read(&sibling).unwrap() == original);
    let mut names: Vec<String> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["link.mka", "other.mka", "track.mka"],
        "files made or left behind"
    );
}

// ---------------------------------------------------------------------------
// Cases from the review of #1028
// ---------------------------------------------------------------------------

/// A small cluster for [`short_position_file`]: its `Position` in exactly 2
/// bytes, its timestamp and a block of 16 bytes of audio.
fn short_position_cluster(n: usize, position: u64) -> Vec<u8> {
    let mut block = vec![0x81, 0x00, 0x00, 0x80];
    block.extend(audio_bytes(20 + n as u8, 16));
    master(
        id::CLUSTER,
        &[
            uint_wide(more_id::CLUSTER_POSITION, position, 2),
            uint(id::TIMESTAMP, n as u64 * 1000),
            el(id::SIMPLE_BLOCK, &block),
        ],
    )
}

/// A file without a `SeekHead` and without free space: `Info`, `Tracks`,
/// `Attachments` with one picture named `a.jpg` with a 1-byte `FileUID`
/// right before two clusters, then `Cues` with their positions in the fewest
/// bytes. Each cluster states its `Position` in 2 bytes, and the second one
/// is at 65,535, the largest value 2 bytes hold: any move of the audio
/// pushes a `Position` past what its 2 bytes hold.
fn short_position_file() -> Vec<u8> {
    let head = || vec![info_with_crc(Some("Song Title")), tracks_with_crc()];
    let attachments = |len: usize| {
        master_with_crc(
            id::ATTACHMENTS,
            &[attached_file(
                "a.jpg",
                "image/jpeg",
                7,
                &jpeg_of_len(9, len),
            )],
        )
    };
    let first_len = short_position_cluster(0, 0).len() as u64;
    let first_at = 65_535 - first_len;
    let mut len = 60_000usize;
    for _ in 0..16 {
        let at = (head().iter().map(Vec::len).sum::<usize>() + attachments(len).len()) as u64;
        if at == first_at {
            break;
        }
        len = (len as i64 + first_at as i64 - at as i64) as usize;
    }
    let mut children = head();
    children.push(attachments(len));
    let positions = [first_at, first_at + first_len];
    children.push(short_position_cluster(0, positions[0]));
    children.push(short_position_cluster(1, positions[1]));
    let points: Vec<Vec<u8>> = positions
        .iter()
        .enumerate()
        .map(|(n, position)| {
            master(
                id::CUE_POINT,
                &[
                    uint(id::CUE_TIME, n as u64 * 1000),
                    master(
                        id::CUE_TRACK_POSITIONS,
                        &[
                            uint(id::CUE_TRACK, 1),
                            uint(id::CUE_CLUSTER_POSITION, *position),
                        ],
                    ),
                ],
            )
        })
        .collect();
    children.push(master(id::CUES, &points));
    let file = mka(&children);
    // The fixture itself: the clusters are where their Position says, the
    // second one at 65,535, and the cues point at them.
    let (_, segment) = header_and_segment(&file, "fixture");
    let clusters = segment.all(id::CLUSTER);
    assert_eq!(clusters.len(), 2, "fixture");
    assert_eq!((clusters[1].start - segment.data) as u64, 65_535, "fixture");
    for cluster in clusters {
        let position = cluster.first(more_id::CLUSTER_POSITION).unwrap();
        assert_eq!(position.uint(&file), (cluster.start - segment.data) as u64);
    }
    assert_eq!(
        cue_targets(&file, &segment),
        vec![(0, Some(0)), (1000, Some(1))],
        "fixture"
    );
    file
}

/// Every cluster `Position` of the file is stated in `len` bytes.
fn assert_positions_of_len(file: &[u8], len: usize, label: &str) {
    let segment = segment_of(file, label);
    for cluster in segment.all(id::CLUSTER) {
        if let Some(position) = cluster.first(more_id::CLUSTER_POSITION) {
            assert_eq!(
                position.end - position.data,
                len,
                "{label}: the Position of the cluster at {} changed its length",
                cluster.start
            );
        }
    }
}

/// Clarification of criteria 3 and 8 on #1028: a cluster `Position` keeps
/// its length, and a write that would move it past what that length holds
/// is refused and leaves the file byte for byte. A tag write and a cover
/// write that both need room the file does not have.
#[test]
fn a_write_that_would_push_a_cluster_position_past_its_length_is_refused() {
    let original = short_position_file();
    let file = Temp::new("short-position.mka", &original);
    let mut tags = read(file.path());
    tags.insert(TagField::Artist, "Artist".to_string());
    tags.insert(TagField::Comment, "c".repeat(3000));
    let result = write(file.path(), &tags);
    let error = result.expect_err("the tag write went through");
    assert!(!error.to_string().trim().is_empty(), "no message");
    assert!(
        file.bytes() == original,
        "the refused tag write changed the file"
    );

    let result = TagEngine::write_covers(file.path(), &big_set());
    let error = result.expect_err("the cover write went through");
    assert!(!error.to_string().trim().is_empty(), "no message");
    assert!(
        file.bytes() == original,
        "the refused cover write changed the file"
    );
}

/// Criteria 7 and 8 together, from the review: a cover write that makes the
/// covers smaller fits where they are, but its undo puts back the old
/// picture under a name and a `FileUID` of the writer's own, which may need
/// more room than the old ones had, and making that room would push a
/// cluster `Position` past its 2 bytes. "A write whose undo cannot be done
/// must never go through": either the write is refused and the file stays
/// byte for byte, or the write and its undo both go through and read back.
/// Through `write_covers` and `restore_covers`, and through the executor.
#[test]
fn a_smaller_cover_goes_through_only_when_its_undo_can_be_done() {
    let original = short_position_file();
    let smaller = vec![art(CoverKind::Front, "image/jpeg", jpeg_of_len(1, 500), "")];

    let file = Temp::new("smaller-cover.mka", &original);
    let before = covers(file.path());
    assert_eq!(before.len(), 1, "the fixture has one cover");
    assert_eq!(before[0].kind, CoverKind::Front, "a.jpg reads as the front");
    match TagEngine::write_covers(file.path(), &smaller) {
        Err(error) => {
            assert!(!error.to_string().trim().is_empty(), "no message");
            assert!(
                file.bytes() == original,
                "the refused write changed the file"
            );
        }
        Ok(()) => {
            assert_same_set(&covers(file.path()), &smaller, "smaller");
            TagEngine::restore_covers(file.path(), &before).unwrap_or_else(|error| {
                panic!("the write went through, but its undo cannot be done: {error}")
            });
            let after = file.bytes();
            assert_same_set(&covers(file.path()), &before, "restored");
            assert_kept(&original, &after, What::Covers, "restored");
            assert_positions_of_len(&after, 2, "restored");
        }
    }

    let dir = TempDir::new("smaller-cover-undo");
    let path = dir.file("track.mka", &original);
    let plan = cover_plan(&path, before.clone(), smaller.clone());
    let mut journal = VecJournal::new();
    match Executor::apply(&plan, &mut journal, std::slice::from_ref(&dir.0)) {
        Err(_) => {
            assert!(
                std::fs::read(&path).unwrap() == original,
                "the refused apply changed the file"
            );
            assert!(journal.batches().unwrap().is_empty());
        }
        Ok(batch) => {
            assert_same_set(&covers(&path), &smaller, "applied");
            Executor::undo(&mut journal, batch.id, std::slice::from_ref(&dir.0)).unwrap_or_else(
                |error| panic!("the apply went through, but its undo cannot be done: {error}"),
            );
            let after = std::fs::read(&path).unwrap();
            assert_same_set(&covers(&path), &before, "undone");
            assert_kept(&original, &after, What::Covers, "undone");
            assert_positions_of_len(&after, 2, "undone");
        }
    }
}

/// Criterion 1, from the review: a file without a `SeekHead` whose `Info`
/// has a `Title` and a `Void` of 40 bytes after it, then the clusters. One
/// write changes the title so that it still fits the `Void` and adds an
/// artist (and, the second time, a comment of 3000 bytes): new `Tags` must
/// be made room for. It goes through, and every field reads back.
#[test]
fn a_title_that_fits_its_void_and_new_tags_are_written_in_one_write() {
    let mut children = vec![
        tracks_with_crc(),
        info_with_crc(Some("Song Title")),
        void_of_total_len(40),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let original = mka(&segment_children(&children, &[], &CUE_TIMES));
    for (label, comment) in [("an artist", None), ("an artist and a comment", Some(3000))] {
        let file = Temp::new("title-and-tags.mka", &original);
        let written = edit(file.path(), label, |tags| {
            tags.insert(TagField::Title, "Song Title, Longer".to_string());
            tags.insert(TagField::Artist, "New Artist".to_string());
            if let Some(len) = comment {
                tags.insert(TagField::Comment, "c".repeat(len));
            }
        });
        let after = file.bytes();
        let back = read(file.path());
        assert_eq!(back, written, "{label}");
        assert_eq!(
            back.get(&TagField::Title).map(String::as_str),
            Some("Song Title, Longer"),
            "{label}"
        );
        assert_eq!(
            back.get(&TagField::Artist).map(String::as_str),
            Some("New Artist"),
            "{label}"
        );
        assert_structure_kept(&original, &after, label);
        assert_positions_kept(&original, &after, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
    }
}

/// Criterion 4, from the review: the only `SeekHead` of the file stands
/// after the clusters, with a `Void` of 300 bytes after it, and the `Tags`
/// right before the clusters have no room to grow. A reader that stops at
/// the first cluster never sees that `SeekHead`, so after a write of a
/// comment of 3000 bytes the tags start before the first cluster, or a
/// `SeekHead` that starts before the first cluster points at them. With and
/// without a `Tags` entry in the late `SeekHead`.
#[test]
fn tags_named_only_by_a_seek_head_after_the_clusters_are_found_after_a_write() {
    let mut children = vec![
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::TAGS,
            &[tag(targets_empty(), &[simple("ARTIST", "Artist A")])],
        ),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let children = segment_children(&children, &[], &CUE_TIMES);
    for (label, named) in [
        (
            "with a Tags entry",
            &[id::INFO, id::TRACKS, id::TAGS, id::CUES][..],
        ),
        (
            "without a Tags entry",
            &[id::INFO, id::TRACKS, id::CUES][..],
        ),
    ] {
        let entries: Vec<(u32, u64)> = named
            .iter()
            .map(|element| {
                let wanted = id_bytes(*element);
                let mut at = 0u64;
                for child in &children {
                    if child.starts_with(&wanted) {
                        return (*element, at);
                    }
                    at += child.len() as u64;
                }
                panic!("no child {element:#x}");
            })
            .collect();
        let mut all = children.clone();
        all.push(seek_head(&entries));
        all.push(void_of_total_len(300));
        let original = mka(&all);
        let (_, segment) = header_and_segment(&original, "fixture");
        assert_seeks(&original, &segment, "fixture");

        let file = Temp::new("late-seek-head.mka", &original);
        let written = edit(file.path(), label, |tags| {
            tags.insert(TagField::Comment, "c".repeat(3000));
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert_structure_kept(&original, &after, label);
        assert_positions_kept(&original, &after, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
    }
}

/// Clarification of criterion 3 on #1028: positions in the `SeekHead` and
/// the `Cues` that need more bytes after the move get them. The positions
/// are in the fewest bytes, and the clusters move past 65,535, so 2 bytes no
/// longer hold their positions. The write goes through and every position
/// points at the same element. (The cluster `Position`s of this file are 8
/// bytes long and do not need more.)
#[test]
fn positions_in_the_seek_head_and_the_cues_get_more_bytes_when_they_need_them() {
    for (label, shape) in [
        (
            "full seek head",
            Shape {
                wide: false,
                ..FULL_SEEK_HEAD
            },
        ),
        (
            "no seek head",
            Shape {
                wide: false,
                ..NO_SEEK_HEAD
            },
        ),
    ] {
        let original = positions_file(shape);
        let file = Temp::new("wider-strict.mka", &original);
        let written = edit(file.path(), label, |tags| {
            tags.insert(TagField::Comment, "w".repeat(70_000));
        });
        let after = file.bytes();
        assert_eq!(read(file.path()), written, "{label}");
        assert!(
            cluster_starts(&after, label)[0] > 65_535,
            "{label}: the test meant the clusters to move past 65,535"
        );
        assert_kept(&original, &after, What::Tags, label);
        assert_found_before_the_first_cluster(&after, id::TAGS, "Tags", label);
    }
}

/// A file with a front `SeekHead` that has no `Void` after it and names
/// `Info`, `Attachments`, `Tracks` and `Cues` with every `SeekPosition` in
/// the fewest bytes (the one of `Attachments` in 1 byte when they come
/// right after `Info`). Then `Info`, `Attachments` with one picture named
/// `a.jpg` of about 200 bytes and a 1-byte `FileUID`, `Tracks`, a `Void` of
/// about 64,800 bytes, two clusters that state their `Position` in 2 bytes,
/// and `Cues`. With `after`, the `Attachments` stand after the clusters
/// instead, before the `Cues`. The `Void` is sized so that the second
/// cluster is at 65,535: any move of the audio pushes its `Position` past
/// its 2 bytes.
fn front_seek_head_short_position_file(after: bool) -> Vec<u8> {
    #[derive(Clone, Copy, PartialEq)]
    enum Part {
        SeekHead,
        Info,
        Attachments,
        Tracks,
        Void,
        Cluster(usize),
        Cues,
    }
    let parts: Vec<Part> = if after {
        vec![
            Part::SeekHead,
            Part::Info,
            Part::Tracks,
            Part::Void,
            Part::Cluster(0),
            Part::Cluster(1),
            Part::Attachments,
            Part::Cues,
        ]
    } else {
        vec![
            Part::SeekHead,
            Part::Info,
            Part::Attachments,
            Part::Tracks,
            Part::Void,
            Part::Cluster(0),
            Part::Cluster(1),
            Part::Cues,
        ]
    };
    let build = |void_len: usize| {
        settle(|starts: &[usize]| {
            let start_of = |part: Part| -> u64 {
                parts
                    .iter()
                    .position(|p| *p == part)
                    .and_then(|index| starts.get(index))
                    .map_or(0, |at| *at as u64)
            };
            parts
                .iter()
                .map(|part| match *part {
                    Part::SeekHead => {
                        let seeks: Vec<Vec<u8>> = [
                            (id::INFO, Part::Info),
                            (id::ATTACHMENTS, Part::Attachments),
                            (id::TRACKS, Part::Tracks),
                            (id::CUES, Part::Cues),
                        ]
                        .iter()
                        .map(|(element, part)| {
                            master(
                                id::SEEK,
                                &[
                                    el(id::SEEK_ID, &id_bytes(*element)),
                                    uint(id::SEEK_POSITION, start_of(*part)),
                                ],
                            )
                        })
                        .collect();
                        master(id::SEEK_HEAD, &seeks)
                    }
                    Part::Info => info_with_crc(Some("Song Title")),
                    Part::Attachments => master_with_crc(
                        id::ATTACHMENTS,
                        &[attached_file(
                            "a.jpg",
                            "image/jpeg",
                            7,
                            &jpeg_of_len(9, 200),
                        )],
                    ),
                    Part::Tracks => tracks_with_crc(),
                    Part::Void => void_of_total_len(void_len),
                    Part::Cluster(n) => short_position_cluster(n, start_of(Part::Cluster(n))),
                    Part::Cues => {
                        let points: Vec<Vec<u8>> = (0..2)
                            .map(|n| {
                                master(
                                    id::CUE_POINT,
                                    &[
                                        uint(id::CUE_TIME, n as u64 * 1000),
                                        master(
                                            id::CUE_TRACK_POSITIONS,
                                            &[
                                                uint(id::CUE_TRACK, 1),
                                                uint(
                                                    id::CUE_CLUSTER_POSITION,
                                                    start_of(Part::Cluster(n)),
                                                ),
                                            ],
                                        ),
                                    ],
                                )
                            })
                            .collect();
                        master(id::CUES, &points)
                    }
                })
                .collect::<Vec<Vec<u8>>>()
        })
    };
    let second = parts.iter().position(|p| *p == Part::Cluster(1)).unwrap();
    let mut void_len = 64_800usize;
    let mut children = build(void_len);
    for _ in 0..16 {
        let at: usize = children[..second].iter().map(Vec::len).sum();
        if at == 65_535 {
            break;
        }
        void_len = (void_len as i64 + 65_535 - at as i64) as usize;
        children = build(void_len);
    }
    let file = mka(&children);
    // The fixture itself.
    let (_, segment) = header_and_segment(&file, "fixture");
    assert_seeks(&file, &segment, "fixture");
    assert_crcs(&file, &segment, "fixture");
    let clusters = segment.all(id::CLUSTER);
    assert_eq!((clusters[1].start - segment.data) as u64, 65_535, "fixture");
    for cluster in &clusters {
        let position = cluster.first(more_id::CLUSTER_POSITION).unwrap();
        assert_eq!(position.end - position.data, 2, "fixture");
        assert_eq!(position.uint(&file), (cluster.start - segment.data) as u64);
    }
    assert_eq!(
        cue_targets(&file, &segment),
        vec![(0, Some(0)), (1000, Some(1))],
        "fixture"
    );
    if !after {
        let entry = segment.all(id::SEEK_HEAD)[0]
            .all(id::SEEK)
            .into_iter()
            .find(|seek| {
                seek.first(id::SEEK_ID)
                    .is_some_and(|n| n.uint(&file) == u64::from(id::ATTACHMENTS))
            })
            .unwrap()
            .first(id::SEEK_POSITION)
            .unwrap()
            .clone();
        assert_eq!(entry.end - entry.data, 1, "fixture: a 1-byte SeekPosition");
    }
    file
}

/// Criteria 7 and 8 together, from the review: a smaller cover in a file
/// with a front `SeekHead` that has no room and names the `Attachments` in a
/// short `SeekPosition`, a big `Void` before the clusters, and clusters whose
/// 2-byte `Position` cannot move. The undo puts back the old picture under
/// a name and a `FileUID` of the writer's own. "A write whose undo cannot be
/// done must never go through": either `write_covers` is refused and the
/// file stays byte for byte, or the write and `restore_covers` of the old
/// covers both go through and read back. The `Attachments` before the
/// clusters, and after them.
#[test]
fn a_smaller_cover_behind_a_full_front_seek_head_goes_through_only_when_its_undo_can_be_done() {
    let smaller = vec![art(CoverKind::Front, "image/jpeg", jpeg_of_len(1, 100), "")];
    for (label, after) in [
        ("attachments before the clusters", false),
        ("attachments after the clusters", true),
    ] {
        let original = front_seek_head_short_position_file(after);
        let file = Temp::new("front-seek-head.mka", &original);
        let before = covers(file.path());
        assert_eq!(before.len(), 1, "{label}: the fixture has one cover");
        assert_eq!(
            before[0].kind,
            CoverKind::Front,
            "{label}: a.jpg is the front"
        );
        match TagEngine::write_covers(file.path(), &smaller) {
            Err(error) => {
                assert!(!error.to_string().trim().is_empty(), "{label}: no message");
                assert!(
                    file.bytes() == original,
                    "{label}: the refused write changed the file"
                );
            }
            Ok(()) => {
                assert_same_set(&covers(file.path()), &smaller, label);
                TagEngine::restore_covers(file.path(), &before).unwrap_or_else(|error| {
                    panic!("{label}: the write went through, but its undo cannot be done: {error}")
                });
                let restored = file.bytes();
                let label = format!("{label}, restored");
                assert_same_set(&covers(file.path()), &before, &label);
                assert_kept(&original, &restored, What::Covers, &label);
                assert_positions_of_len(&restored, 2, &label);
                assert_found_before_the_first_cluster(
                    &restored,
                    id::ATTACHMENTS,
                    "Attachments",
                    &label,
                );
            }
        }
    }
}
