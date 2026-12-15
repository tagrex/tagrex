//! Damaged MKA files (#1023, criterion 4): element sizes past their parent or
//! past the end of the file, huge stated sizes, invalid IDs and sizes,
//! unknown sizes, deep nesting and odd numbers.
//!
//! Each read must give an error for that file or the part before the damage,
//! must not panic, must return quickly, and must not allocate more memory than
//! the size of the file. A test allocator measures the last one: every read
//! runs on a thread of its own, which counts its allocations, with the 2 MiB
//! stack Rust gives a new thread. A slack of 1 MiB is allowed for buffers.
//!
//! Every test first reads the intact file, so a reader that refuses every MKA
//! cannot pass them.

mod mka_fixture;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mka_fixture::*;
use tagrex_core::model::{CoverArt, TagEngine, TagField, TagMap};

const PREFIX: &str = "mka-damaged";

/// How long one read may take, in a debug build, before it counts as a hang.
const READ_LIMIT: Duration = Duration::from_secs(5);
/// How long the test waits for a read thread at all.
const HANG_LIMIT: Duration = Duration::from_secs(30);
/// Memory a read may use beyond the size of its file, for buffers.
const SLACK: usize = 1 << 20;

// ---------------------------------------------------------------------------
// The allocation counter and the panic flag
// ---------------------------------------------------------------------------

struct Counting;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
    static PANICKED: Cell<bool> = const { Cell::new(false) };
}

fn note_alloc(size: usize) {
    let _ = COUNTING.try_with(|counting| {
        if counting.get() {
            let _ = LARGEST.try_with(|largest| largest.set(largest.get().max(size)));
            let _ = LIVE.try_with(|live| {
                live.set(live.get() + size as isize);
                let _ = PEAK.try_with(|peak| peak.set(peak.get().max(live.get())));
            });
        }
    });
}

fn note_free(size: usize) {
    let _ = COUNTING.try_with(|counting| {
        if counting.get() {
            let _ = LIVE.try_with(|live| live.set(live.get() - size as isize));
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_alloc(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_alloc(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        note_free(layout.size());
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_free(layout.size());
        note_alloc(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Flag a panic on the thread it happens on, even one the read catches: a
/// caught panic is still a panic of the reader.
fn flag_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = PANICKED.try_with(|flag| flag.set(true));
            previous(info);
        }));
    });
}

/// What one read of a file did.
struct Outcome {
    tags: Result<TagMap, String>,
    covers: Result<Vec<CoverArt>, String>,
    /// The playing time in seconds from each read that gives one: the
    /// listing, `read_duration` and `read_audio_props`.
    seconds: Vec<(&'static str, Result<u64, String>)>,
    panicked: bool,
    largest: usize,
    peak: isize,
    elapsed: Duration,
}

/// Read the file `bytes` the way a listing does (tags, properties, blocks),
/// read its covers, its duration and its audio properties, on a thread of its
/// own with the default 2 MiB stack.
fn read_damaged(name: &str, bytes: &[u8]) -> Outcome {
    flag_panics();
    let path = write_temp(PREFIX, name, bytes);
    let (sender, receiver) = mpsc::channel();
    let thread_path = path.clone();
    std::thread::Builder::new()
        .name(format!("read {name}"))
        .stack_size(2 << 20)
        .spawn(move || {
            PANICKED.with(|flag| flag.set(false));
            LIVE.with(|live| live.set(0));
            PEAK.with(|peak| peak.set(0));
            LARGEST.with(|largest| largest.set(0));
            COUNTING.with(|counting| counting.set(true));
            let start = Instant::now();
            let (tags, listed) = match TagEngine::read_with_props(&thread_path) {
                Ok(read) => (Ok(read.file.tags), Ok(read.props.duration_secs)),
                Err(error) => (Err(error.to_string()), Err(error.to_string())),
            };
            let covers = TagEngine::read_covers(&thread_path).map_err(|error| error.to_string());
            let duration = TagEngine::read_duration(&thread_path)
                .map(|duration| duration.as_secs())
                .map_err(|error| error.to_string());
            let props = TagEngine::read_audio_props(&thread_path)
                .map(|props| props.duration_secs)
                .map_err(|error| error.to_string());
            let elapsed = start.elapsed();
            COUNTING.with(|counting| counting.set(false));
            let outcome = Outcome {
                tags,
                covers,
                seconds: vec![
                    ("read_with_props", listed),
                    ("read_duration", duration),
                    ("read_audio_props", props),
                ],
                panicked: PANICKED.with(Cell::get),
                largest: LARGEST.with(Cell::get),
                peak: PEAK.with(Cell::get),
                elapsed,
            };
            let _ = sender.send(outcome);
        })
        .unwrap();
    let outcome = receiver
        .recv_timeout(HANG_LIMIT)
        .unwrap_or_else(|_| panic!("{name}: the read did not return within {HANG_LIMIT:?}"));
    std::fs::remove_file(&path).ok();
    outcome
}

/// The read did not panic, took little time and little memory, and gave no
/// absurd playing time: an error or zero is fine, more than `u32::MAX`
/// seconds (136 years) is not.
fn assert_safe(name: &str, outcome: &Outcome, file_len: usize) {
    assert!(!outcome.panicked, "{name}: the read panicked");
    for (read, seconds) in &outcome.seconds {
        if let Ok(seconds) = seconds {
            assert!(
                *seconds <= u64::from(u32::MAX),
                "{name}: {read} gives {seconds} seconds"
            );
        }
    }
    assert!(
        outcome.elapsed < READ_LIMIT,
        "{name}: the read took {:?}",
        outcome.elapsed
    );
    let limit = 2 * file_len + SLACK;
    assert!(
        outcome.largest <= limit,
        "{name}: one allocation of {} bytes for a file of {file_len}",
        outcome.largest
    );
    assert!(
        outcome.peak <= limit as isize,
        "{name}: {} bytes in use at once for a file of {file_len}",
        outcome.peak
    );
}

// ---------------------------------------------------------------------------
// The intact file every damaged one is made from
// ---------------------------------------------------------------------------

/// The level 50 tag of the intact file.
fn album_tag() -> Vec<u8> {
    tag(
        targets_level(50),
        &[
            simple("TITLE", "The Album"),
            simple("ARTIST", "Album Artist"),
            simple("DATE_RELEASED", "2019"),
        ],
    )
}

/// The `SimpleTag`s of the level 30 tag of the intact file.
fn track_simples() -> Vec<Vec<u8>> {
    vec![
        simple("TITLE", "Track Title"),
        simple("ARTIST", "Track Artist"),
        simple("PART_NUMBER", "3"),
        simple("MOOD", "Calm"),
    ]
}

/// The body of the level 30 tag of the intact file.
fn track_tag_body() -> Vec<u8> {
    let mut children = vec![targets_level(30)];
    children.extend(track_simples());
    children.concat()
}

fn cover_bytes() -> Vec<u8> {
    jpeg_bytes(3)
}

/// The elements of the intact segment, with `tags_element` as its Tags.
fn segment_with_tags(tags_element: Vec<u8>) -> Vec<Vec<u8>> {
    vec![
        info(Some("Info Title"), Some(2000.0)),
        tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
        tags_element,
        attachments(&[attached_file("cover.jpg", "image/jpeg", 1, &cover_bytes())]),
        cluster(1, 64),
    ]
}

/// The intact segment, with `tag30` as its level 30 tag.
fn segment_with_track_tag(tag30: Vec<u8>) -> Vec<Vec<u8>> {
    segment_with_tags(tags(&[album_tag(), tag30]))
}

fn intact() -> Vec<u8> {
    mka(&segment_with_track_tag(el(id::TAG, &track_tag_body())))
}

fn intact_tags() -> TagMap {
    [
        (TagField::Title, "Track Title"),
        (TagField::Artist, "Track Artist"),
        (TagField::Album, "The Album"),
        (TagField::AlbumArtist, "Album Artist"),
        (TagField::Year, "2019"),
        (TagField::TrackNumber, "3"),
        (TagField::Custom("MOOD".to_string()), "Calm"),
    ]
    .into_iter()
    .map(|(field, value)| (field, value.to_string()))
    .collect()
}

/// Every text the intact file states. A part read before the damage can put
/// a value in another field (with the level 30 tag gone, the file is in the
/// common layout), but it can only hold texts the file states whole.
fn intact_texts() -> BTreeSet<&'static str> {
    [
        "Info Title",
        "The Album",
        "Album Artist",
        "2019",
        "Track Title",
        "Track Artist",
        "3",
        "Calm",
    ]
    .into_iter()
    .collect()
}

/// The intact file reads in full. Without this every test below would pass
/// for a reader that refuses all MKA files.
fn assert_intact_reads() {
    let bytes = intact();
    let outcome = read_damaged("intact.mka", &bytes);
    assert_safe("intact.mka", &outcome, bytes.len());
    assert_eq!(outcome.tags.as_ref().ok(), Some(&intact_tags()));
    let covers = outcome.covers.expect("the intact file's covers read");
    assert_eq!(covers.len(), 1);
    assert_eq!(covers[0].data, cover_bytes());
}

/// `bytes` read safely, as an error or as part of the intact file.
fn assert_error_or_part(name: &str, bytes: &[u8]) {
    let outcome = read_damaged(name, bytes);
    assert_safe(name, &outcome, bytes.len());
    if let Ok(tags) = &outcome.tags {
        let texts = intact_texts();
        for (field, value) in tags {
            assert!(
                texts.contains(value.as_str()),
                "{name}: {field:?} reads {value:?}, which the file does not state whole"
            );
        }
    }
    if let Ok(covers) = &outcome.covers {
        for cover in covers {
            assert!(
                cover.data == cover_bytes(),
                "{name}: a cover of {} bytes that the file does not hold whole",
                cover.data.len()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Sizes past the parent or the end of the file
// ---------------------------------------------------------------------------

#[test]
fn a_file_cut_short_at_any_byte_reads_as_an_error_or_the_part_before_the_cut() {
    assert_intact_reads();
    let bytes = intact();
    for len in 0..bytes.len() {
        assert_error_or_part(&format!("cut-{len}.mka"), &bytes[..len]);
    }
}

#[test]
fn elements_that_run_past_their_parent_read_as_an_error_or_a_part() {
    assert_intact_reads();

    // The level 30 tag runs 40 bytes past the end of Tags, into Attachments.
    let body = track_tag_body();
    let tag30 = el_with_size(id::TAG, &size_vint(body.len() as u64 + 40), &body);
    assert_error_or_part("tag-past-tags.mka", &mka(&segment_with_track_tag(tag30)));

    // A SimpleTag runs 200 bytes past its Tag and the Tags.
    let mut children = vec![targets_level(30)];
    children.extend(track_simples().into_iter().take(3));
    let mood = [string(id::TAG_NAME, "MOOD"), string(id::TAG_STRING, "Calm")].concat();
    children.push(el_with_size(
        id::SIMPLE_TAG,
        &size_vint(mood.len() as u64 + 200),
        &mood,
    ));
    assert_error_or_part(
        "simple-past-tag.mka",
        &mka(&segment_with_track_tag(master(id::TAG, &children))),
    );

    // A TagString longer than its SimpleTag.
    let mut children = vec![targets_level(30)];
    children.extend(track_simples().into_iter().take(3));
    let mood = [
        string(id::TAG_NAME, "MOOD"),
        el_with_size(id::TAG_STRING, &size_vint(30), b"Calm"),
    ]
    .concat();
    children.push(el(id::SIMPLE_TAG, &mood));
    assert_error_or_part(
        "string-past-simple.mka",
        &mka(&segment_with_track_tag(master(id::TAG, &children))),
    );
}

#[test]
fn elements_that_run_past_the_end_of_the_file_read_as_an_error_or_a_part() {
    assert_intact_reads();

    // Tags is the last element and states 10 000 bytes more than there are.
    let tags_body = [album_tag(), el(id::TAG, &track_tag_body())].concat();
    let mut children = segment_with_tags(Vec::new());
    children.retain(|child| !child.is_empty());
    children.push(el_with_size(
        id::TAGS,
        &size_vint(tags_body.len() as u64 + 10_000),
        &tags_body,
    ));
    assert_error_or_part("tags-past-eof.mka", &mka(&children));

    // The segment states more than the file holds.
    let body = segment_with_track_tag(el(id::TAG, &track_tag_body())).concat();
    let mut file = ebml_header();
    file.extend(el_with_size(
        id::SEGMENT,
        &size_vint_of_len(body.len() as u64 + 5_000, 8),
        &body,
    ));
    assert_error_or_part("segment-past-eof.mka", &file);
}

// ---------------------------------------------------------------------------
// Huge stated sizes in small files
// ---------------------------------------------------------------------------

/// A copy of the intact file in which the element starting at `at` states
/// `size` in an 8-byte size field (the rest of the file is unchanged, so the
/// element now runs far past its parent and the file).
fn with_stated_size(file: &[u8], at: usize, size: u64) -> Vec<u8> {
    let id_len = id_bytes(read_id(&file[at..])).len();
    let size_at = at + id_len;
    let old_len = vint_len(file[size_at]);
    let mut out = file[..size_at].to_vec();
    out.extend(size_vint_of_len(size, 8));
    out.extend_from_slice(&file[size_at + old_len..]);
    out
}

/// The ID at the start of `bytes` (with its marker).
fn read_id(bytes: &[u8]) -> u32 {
    let len = vint_len(bytes[0]);
    bytes[..len]
        .iter()
        .fold(0u32, |id, byte| (id << 8) | u32::from(*byte))
}

/// The length of a variable-size integer from its first byte.
fn vint_len(first: u8) -> usize {
    first.leading_zeros() as usize + 1
}

#[test]
fn a_huge_stated_size_never_allocates_it() {
    assert_intact_reads();
    let file = intact();
    let cases = [
        ("segment", find_id(&file, id::SEGMENT), HUGE_SIZE),
        ("ebml-header", find_id(&file, id::EBML), HUGE_SIZE),
        ("info", find_id(&file, id::INFO), HUGE_SIZE),
        ("title", find_id(&file, id::TITLE), 1 << 31),
        ("tracks", find_id(&file, id::TRACKS), HUGE_SIZE),
        ("tags", find_id(&file, id::TAGS), HUGE_SIZE),
        ("tag", find_nth_id(&file, id::TAG, 1), HUGE_SIZE),
        (
            "simple-tag",
            find_nth_id(&file, id::SIMPLE_TAG, 5),
            HUGE_SIZE,
        ),
        (
            "tag-string",
            find_nth_id(&file, id::TAG_STRING, 6),
            HUGE_SIZE,
        ),
        (
            "tag-string-100mb",
            find_nth_id(&file, id::TAG_STRING, 6),
            100_000_000,
        ),
        ("tag-name", find_nth_id(&file, id::TAG_NAME, 6), 1 << 40),
        ("attachments", find_id(&file, id::ATTACHMENTS), HUGE_SIZE),
        ("file-data", find_id(&file, id::FILE_DATA), HUGE_SIZE),
        (
            "file-data-100mb",
            find_id(&file, id::FILE_DATA),
            100_000_000,
        ),
        ("cluster", find_id(&file, id::CLUSTER), HUGE_SIZE),
    ];
    for (name, at, size) in cases {
        let damaged = with_stated_size(&file, at, size);
        assert!(damaged.len() < 1_000, "{name}: the fixture grew");
        assert_error_or_part(&format!("huge-{name}.mka"), &damaged);
    }
}

#[test]
fn a_huge_codec_private_never_allocates_it() {
    assert_intact_reads();
    let entry = master(
        id::TRACK_ENTRY,
        &[
            uint(id::TRACK_NUMBER, 1),
            uint_wide(id::TRACK_UID, AUDIO_UID, 8),
            uint(id::TRACK_TYPE, 2),
            string(id::CODEC_ID, "A_FLAC"),
            el_with_size(id::CODEC_PRIVATE, &size_vint_of_len(1 << 40, 8), b"fLaC"),
        ],
    );
    let mut children = segment_with_track_tag(el(id::TAG, &track_tag_body()));
    children[1] = el_with_size(id::TRACKS, &size_vint(entry.len() as u64), &entry);
    assert_error_or_part("huge-codec-private.mka", &mka(&children));
}

// ---------------------------------------------------------------------------
// Invalid IDs and sizes, unknown sizes
// ---------------------------------------------------------------------------

/// The intact file with `junk` among the children of its level 30 tag, after
/// the title and before the other `SimpleTag`s.
fn with_junk_in_track_tag(junk: &[u8]) -> Vec<u8> {
    let mut simples = track_simples();
    let mut children = vec![targets_level(30), simples.remove(0), junk.to_vec()];
    children.extend(simples);
    mka(&segment_with_track_tag(master(id::TAG, &children)))
}

#[test]
fn invalid_ids_and_sizes_read_as_an_error_or_a_part() {
    assert_intact_reads();
    let cases: [(&str, &[u8]); 6] = [
        // No marker bit in the first byte: not a valid ID.
        ("id-zero", &[0x00, 0x00, 0x81, 0x41]),
        // An ID of all ones is reserved.
        ("id-all-ones", &[0xFF, 0x81, 0x41]),
        // A 5-byte ID, longer than the EBMLMaxIDLength of 4.
        ("id-five-bytes", &[0x08, 0x12, 0x34, 0x56, 0x78, 0x81, 0x41]),
        // A size with no marker bit in its first byte.
        ("size-zero", &[0x45, 0xA3, 0x00, 0x00, 0x41]),
        // A size field cut by the end of its parent.
        ("size-cut", &[0x45, 0xA3, 0x01]),
        // Only zeros.
        ("zeros", &[0x00; 12]),
    ];
    for (name, junk) in cases {
        assert_error_or_part(&format!("{name}.mka"), &with_junk_in_track_tag(junk));
    }
}

#[test]
fn unknown_sizes_where_the_specification_allows_none_read_as_an_error_or_a_part() {
    assert_intact_reads();

    let tags_body = [album_tag(), el(id::TAG, &track_tag_body())].concat();
    let unknown_tags = el_with_size(id::TAGS, &UNKNOWN_SIZE_8, &tags_body);
    assert_error_or_part("unknown-tags.mka", &mka(&segment_with_tags(unknown_tags)));

    let unknown_tag = el_with_size(id::TAG, &UNKNOWN_SIZE_1, &track_tag_body());
    assert_error_or_part(
        "unknown-tag.mka",
        &mka(&segment_with_track_tag(unknown_tag)),
    );

    let mut simple_unknown = vec![targets_level(30)];
    simple_unknown.extend(track_simples().into_iter().take(3));
    simple_unknown.push(el_with_size(
        id::SIMPLE_TAG,
        &UNKNOWN_SIZE_1,
        &[string(id::TAG_NAME, "MOOD"), string(id::TAG_STRING, "Calm")].concat(),
    ));
    assert_error_or_part(
        "unknown-simple-tag.mka",
        &mka(&segment_with_track_tag(master(id::TAG, &simple_unknown))),
    );

    // A string element of unknown size.
    let mut string_unknown = vec![targets_level(30)];
    string_unknown.extend(track_simples().into_iter().take(3));
    string_unknown.push(el(
        id::SIMPLE_TAG,
        &[
            string(id::TAG_NAME, "MOOD"),
            el_with_size(id::TAG_STRING, &UNKNOWN_SIZE_8, b"Calm"),
        ]
        .concat(),
    ));
    assert_error_or_part(
        "unknown-string.mka",
        &mka(&segment_with_track_tag(master(id::TAG, &string_unknown))),
    );

    let mut children = segment_with_track_tag(el(id::TAG, &track_tag_body()));
    let info_body = &children[0][find_id(&children[0], id::TIMESTAMP_SCALE)..];
    children[0] = el_with_size(id::INFO, &UNKNOWN_SIZE_8, info_body);
    assert_error_or_part("unknown-info.mka", &mka(&children));
}

#[test]
fn a_cluster_of_unknown_size_before_the_tags_reads_safely() {
    assert_intact_reads();
    // RFC 9559 allows a Cluster of unknown size; it ends at the next element
    // that cannot be its child.
    let mut block = vec![0x81, 0x00, 0x00, 0x80];
    block.extend([0u8; 64]);
    let cluster = el_with_size(
        id::CLUSTER,
        &UNKNOWN_SIZE_8,
        &[uint(id::TIMESTAMP, 0), el(id::SIMPLE_BLOCK, &block)].concat(),
    );
    let children = vec![
        info(Some("Info Title"), Some(2000.0)),
        tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
        cluster,
        tags(&[album_tag(), el(id::TAG, &track_tag_body())]),
    ];
    assert_error_or_part("unknown-cluster.mka", &mka_unknown_segment_size(&children));
}

// ---------------------------------------------------------------------------
// Deep nesting
// ---------------------------------------------------------------------------

/// `depth` elements of `element_id`, each the only child of the one before,
/// with 8-byte sizes.
fn nested(element_id: u32, depth: usize) -> Vec<u8> {
    let header = id_bytes(element_id).len() + 8;
    let mut out = Vec::with_capacity(depth * header);
    for level in 0..depth {
        let inner = (depth - level - 1) * header;
        out.extend(id_bytes(element_id));
        out.extend(size_vint_of_len(inner as u64, 8));
    }
    out
}

/// `depth` elements of `element_id`, each of unknown size and each the only
/// child of the one before.
fn nested_unknown(element_id: u32, depth: usize) -> Vec<u8> {
    let mut one = id_bytes(element_id);
    one.push(0xFF);
    one.repeat(depth)
}

#[test]
fn deeply_nested_elements_read_without_overflowing_the_stack() {
    assert_intact_reads();
    const DEPTH: usize = 100_000;

    // SimpleTags may nest; 100 000 of them, inside the level 30 tag.
    let mut children = vec![targets_level(30)];
    children.extend(track_simples());
    children.push(nested(id::SIMPLE_TAG, DEPTH));
    assert_error_or_part(
        "nested-simple-tags.mka",
        &mka(&segment_with_track_tag(master(id::TAG, &children))),
    );

    // Tags inside Tags, which the specification does not allow.
    let deep_tags = [
        album_tag(),
        el(id::TAG, &track_tag_body()),
        nested(id::TAG, DEPTH),
    ]
    .concat();
    assert_error_or_part(
        "nested-tags.mka",
        &mka(&segment_with_tags(el(id::TAGS, &deep_tags))),
    );

    // SimpleTags of unknown size, nested.
    let mut children = vec![targets_level(30)];
    children.extend(track_simples());
    let unknown = nested_unknown(id::SIMPLE_TAG, DEPTH);
    let tag30 = master(id::TAG, &children);
    let tags_body = [album_tag(), tag30].concat();
    let mut segment = segment_with_tags(el(id::TAGS, &tags_body));
    segment.push(unknown);
    assert_error_or_part("nested-unknown.mka", &mka_unknown_segment_size(&segment));

    // Segments inside the segment.
    let mut segment = segment_with_track_tag(el(id::TAG, &track_tag_body()));
    segment.push(nested(id::SEGMENT, DEPTH));
    assert_error_or_part("nested-segments.mka", &mka(&segment));
}

// ---------------------------------------------------------------------------
// Odd numbers
// ---------------------------------------------------------------------------

/// The intact file with `info_children` as its Info and `entry` as its track.
fn with_info_and_track(info_children: &[Vec<u8>], entry: Vec<u8>) -> Vec<u8> {
    let mut children = segment_with_track_tag(el(id::TAG, &track_tag_body()));
    children[0] = master(id::INFO, info_children);
    children[1] = tracks(&[entry]);
    mka(&children)
}

#[test]
fn odd_durations_and_scales_read_safely() {
    assert_intact_reads();
    let entry = audio_track(1, AUDIO_UID, 44_100.0, 2);
    let durations = [
        ("nan", f64::NAN),
        ("inf", f64::INFINITY),
        ("minus-inf", f64::NEG_INFINITY),
        ("negative", -1_000.0),
        ("zero", 0.0),
        ("tiny", 1e-9),
        ("huge", 1e300),
        ("max", f64::MAX),
    ];
    for (name, duration) in durations {
        let file = with_info_and_track(
            &[
                uint(id::TIMESTAMP_SCALE, 1_000_000),
                string(id::TITLE, "Info Title"),
                float64(id::DURATION, duration),
            ],
            entry.clone(),
        );
        assert_error_or_part(&format!("duration-{name}.mka"), &file);
    }
    for (name, scale) in [("scale-zero", 0u64), ("scale-max", u64::MAX)] {
        let file = with_info_and_track(
            &[
                uint(id::TIMESTAMP_SCALE, scale),
                string(id::TITLE, "Info Title"),
                float64(id::DURATION, 1e10),
            ],
            entry.clone(),
        );
        assert_error_or_part(&format!("{name}.mka"), &file);
    }
    // A float element must be 0, 4 or 8 bytes long.
    let file = with_info_and_track(
        &[
            uint(id::TIMESTAMP_SCALE, 1_000_000),
            string(id::TITLE, "Info Title"),
            el(id::DURATION, &[0x40, 0x8F, 0x40]),
        ],
        entry,
    );
    assert_error_or_part("duration-3-bytes.mka", &file);
}

#[test]
fn absurd_durations_give_a_sane_number_of_seconds_from_every_read() {
    assert_intact_reads();
    let entry = audio_track(1, AUDIO_UID, 44_100.0, 2);
    // Duration in units of the scale, and the scale in nanoseconds. Each
    // product is far past u32::MAX seconds, or not a number at all.
    let cases: [(&str, Vec<u8>, u64); 11] = [
        (
            "1e300-scale-1e12",
            float64(id::DURATION, 1e300),
            1_000_000_000_000,
        ),
        ("max-scale-max", float64(id::DURATION, f64::MAX), u64::MAX),
        ("1e300-scale-1", float64(id::DURATION, 1e300), 1),
        (
            "1e15-scale-1e12",
            float64(id::DURATION, 1e15),
            1_000_000_000_000,
        ),
        (
            "1.8e10-scale-1e9",
            float64(id::DURATION, 1.8e10),
            1_000_000_000,
        ),
        (
            "minus-1e300-scale-1e12",
            float64(id::DURATION, -1e300),
            1_000_000_000_000,
        ),
        (
            "nan-scale-1e12",
            float64(id::DURATION, f64::NAN),
            1_000_000_000_000,
        ),
        (
            "inf-scale-1e12",
            float64(id::DURATION, f64::INFINITY),
            1_000_000_000_000,
        ),
        (
            "subnormal-scale-max",
            float64(id::DURATION, 5e-324),
            u64::MAX,
        ),
        (
            "f32-max-scale-1e12",
            float32(id::DURATION, f32::MAX),
            1_000_000_000_000,
        ),
        (
            "f32-inf-scale-max",
            float32(id::DURATION, f32::INFINITY),
            u64::MAX,
        ),
    ];
    for (name, duration, scale) in cases {
        let file = with_info_and_track(
            &[
                uint(id::TIMESTAMP_SCALE, scale),
                string(id::TITLE, "Info Title"),
                duration,
            ],
            entry.clone(),
        );
        // assert_safe checks every read's seconds against u32::MAX.
        assert_error_or_part(&format!("absurd-{name}.mka"), &file);
    }
}

#[test]
fn odd_sample_rates_and_channel_counts_read_safely() {
    assert_intact_reads();
    let entry_with = |audio: &[Vec<u8>]| {
        master(
            id::TRACK_ENTRY,
            &[
                uint(id::TRACK_NUMBER, 1),
                uint_wide(id::TRACK_UID, AUDIO_UID, 8),
                uint(id::TRACK_TYPE, 2),
                string(id::CODEC_ID, "A_PCM/INT/LIT"),
                master(id::AUDIO, audio),
            ],
        )
    };
    let info_children = [
        uint(id::TIMESTAMP_SCALE, 1_000_000),
        string(id::TITLE, "Info Title"),
        float64(id::DURATION, 2_000.0),
    ];
    let rates = [
        ("nan", f64::NAN),
        ("inf", f64::INFINITY),
        ("negative", -44_100.0),
        ("zero", 0.0),
        ("huge", 1e300),
    ];
    for (name, rate) in rates {
        let file = with_info_and_track(
            &info_children,
            entry_with(&[float64(id::SAMPLING_FREQUENCY, rate), uint(id::CHANNELS, 2)]),
        );
        assert_error_or_part(&format!("rate-{name}.mka"), &file);
    }
    for (name, channels) in [
        ("zero", 0u64),
        ("255", 255),
        ("256", 256),
        ("max", u64::MAX),
    ] {
        let file = with_info_and_track(
            &info_children,
            entry_with(&[
                float64(id::SAMPLING_FREQUENCY, 44_100.0),
                uint(id::CHANNELS, channels),
            ]),
        );
        assert_error_or_part(&format!("channels-{name}.mka"), &file);
    }
    // An integer element longer than 8 bytes.
    let file = with_info_and_track(
        &info_children,
        entry_with(&[
            float64(id::SAMPLING_FREQUENCY, 44_100.0),
            el(id::CHANNELS, &[0x01; 12]),
        ]),
    );
    assert_error_or_part("channels-12-bytes.mka", &file);
}

// ---------------------------------------------------------------------------
// SeekHead entries that point inside other elements
// ---------------------------------------------------------------------------

/// How many elements nest in each other, and the filler at the bottom that
/// makes the outer one about 1 MB.
const NESTING: usize = 300;
const FILLER: usize = 768 << 10;

/// A file of a `SeekHead` with one entry of `target` for each start of a
/// `target` element in `nest`, then `Info`, `Tracks`, a `Cluster` and `nest`
/// itself as the last top-level element.
fn seek_into(nest: &[u8], target: u32) -> Vec<u8> {
    let needle = id_bytes(target);
    let starts: Vec<usize> = nest
        .windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle.as_slice())
        .map(|(at, _)| at)
        .collect();
    assert_eq!(starts.len(), NESTING, "the nest has {NESTING} levels");
    let middle = [
        info(Some("Info Title"), Some(2000.0)),
        tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
        cluster(1, 64),
    ]
    .concat();
    let head_len = seek_head(&[(target, 0u64); NESTING]).len();
    let nest_at = head_len + middle.len();
    let entries: Vec<(u32, u64)> = starts
        .iter()
        .map(|start| (target, (nest_at + start) as u64))
        .collect();
    mka(&[seek_head(&entries), middle, nest.to_vec()])
}

/// The bytes the values of a read hold together.
fn value_bytes(tags: &TagMap) -> usize {
    tags.values().map(String::len).sum()
}

#[test]
fn seek_head_entries_into_nested_tags_never_read_the_same_bytes_twice() {
    assert_intact_reads();
    // Each Tags holds the next one in the TagString of its COMMENT; the
    // SeekHead names every one of them as a Tags of the segment.
    let mut nest = tags(&[tag(
        targets_level(30),
        &[
            simple("TITLE", "Inner Title"),
            simple("FILLER", &"a".repeat(FILLER)),
        ],
    )]);
    for _ in 1..NESTING {
        nest = tags(&[tag(
            targets_level(30),
            &[master(
                id::SIMPLE_TAG,
                &[string(id::TAG_NAME, "COMMENT"), el(id::TAG_STRING, &nest)],
            )],
        )]);
    }
    let file = seek_into(&nest, id::TAGS);
    let name = "seek-nested-tags.mka";
    let outcome = read_damaged(name, &file);
    assert_safe(name, &outcome, file.len());
    if let Ok(tags) = &outcome.tags {
        assert!(
            value_bytes(tags) <= file.len(),
            "{name}: the values hold {} bytes, the file {}",
            value_bytes(tags),
            file.len()
        );
    }
}

#[test]
fn seek_head_entries_into_nested_attachments_never_read_a_cover_twice() {
    assert_intact_reads();
    // Each Attachments holds the next one as the FileData of a PNG named
    // cover.png; the SeekHead names every one of them.
    let mut innermost = png_bytes(7);
    innermost.extend(std::iter::repeat_n(0x61u8, FILLER));
    let mut nest = attachments(&[attached_file("cover.png", "image/png", 1, &innermost)]);
    for level in 1..NESTING {
        nest = attachments(&[attached_file(
            "cover.png",
            "image/png",
            level as u64 + 1,
            &nest,
        )]);
    }
    let file = seek_into(&nest, id::ATTACHMENTS);
    let name = "seek-nested-attachments.mka";
    let outcome = read_damaged(name, &file);
    assert_safe(name, &outcome, file.len());
    if let Ok(covers) = &outcome.covers {
        // The top level holds one attachment, so one cover at most.
        assert!(
            covers.len() <= 1,
            "{name}: {} covers from a file that holds one",
            covers.len()
        );
        let bytes: usize = covers.iter().map(|cover| cover.data.len()).sum();
        assert!(
            bytes <= file.len(),
            "{name}: the covers hold {bytes} bytes, the file {}",
            file.len()
        );
    }
    if let Ok(tags) = &outcome.tags {
        assert!(
            value_bytes(tags) <= file.len(),
            "{name}: the values hold {} bytes, the file {}",
            value_bytes(tags),
            file.len()
        );
    }
}

// ---------------------------------------------------------------------------
// Files from elsewhere and random damage
// ---------------------------------------------------------------------------

#[test]
fn the_matroska_file_that_closed_the_app_reads_safely_as_mka() {
    assert_intact_reads();
    // #956: 141 bytes whose first element states about 1.2e18 bytes.
    let bytes = include_bytes!("../../player/tests/fixtures/matroska-data-named-aac.aac");
    let outcome = read_damaged("issue-956.mka", bytes);
    assert_safe("issue-956.mka", &outcome, bytes.len());
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

#[test]
fn random_damage_never_panics_hangs_or_allocates_past_the_file() {
    assert_intact_reads();
    let original = intact();
    let mut rng = Rng(0x1023_4D4B_4100_0001);
    for round in 0..400 {
        let mut bytes = original.clone();
        match rng.below(4) {
            // Overwrite a few bytes.
            0 | 1 => {
                for _ in 0..=rng.below(4) {
                    let at = rng.below(bytes.len());
                    bytes[at] = rng.next() as u8;
                }
            }
            // Set a byte to a size or ID boundary value.
            2 => {
                let at = rng.below(bytes.len());
                bytes[at] = [0x00, 0x01, 0x7F, 0x80, 0xFF][rng.below(5)];
            }
            // Remove or insert a run of bytes.
            _ => {
                let at = rng.below(bytes.len());
                let len = 1 + rng.below(16);
                if rng.below(2) == 0 {
                    let end = (at + len).min(bytes.len());
                    bytes.drain(at..end);
                } else {
                    let fill = rng.next() as u8;
                    bytes.splice(at..at, std::iter::repeat_n(fill, len));
                }
            }
        }
        let name = format!("random-{round}.mka");
        let outcome = read_damaged(&name, &bytes);
        assert_safe(&name, &outcome, bytes.len());
    }
}
