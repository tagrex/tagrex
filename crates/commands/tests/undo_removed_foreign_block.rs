//! #1086: the undo of a removed ID3v2 or ID3v1 block in the formats where another
//! program put it and the tag library only reads it: ID3v2 in FLAC, Musepack and
//! Monkey's Audio, and ID3v1 in Musepack. The numbers in the names are the
//! acceptance criteria of the issue.
//!
//! The files are built from bytes. Every value of the foreign block differs from the
//! ones of the own tag of the format. The ID3v2 tag that comes back is taken apart
//! here by the ID3v2 standards, not through the app; its padding and its flags may
//! differ, because the issue asks for the frames and the revision.

mod audio_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;
#[cfg(unix)]
#[path = "../../core/tests/write_limit/mod.rs"]
mod write_limit;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use audio_harness::Format::*;
use audio_harness::*;
use lyrics_fixture::*;
use lyrics_harness::*;
use serde_json::json;
use tagrex_commands::{App, AppError, PlanDto, SettingsDto};
use tagrex_core::model::{
    CoverArt, Id3v2Revision, TagBlockContent, TagBlockKind, TagEngine, TagField, TagMap,
};
#[cfg(unix)]
use tagrex_core::plan::PlanError;
use undo_harness::*;

// ---------------------------------------------------------------------------
// The foreign blocks
// ---------------------------------------------------------------------------

/// One frame: its id and its body.
type Frame = (String, Vec<u8>);

/// How the ID3v2 tag is written around its frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Plain,
    /// 2,048 zero bytes after the frames, which is what a common encoder leaves.
    Padded,
    /// Unsynchronisation: of the whole tag in 2.2 and 2.3, of each frame in 2.4.
    Unsync,
    /// An extended header, in 2.3 and 2.4.
    Extended,
    /// A footer, in 2.4.
    Footer,
}

use Shape::*;

const SHAPES: [(u8, Shape); 10] = [
    (2, Plain),
    (2, Padded),
    (3, Plain),
    (3, Padded),
    (3, Unsync),
    (3, Extended),
    (4, Plain),
    (4, Unsync),
    (4, Extended),
    (4, Footer),
];

fn unsynchronise(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (n, byte) in data.iter().enumerate() {
        out.push(*byte);
        let next = data.get(n + 1);
        if *byte == 0xFF && next.is_none_or(|next| *next == 0 || *next >= 0xE0) {
            out.push(0);
        }
    }
    out
}

/// An ID3v2 tag of the minor `version` around `frames`.
fn id3v2(version: u8, shape: Shape, frames: &[Frame]) -> Vec<u8> {
    let mut content = Vec::new();
    for (id, body) in frames {
        content.extend(id.as_bytes());
        let body = match (version, shape) {
            (4, Unsync) => unsynchronise(body),
            _ => body.clone(),
        };
        let size = body.len() as u32;
        match version {
            2 => content.extend(&size.to_be_bytes()[1..]),
            3 => content.extend(size.to_be_bytes()),
            _ => content.extend(syncsafe(body.len())),
        }
        if version > 2 {
            content.extend([
                0,
                if (version, shape) == (4, Unsync) {
                    2
                } else {
                    0
                },
            ]);
        }
        content.extend(body);
    }
    let mut flags = 0;
    match shape {
        Plain => {}
        Padded => content.extend([0; 2048]),
        Unsync => {
            flags = 0x80;
            if version < 4 {
                content = unsynchronise(&content);
            }
        }
        Extended => {
            flags = 0x40;
            let header: &[u8] = match version {
                3 => &[0, 0, 0, 6, 0, 0, 0, 0, 0, 0],
                _ => &[0, 0, 0, 6, 1, 0],
            };
            content.splice(..0, header.iter().copied());
        }
        Footer => flags = 0x10,
    }
    let mut out = vec![b'I', b'D', b'3', version, 0, flags];
    out.extend(syncsafe(content.len()));
    out.extend(content);
    if shape == Footer {
        let mut footer = out[..10].to_vec();
        footer[..3].copy_from_slice(b"3DI");
        out.extend(footer);
    }
    out
}

/// The minor version and the frames of the ID3v2 tag at the start of `file`, and
/// the file after it.
fn split(file: &[u8]) -> (u8, Vec<Frame>, Vec<u8>) {
    let (tag, rest) = split_id3(file).unwrap();
    let tag = tag.expect("no ID3v2 tag at the start of the file");
    if tag[3] != 2 {
        let (version, frames) = id3_frames(file).unwrap().unwrap();
        let frames = frames.into_iter().map(|frame| (frame.id, frame.body));
        return (version, frames.collect(), rest);
    }
    assert_eq!(tag[5], 0, "no fixture of 2.2 has a flag");
    let mut content = &tag[10..];
    let mut frames = Vec::new();
    while content.len() >= 6 && content[0] != 0 {
        let id = String::from_utf8(content[..3].to_vec()).unwrap();
        let size = u32::from_be_bytes([0, content[3], content[4], content[5]]) as usize;
        frames.push((id, content[6..6 + size].to_vec()));
        content = &content[6 + size..];
    }
    (2, frames, rest)
}

/// A value in each kind of frame that the app shows, two images, and frames that it
/// does not show. The private frame has bytes that unsynchronisation changes.
fn foreign_frames(version: u8) -> Vec<Frame> {
    let png = mka_fixture::png_bytes(1);
    let jpeg = mka_fixture::jpeg_bytes(2);
    let comment = [
        vec![1],
        b"eng".to_vec(),
        utf16(""),
        vec![0, 0],
        utf16("Foreign note"),
    ]
    .concat();
    let private = b"another program\0\xFF\xE0\x01\xFF\x00\x02\xFF\xFF".to_vec();
    let object = b"\0application/octet-stream\0name\0what\0\xFF\xFBdata".to_vec();
    let year = if version == 4 { "TDRC" } else { "TYER" };
    let mut frames = vec![
        ("TT2", "TIT2", text_utf16("Чужое название")),
        ("TP1", "TPE1", text_utf16("Foreign artist")),
        ("TAL", "TALB", text_utf16("Foreign album")),
        ("TCO", "TCON", text_utf16("Jazz")),
        ("TYE", year, text_utf16("1987")),
        ("TRK", "TRCK", text_utf16("3/9")),
        ("COM", "COMM", comment),
        ("TXX", "TXXX", txxx_utf16("MOOD", "Foreign mood")),
        ("GEO", "GEOB", object),
        ("CNT", "PCNT", vec![0, 0, 1, 2]),
    ];
    if version == 2 {
        let image =
            |format: &[u8], kind: u8, data: &[u8]| [&[0], format, &[kind], b"\0", data].concat();
        frames.push(("PIC", "", image(b"PNG", 3, &png)));
        frames.push(("PIC", "", image(b"JPG", 4, &jpeg)));
    } else {
        let image =
            |mime: &[u8], kind: u8, data: &[u8]| [&[0], mime, &[0, kind], b"\0", data].concat();
        frames.push(("", "APIC", image(b"image/png", 3, &png)));
        frames.push(("", "APIC", image(b"image/jpeg", 4, &jpeg)));
        frames.push(("", "PRIV", private));
    }
    let id = |old: &str, new: &str| if version == 2 { old } else { new }.to_string();
    frames
        .into_iter()
        .map(|(old, new, body)| (id(old, new), body))
        .collect()
}

fn foreign_id3v2(version: u8, shape: Shape) -> Vec<u8> {
    id3v2(version, shape, &foreign_frames(version))
}

/// An ID3v1.1 tag with a value in each field, `pad` after each of them.
fn foreign_id3v1(pad: u8, genre: u8) -> Vec<u8> {
    let field = |text: &str, len: usize| {
        let mut field = cp1251(text);
        field.resize(len, pad);
        field
    };
    let fields = [
        b"TAG".to_vec(),
        field("Foreign title", 30),
        field("Foreign artist", 30),
        field("Foreign album", 30),
        field("1987", 4),
        field("Foreign note", 28),
        vec![0, 9, genre],
    ];
    fields.concat()
}

// ---------------------------------------------------------------------------
// The files and their state
// ---------------------------------------------------------------------------

const V2: &str = "id3v2";
const V1: &str = "id3v1";

/// The blocks of the issue: a format and the kind that it only reads.
const FOREIGN: [(Format, &str); 6] = [
    (Flac, V2),
    (Musepack7, V2),
    (Musepack8, V2),
    (MonkeysAudio, V2),
    (Musepack7, V1),
    (Musepack8, V1),
];

/// The formats that can have both blocks, and the app shows both.
const WITH_BOTH: [Format; 3] = [Musepack7, Musepack8, MonkeysAudio];

/// The own tag of the format, with other values than the foreign blocks.
fn own() -> Tags {
    Tags::by("Own artist")
}

fn with_blocks(format: Format, audio: &Audio, kinds: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    if kinds.contains(&V2) {
        bytes.extend(foreign_id3v2(3, Padded));
    }
    bytes.extend(file(format, audio, &own()));
    if kinds.contains(&V1) {
        bytes.extend(foreign_id3v1(b' ', 200));
    }
    bytes
}

/// What the app reads in a file: its fields, its images, its length and each of its
/// blocks.
#[derive(Debug, PartialEq)]
struct Seen {
    tags: TagMap,
    covers: Vec<CoverArt>,
    sound: String,
    list: String,
    blocks: Vec<Option<TagBlockContent>>,
    revision: Option<Id3v2Revision>,
}

fn seen(path: &Path) -> Seen {
    let read = TagEngine::read_with_props(path).unwrap();
    let kinds = [
        TagBlockKind::Id3v1,
        TagBlockKind::Id3v2,
        TagBlockKind::VorbisComments,
        TagBlockKind::Ape,
    ];
    Seen {
        tags: read.file.tags,
        covers: TagEngine::read_covers(path).unwrap(),
        sound: format!("{:?}", read.props),
        list: format!("{:?}", read.blocks),
        blocks: kinds
            .map(|kind| TagEngine::read_block(path, kind).unwrap())
            .into(),
        revision: TagEngine::id3v2_revision(path).unwrap(),
    }
}

fn bytes_of(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

/// The ids of all frames, and the frames that the app does not show with their
/// bodies, both in one order: the issue gives the frames none. The text of a frame
/// that the app shows can be written in another encoding.
fn frames_that_count(frames: &[Frame]) -> (Vec<String>, Vec<Frame>) {
    let mut ids: Vec<String> = frames.iter().map(|(id, _)| id.clone()).collect();
    ids.sort();
    let hidden = ["GEO", "GEOB", "CNT", "PCNT", "PRIV"];
    let mut hidden: Vec<Frame> = frames
        .iter()
        .filter(|(id, _)| hidden.contains(&id.as_str()))
        .cloned()
        .collect();
    hidden.sort();
    (ids, hidden)
}

/// The ID3v2 tag at the start is the one of `original`, in its revision and its
/// frames. Gives the rest of both files.
#[track_caller]
fn assert_id3v2_back(now: &[u8], original: &[u8], context: &str) -> (Vec<u8>, Vec<u8>) {
    assert!(now.starts_with(b"ID3"), "{context}: no ID3v2 at the start");
    let (version, frames, rest) = split(now);
    let (old_version, old_frames, old_rest) = split(original);
    assert_eq!(version, old_version, "{context}: the revision");
    let (ids, hidden) = frames_that_count(&frames);
    let (old_ids, old_hidden) = frames_that_count(&old_frames);
    assert_eq!(ids, old_ids, "{context}: the frames");
    assert!(!old_hidden.is_empty());
    assert_eq!(
        hidden, old_hidden,
        "{context}: a frame the app does not show"
    );
    (rest, old_rest)
}

/// The batch changed nothing but the blocks: everything around the ID3v2 tag has the
/// same bytes, the ID3v1 tag too.
#[track_caller]
fn assert_same_file(path: &Path, original: &[u8], before: &Seen, context: &str) {
    let now = bytes_of(path);
    if original.starts_with(b"ID3") {
        let (rest, old_rest) = assert_id3v2_back(&now, original, context);
        assert!(rest == old_rest, "{context}: the file after the ID3v2 tag");
    } else {
        assert!(now == original, "{context}: the bytes of the file");
    }
    assert_eq!(seen(path), *before, "{context}");
}

/// The batch changed the own tag too, which is written again: its bytes can differ.
#[track_caller]
fn assert_state(path: &Path, original: &[u8], before: &Seen, audio: &Audio, context: &str) {
    let now = bytes_of(path);
    if original.starts_with(b"ID3") {
        assert_id3v2_back(&now, original, context);
    } else {
        assert!(!now.starts_with(b"ID3"), "{context}: a new ID3v2 tag");
    }
    let v1 = &original[original.len() - 128..];
    if v1.starts_with(b"TAG") {
        assert!(now.ends_with(v1), "{context}: the 128 bytes of ID3v1");
        let (_, items) = ape_tag_at_end(&now).expect("the APE tag before it");
        assert!(items.iter().any(|item| item.key == "Artist"), "{context}");
    }
    let sound = |bytes: &[u8]| {
        let found = |frame: &Vec<u8>| bytes.windows(frame.len()).position(|part| part == frame);
        audio.iter().map(found).collect::<Option<Vec<_>>>()
    };
    let places = sound(&now).unwrap_or_else(|| panic!("{context}: the audio"));
    assert!(places.is_sorted(), "{context}: the order of the audio");
    assert_eq!(seen(path), *before, "{context}");
}

// ---------------------------------------------------------------------------
// The batches
// ---------------------------------------------------------------------------

/// One plan that removes the blocks `kinds` of each file that has them.
fn removal(app: &App, paths: &[PathBuf], kinds: &[&str]) -> PlanDto {
    let mut plan: Option<PlanDto> = None;
    for kind in kinds {
        let more = app.preview_remove_tag_block(paths, kind).unwrap();
        let Some(plan) = &mut plan else {
            plan = Some(more);
            continue;
        };
        for change in more.changes {
            let same = plan.changes.iter_mut().find(|one| one.path == change.path);
            match same {
                Some(same) => same.block_changes.extend(change.block_changes),
                None => plan.changes.push(change),
            }
        }
    }
    plan.unwrap()
}

/// What a batch changes besides the blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum More {
    /// A field that the own tag has, and one that it has not.
    Fields,
    Image,
    Name,
    All,
}

const MORE: [More; 4] = [More::Fields, More::Image, More::Name, More::All];

/// Add `more` to the one change of `plan`. Gives the path of the file after it.
fn with_more(app: &App, plan: &mut PlanDto, path: &Path, more: More) -> PathBuf {
    let [change] = &mut plan.changes[..] else {
        panic!("one change");
    };
    if matches!(more, More::Fields | More::All) {
        let edits = [
            edit(path, "artist", "A new and longer artist"),
            edit(path, "album", "New album"),
        ];
        let edits = app.preview_tag_edits(&edits).unwrap();
        change.tag_changes = edits.changes[0].tag_changes.clone();
        assert_eq!(change.tag_changes.len(), 2);
    }
    if matches!(more, More::Image | More::All) {
        let image = app.preview_cover_embed(&[path.to_path_buf()], &cover());
        change.cover_change = image.unwrap().changes[0].cover_change.clone();
        assert!(change.cover_change.is_some());
    }
    if matches!(more, More::Name | More::All) {
        let name = format!("нов.{}", key(Path::new(path.extension().unwrap())));
        let new = path.with_file_name(name);
        change.rename_to = Some(key(&new));
        return new;
    }
    path.to_path_buf()
}

#[track_caller]
fn assert_removed(path: &Path, kinds: &[&str], context: &str) {
    for kind in kinds {
        let kind = TagBlockKind::from_storage_key(kind).unwrap();
        let left = TagEngine::read_block(path, kind).unwrap();
        assert_eq!(left, None, "{context}: the batch removes the block");
    }
}

/// An undo, a redo, and the second undo of a batch that only removed `kinds` of the
/// file at `path`.
#[track_caller]
fn undo_redo_undo(library: &mut Library, path: &Path, original: &[u8], kinds: &[&str], what: &str) {
    let before = seen(path);
    let plan = removal(&library.app, &[path.to_path_buf()], kinds);
    assert_eq!(plan.changes.len(), 1, "{what}: the app offers the removal");
    assert_eq!(plan.changes[0].block_changes.len(), kinds.len(), "{what}");
    let id = library.apply(&plan).id;
    assert_removed(path, kinds, what);
    let applied = bytes_of(path);

    let done = undo(&mut library.app, id, STRICT, what);
    assert_eq!(done["kept"], json!([]), "{what}");
    assert_same_file(path, original, &before, what);
    assert_eq!(history(&library.app), [0i64; 0], "{what}");
    let undone = bytes_of(path);

    assert_eq!(library.app.redo_count(), 1, "{what}");
    let again = library.app.redo_with(&mut |_| {});
    let again = again
        .unwrap_or_else(|err| panic!("{what}: the redo is refused: {err}"))
        .expect("a batch to redo");
    assert_removed(path, kinds, what);
    assert!(bytes_of(path) == applied, "{what}: the redo");
    undo(&mut library.app, again.id, STRICT, what);
    assert!(bytes_of(path) == undone, "{what}: the second undo");
}

// ---------------------------------------------------------------------------
// 1 to 4. The removal alone
// ---------------------------------------------------------------------------

/// Every revision and layout of an ID3v2 tag in front of each format. A tag with a
/// footer is only in FLAC here: the removal of such a tag fails in the others.
#[test]
fn c1_c3_c4_the_id3v2_block_is_back_at_the_start() {
    let mut library = Library::open("foreign-v2");
    for (format, _) in FOREIGN.iter().filter(|(_, kind)| *kind == V2) {
        for (version, shape) in SHAPES {
            if shape == Footer && *format != Flac {
                continue;
            }
            let context = format!("{format:?}, 2.{version}, {shape:?}");
            let tag = foreign_id3v2(version, shape);
            let bytes = [tag, file(*format, &short(*format), &own())].concat();
            let (read, frames, _) = split(&bytes);
            assert_eq!(
                (read, frames),
                (version, foreign_frames(version)),
                "{context}"
            );
            let path = library.file(&format.file_name(), &bytes);
            undo_redo_undo(&mut library, &path, &bytes, &[V2], &context);
        }
    }
}

/// The image of the ID3v2 tag is longer than the rest of the file, and than what a
/// copy in one step usually moves.
#[test]
fn c1_c3_c4_an_id3v2_block_with_a_large_image_is_back() {
    let mut library = Library::open("foreign-large");
    let image = mka_fixture::jpeg_of_len(5, 300_000);
    let body = [b"\0image/jpeg\0\x03\0".as_slice(), &image].concat();
    for (format, _) in FOREIGN.iter().filter(|(_, kind)| *kind == V2) {
        let mut frames = foreign_frames(3);
        frames.push(("APIC".to_string(), body.clone()));
        let tag = id3v2(3, Padded, &frames);
        let bytes = [tag, file(*format, &short(*format), &own())].concat();
        let path = library.file(&format.file_name(), &bytes);
        undo_redo_undo(&mut library, &path, &bytes, &[V2], &format!("{format:?}"));
    }
}

/// The file has no other tag than the foreign block, so the app shows its values.
#[test]
fn c1_c4_a_foreign_block_that_is_the_only_tag_is_back() {
    let mut library = Library::open("foreign-only");
    for (format, kind) in FOREIGN {
        let plain = file(format, &short(format), &Tags::default());
        let bytes = match kind {
            V2 => [foreign_id3v2(4, Plain), plain].concat(),
            _ => [plain, foreign_id3v1(0, 17)].concat(),
        };
        let path = library.file(&format.file_name(), &bytes);
        let context = format!("{format:?}, {kind}");
        undo_redo_undo(&mut library, &path, &bytes, &[kind], &context);
    }
}

/// Also what the values of the block do not say: the byte after each text, a genre
/// with no name, text in windows-1251, and a block with no value.
#[test]
fn c1_c2_c4_the_id3v1_block_has_its_128_bytes() {
    let mut cyrillic = foreign_id3v1(0, 255);
    cyrillic[3..17].copy_from_slice(&cp1251("Чужое название"));
    let mut version_1_0 = foreign_id3v1(b' ', 0);
    version_1_0[97..127].copy_from_slice(b"A comment of exactly 30 bytes!");
    let mut after_the_end = foreign_id3v1(0, 17);
    after_the_end[20..33].copy_from_slice(b"another rest.");
    let no_value = |pad: u8| [b"TAG".to_vec(), vec![pad; 124], vec![255]].concat();
    let blocks = [
        ("zero bytes", foreign_id3v1(0, 17)),
        ("spaces", foreign_id3v1(b' ', 200)),
        ("windows-1251", cyrillic),
        ("ID3v1.0", version_1_0),
        ("bytes after the end of a value", after_the_end),
        ("no value", no_value(0)),
        ("no value, spaces", no_value(b' ')),
    ];
    let mut library = Library::open("foreign-v1");
    for format in [Musepack7, Musepack8] {
        for (name, block) in &blocks {
            assert_eq!(block.len(), 128);
            let own = file(format, &short(format), &own());
            let bytes = [own, block.clone()].concat();
            let path = library.file(&format.file_name(), &bytes);
            let context = format!("{format:?}, {name}");
            undo_redo_undo(&mut library, &path, &bytes, &[V1], &context);
            assert!(bytes_of(&path).ends_with(block), "{context}");
        }
    }
}

/// Files of every format in one batch, some with no such block: each gets its own.
#[test]
fn c1_each_file_of_a_batch_gets_its_own_block() {
    let mut library = Library::open("foreign-many");
    let mut files = Vec::new();
    for (n, format) in FORMATS.into_iter().enumerate() {
        let mut bytes = file(format, &short(format), &own());
        if matches!(format, Flac | Musepack7 | Musepack8 | MonkeysAudio) {
            let title = ("TIT2".to_string(), text_utf16(&format!("Title {n}")));
            let mut frames = foreign_frames(3);
            frames[0] = title;
            bytes = [id3v2(3, Plain, &frames), bytes].concat();
        }
        if matches!(format, Musepack7 | Musepack8 | WavPack) {
            bytes.extend(foreign_id3v1(0, n as u8));
        }
        let path = library.file(&format.file_name(), &bytes);
        let before = seen(&path);
        files.push((format, path, bytes, before));
    }
    let paths: Vec<PathBuf> = files.iter().map(|(_, path, ..)| path.clone()).collect();
    let plan = removal(&library.app, &paths, &[V2, V1]);
    // Matroska, MP4 and the Ogg formats have neither block.
    assert!(plan.changes.len() >= 5 && plan.changes.len() < paths.len());
    let changed: Vec<String> = plan.changes.iter().map(|one| one.path.clone()).collect();
    let id = library.apply(&plan).id;
    undo(&mut library.app, id, STRICT, "many");
    for (format, path, bytes, before) in &files {
        let context = format!("{format:?}");
        if foreign_kinds(*format).is_empty() && changed.contains(&key(path)) {
            // A block of its own format, which the undo puts back as today.
            assert_eq!(seen(path).blocks, before.blocks, "{context}");
        } else {
            assert_same_file(path, bytes, before, &context);
        }
    }
}

fn foreign_kinds(format: Format) -> Vec<&'static str> {
    let of_it = FOREIGN.iter().filter(|(one, _)| *one == format);
    of_it.map(|(_, kind)| *kind).collect()
}

// ---------------------------------------------------------------------------
// 5. With other changes in the batch, and with both blocks
// ---------------------------------------------------------------------------

/// The cases of a format: the blocks of the file, and those that the batch removes.
fn cases() -> Vec<(Format, &'static [&'static str], &'static [&'static str])> {
    let mut cases: Vec<(Format, &[&str], &[&str])> = Vec::new();
    for (format, kind) in FOREIGN {
        let kinds: &[&str] = if kind == V2 { &[V2] } else { &[V1] };
        cases.push((format, kinds, kinds));
    }
    for format in WITH_BOTH {
        cases.push((format, &[V2, V1], &[V2, V1]));
        cases.push((format, &[V2, V1], &[V1, V2]));
        cases.push((format, &[V2, V1], &[V2]));
        cases.push((format, &[V2, V1], &[V1]));
    }
    cases
}

#[test]
fn c5_both_blocks_are_back() {
    let mut library = Library::open("foreign-both");
    for (format, has, removes) in cases().into_iter().filter(|(_, has, _)| has.len() == 2) {
        let bytes = with_blocks(format, &short(format), has);
        let path = library.file(&format.file_name(), &bytes);
        let context = format!("{format:?}, removes {removes:?}");
        undo_redo_undo(&mut library, &path, &bytes, removes, &context);
    }
}

#[test]
fn c5_the_block_is_back_with_the_fields_the_images_and_the_name() {
    let mut library = Library::open("foreign-more");
    for (format, has, removes) in cases() {
        for more in MORE {
            let context = format!("{format:?}, {has:?}, removes {removes:?}, {more:?}");
            let sound = short(format);
            let bytes = with_blocks(format, &sound, has);
            let path = library.file(&format.file_name(), &bytes);
            let before = seen(&path);
            let mut plan = removal(&library.app, std::slice::from_ref(&path), removes);
            let new = with_more(&library.app, &mut plan, &path, more);
            let id = library.apply(&plan).id;
            assert_removed(&new, removes, &context);

            let done = undo(&mut library.app, id, STRICT, &context);
            assert_eq!(done["kept"], json!([]), "{context}");
            assert_eq!(new.exists(), new == path, "{context}");
            assert_state(&path, &bytes, &before, &sound, &context);

            let again = library.app.redo_with(&mut |_| {});
            let again = again
                .unwrap_or_else(|err| panic!("{context}: the redo is refused: {err}"))
                .expect("a batch to redo");
            assert_removed(&new, removes, &context);
            undo(&mut library.app, again.id, STRICT, &context);
            assert_state(&path, &bytes, &before, &sound, &context);
        }
    }
}

/// Another program changed a field of the own tag after the batch, which the batch
/// did not write: it stays, and the block comes back beside it.
#[test]
fn c4_a_later_edit_of_the_own_tag_stays() {
    let mut library = Library::open("foreign-later");
    for (format, kind) in FOREIGN {
        let context = format!("{format:?}, {kind}");
        let bytes = with_blocks(format, &short(format), &[kind]);
        let path = library.file(&format.file_name(), &bytes);
        let before = seen(&path);
        let plan = removal(&library.app, std::slice::from_ref(&path), &[kind]);
        let id = library.apply(&plan).id;
        edit_outside(&path, TagField::Album, &"A later album ".repeat(300));
        let later = bytes_of(&path);
        undo(&mut library.app, id, STRICT, &context);
        let now = bytes_of(&path);
        if kind == V2 {
            let (rest, _) = assert_id3v2_back(&now, &bytes, &context);
            assert!(rest == later, "{context}");
        } else {
            let block = &bytes[bytes.len() - 128..];
            assert!(now == [&later, block].concat(), "{context}");
        }
        let n = usize::from(kind == V2);
        assert_eq!(seen(&path).blocks[n], before.blocks[n], "{context}");
    }
}

/// "Convert" into the own tag of the format removes the foreign block as well.
#[test]
fn c1_the_undo_of_a_conversion_into_the_own_tag_gives_the_block_back() {
    let mut library = Library::open("foreign-convert");
    for (format, kind) in FOREIGN {
        let context = format!("{format:?}, {kind}");
        let sound = short(format);
        let bytes = with_blocks(format, &sound, &[kind]);
        let path = library.file(&format.file_name(), &bytes);
        let before = seen(&path);
        let to = if format == Flac { "vorbis" } else { "ape" };
        let all = [path.clone()];
        let plan = library.app.preview_convert_tag_block(&all, kind, to, None);
        let id = library.apply(&plan.unwrap()).id;
        assert_removed(&path, &[kind], &context);
        assert_eq!(artist(&path).as_deref(), Some("Foreign artist"));
        undo(&mut library.app, id, STRICT, &context);
        assert_state(&path, &bytes, &before, &sound, &context);
    }
}

// ---------------------------------------------------------------------------
// 6. After a restart, and from the journal of an older version
// ---------------------------------------------------------------------------

#[test]
fn c6_the_block_is_back_after_a_restart() {
    let mut library = Library::open("foreign-restart");
    for (n, (format, has, removes)) in cases().into_iter().enumerate() {
        let context = format!("{format:?}, {has:?}, removes {removes:?}");
        let sound = short(format);
        let bytes = with_blocks(format, &sound, has);
        let path = library.file(&format.file_name(), &bytes);
        let before = seen(&path);
        let mut plan = removal(&library.app, std::slice::from_ref(&path), removes);
        if n % 2 == 1 {
            with_more(&library.app, &mut plan, &path, More::All);
        }
        let id = library.apply(&plan).id;
        library.restart();
        undo(&mut library.app, id, STRICT, &context);
        assert_state(&path, &bytes, &before, &sound, &context);
    }
}

/// How an older version kept the batch.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Journal {
    /// As 1.19.1 did.
    V1_19_1,
    /// Before a batch could change a block (#205): in tables of its own for
    /// removals.
    BlockRemovals,
}

/// Open the library with the journal of an older version, see `audio_harness`. An
/// older version had neither the bytes nor the revision of an ID3v2 block in these
/// formats, and no bytes of an ID3v1 block when the batch changed no field.
fn with_older_journal(library: &mut Library, journal: Journal) {
    use_the_journal_of_an_older_version(library);
    let older = rusqlite::Connection::open(library.base.join("older.sqlite")).unwrap();
    older
        .execute_batch(
            "UPDATE block_changes SET old_bytes = NULL, old_revision = NULL
                 WHERE kind IN ('id3v1', 'id3v2');
             DELETE FROM id3v1_tags;",
        )
        .unwrap();
    if journal == Journal::BlockRemovals {
        older
            .execute_batch(
                "INSERT INTO block_removals (id, file_change_id, kind)
                     SELECT id, file_change_id, kind FROM block_changes;
                 INSERT INTO block_removal_fields (block_removal_id, field, value)
                     SELECT block_change_id, field, value FROM block_change_fields
                     WHERE side = 'old';
                 INSERT INTO block_removal_images
                     (block_removal_id, kind, description, mime, data)
                     SELECT block_change_id, kind, description, mime, data
                     FROM block_change_images WHERE side = 'old';
                 DELETE FROM block_change_fields;
                 DELETE FROM block_change_images;
                 DELETE FROM block_changes;",
            )
            .unwrap();
    }
    let count = |table: &str| -> i64 {
        let sql = format!("SELECT count(*) FROM {table}");
        older.query_row(&sql, [], |row| row.get(0)).unwrap()
    };
    assert!(count("block_changes") + count("block_removals") > 0);
    drop(older);
    library.app = App::open(library.dir.clone(), &library.base.join("older.sqlite")).unwrap();
    library.app.apply_settings(&SettingsDto::default());
}

/// The images in one order: the issue does not say in which order they come back
/// from an older journal.
fn in_any_order(mut seen: Seen) -> Seen {
    let sort = |covers: &mut Vec<CoverArt>| covers.sort_by(|a, b| a.data.cmp(&b.data));
    sort(&mut seen.covers);
    for block in seen.blocks.iter_mut().flatten() {
        sort(&mut block.covers);
    }
    seen
}

/// The fields and the images of an ID3v2 block come back, and the 128 bytes of an
/// ID3v1 block that follow from its values. The undo failed before the correction,
/// at the block, which comes first, so the file is as the batch left it.
#[test]
fn c6_the_block_is_back_from_the_journal_of_an_older_version() {
    for journal in [Journal::V1_19_1, Journal::BlockRemovals] {
        for (n, (format, has, removes)) in cases().into_iter().enumerate() {
            let context = format!("{journal:?}, {format:?}, {has:?}, removes {removes:?}");
            let mut library = Library::open("foreign-older");
            let sound = short(format);
            let mut bytes = file(format, &sound, &own());
            if has.contains(&V2) {
                bytes = [foreign_id3v2(3 + n as u8 % 2, Plain), bytes].concat();
            }
            let v1 = foreign_id3v1(0, 17);
            if has.contains(&V1) {
                bytes.extend(&v1);
            }
            let path = library.file(&format.file_name(), &bytes);
            let before = in_any_order(seen(&path));
            let mut plan = removal(&library.app, std::slice::from_ref(&path), removes);
            if n % 2 == 1 {
                with_more(&library.app, &mut plan, &path, More::Fields);
            }
            let id = library.apply(&plan).id;
            with_older_journal(&mut library, journal);

            let done = undo(&mut library.app, id, STRICT, &context);
            assert_eq!(done["kept"], json!([]), "{context}");
            assert_eq!(history(&library.app), [0i64; 0], "{context}");
            let now = bytes_of(&path);
            assert_eq!(now.starts_with(b"ID3"), has.contains(&V2), "{context}");
            assert_eq!(now.ends_with(&v1), has.contains(&V1), "{context}");
            let after = in_any_order(seen(&path));
            assert_eq!(after.blocks, before.blocks, "{context}");
            assert_eq!(after.tags, before.tags, "{context}");
            assert_eq!(after.covers, before.covers, "{context}");
            assert_eq!(after.sound, before.sound, "{context}");
            if n % 2 == 0 {
                let rest = |bytes: &[u8]| split_id3(bytes).unwrap().1;
                assert!(rest(&now) == rest(&bytes), "{context}: the other bytes");
            }
            let again = library.app.redo_with(&mut |_| {});
            assert!(again.is_ok_and(|batch| batch.is_some()), "{context}: redo");
            assert_removed(&path, removes, &context);
        }
    }
}

/// The batch that could not be undone blocked every older one.
#[test]
fn c6_an_older_batch_can_be_undone_after_it() {
    let mut library = Library::open("foreign-history");
    let bytes = with_blocks(Flac, &short(Flac), &[V2]);
    let path = library.file("a.flac", &bytes);
    let other = library.file("b.flac", &bytes);
    let plan = artist_plan(&library.app, &[&other], "First");
    let first = library.apply(&plan).id;
    let plan = removal(&library.app, std::slice::from_ref(&path), &[V2]);
    let second = library.apply(&plan).id;
    use_the_journal_of_an_older_version(&mut library);
    undo(&mut library.app, second, STRICT, "the newer batch");
    undo(&mut library.app, first, STRICT, "the older batch");
    assert!(bytes_of(&path).starts_with(b"ID3"));
    assert_eq!(artist(&other).as_deref(), Some("Own artist"));
}

// ---------------------------------------------------------------------------
// 7. An apply that is cancelled, or that fails
// ---------------------------------------------------------------------------

type Original = (Format, PathBuf, Vec<u8>, Seen);

/// A file for each case, and one plan that removes their blocks. The changes of
/// every second one have a new field too.
fn all_cases(library: &Library) -> (Vec<Original>, PlanDto) {
    let mut files = Vec::new();
    let mut plan: Option<PlanDto> = None;
    for (n, (format, has, removes)) in cases().into_iter().enumerate() {
        let bytes = with_blocks(format, &short(format), has);
        let path = library.file(&format!("{n}.{}", format.extension()), &bytes);
        let mut one = removal(&library.app, std::slice::from_ref(&path), removes);
        if n % 2 == 1 {
            with_more(&library.app, &mut one, &path, More::Fields);
        }
        match &mut plan {
            Some(plan) => plan.changes.extend(one.changes),
            None => plan = Some(one),
        }
        let before = seen(&path);
        files.push((format, path, bytes, before));
    }
    (files, plan.unwrap())
}

#[track_caller]
fn assert_all_back(files: &[Original], context: &str) {
    for (n, (format, path, bytes, before)) in files.iter().enumerate() {
        let context = format!("{context}: file {n}, {format:?}");
        if n % 2 == 1 {
            assert_state(path, bytes, before, &short(*format), &context);
        } else {
            assert_same_file(path, bytes, before, &context);
        }
    }
}

#[test]
fn c7_a_cancelled_apply_puts_the_blocks_back() {
    let mut library = Library::open("foreign-cancel");
    let (files, mut plan) = all_cases(&library);
    // More than one: a cancel can come after the next file has begun.
    let last = ["x.flac", "y.flac", "z.flac"]
        .map(|name| library.file(name, &file(Flac, &short(Flac), &own())));
    let paths: Vec<&Path> = last.iter().map(PathBuf::as_path).collect();
    let more = artist_plan(&library.app, &paths, "Batch");
    plan.changes.extend(more.changes);
    let cancel = AtomicBool::new(false);
    let result = library.app.apply_with(
        &plan,
        &mut |_| {
            if files
                .iter()
                .all(|(_, path, bytes, _)| bytes_of(path) != *bytes)
            {
                cancel.store(true, Ordering::SeqCst);
            }
        },
        &cancel,
    );
    assert!(
        cancel.into_inner(),
        "every block was removed before the cancel"
    );
    let answer = answer(result.unwrap_err());
    assert_eq!(code(&answer), "error.plan.cancelled", "{answer}");
    assert_all_back(&files, "cancelled");
    for path in &last {
        assert_eq!(artist(path).as_deref(), Some("Own artist"));
    }
    assert_eq!(history(&library.app), [0i64; 0]);
}

/// The write of the last file fails, after the blocks of the others were removed.
#[cfg(unix)]
#[test]
fn c7_an_apply_that_fails_puts_the_blocks_back() {
    write_limit::alone("c7_an_apply_that_fails_puts_the_blocks_back", || {
        let mut library = Library::open("foreign-fail");
        let (files, mut plan) = all_cases(&library);
        let bytes = file(Flac, &megabyte(Flac), &own());
        let last = library.file("last.flac", &bytes);
        let value = "New ".repeat(3000);
        let edits = [edit(&last, "comment", value.trim_end())];
        let more = library.app.preview_tag_edits(&edits).unwrap();
        plan.changes.extend(more.changes);
        let limit = bytes.len();
        let (result, reached) = write_limit::with(limit, false, || library.app.apply(&plan));
        assert!(reached);
        let error = result.unwrap_err();
        assert_failed_write(error, "the last file");
        assert_all_back(&files, "failed");
        assert!(
            bytes_of(&last) == bytes,
            "the file that could not be written"
        );
        assert_eq!(history(&library.app), [0i64; 0]);
    });
}

// ---------------------------------------------------------------------------
// 8. A write that fails
// ---------------------------------------------------------------------------

/// More audio than a journal of these tests has bytes: the limit is for it too.
#[cfg(unix)]
fn megabyte(format: Format) -> Audio {
    let frame = short(format)[0].len();
    audio(format, 1_000_000 / frame, 1)
}

/// The error is the one of the write, and it does not say that a file could not be
/// put back.
#[cfg(unix)]
#[track_caller]
fn assert_failed_write(error: AppError, context: &str) {
    let AppError::Plan(error) = error else {
        panic!("{context}: {error}");
    };
    let error = match error {
        PlanError::UndoIncomplete { cause, .. } => *cause,
        PlanError::RollbackIncomplete { .. } => panic!("{context}: {error}"),
        error => error,
    };
    assert!(write_limit::is_cause(&error), "{context}: {error}");
}

/// The undo writes the block, and the disk is full: before the first new byte, in the
/// middle of the block, near its end, and once in the middle of the audio. The file is as it
/// was then, with its permissions and its hard link, and the next undo works.
#[cfg(unix)]
#[test]
fn c8_an_undo_that_cannot_write_the_block_leaves_the_file_as_it_was() {
    write_limit::alone(
        "c8_an_undo_that_cannot_write_the_block_leaves_the_file_as_it_was",
        || {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            for (format, kind) in FOREIGN {
                let mut library = Library::open("foreign-write");
                // The new tag can have another padding, but not less than its image.
                let image = mka_fixture::jpeg_of_len(6, 100_000);
                let image = [b"\0image/jpeg\0\x03\0".as_slice(), &image].concat();
                let mut frames = foreign_frames(3);
                frames.push(("APIC".to_string(), image));
                let plain = file(format, &megabyte(format), &own());
                let bytes = match kind {
                    V2 => [id3v2(3, Plain, &frames), plain].concat(),
                    _ => [plain, foreign_id3v1(b' ', 200)].concat(),
                };
                let path = library.file(&format.file_name(), &bytes);
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
                let link = library.base.join("link");
                std::fs::hard_link(&path, &link).unwrap();
                let inode = std::fs::metadata(&path).unwrap().ino();
                let before = seen(&path);
                let plan = removal(&library.app, std::slice::from_ref(&path), &[kind]);
                let id = library.apply(&plan).id;
                let applied = bytes_of(&path);
                let (from, to) = (applied.len(), bytes.len());
                assert!(from < to);
                let journal = library.base.join("journal.sqlite");
                assert!(std::fs::metadata(journal).unwrap().len() < 500_000);
                let sure = if kind == V2 { 100_000 } else { 128 };
                let limits = [
                    (from, false),
                    (from + sure / 2, false),
                    (from + sure - 1, false),
                    (from / 2, true),
                ];
                for (limit, once) in limits {
                    let context = format!("{format:?}, {kind}, {limit} of {from} to {to}");
                    let undo = || library.app.undo(id).map(drop);
                    let (result, reached) = write_limit::with(limit, once, undo);
                    assert!(reached, "{context}: the write stops at the limit");
                    assert_failed_write(result.expect_err(&context), &context);
                    assert!(bytes_of(&path) == applied, "{context}: the file");
                    assert_eq!(history(&library.app), [id], "{context}");
                }
                let context = format!("{format:?}, {kind}, there is room again");
                undo(&mut library.app, id, STRICT, &context);
                assert_same_file(&path, &bytes, &before, &context);
                let now = std::fs::metadata(&path).unwrap();
                assert_eq!(now.permissions().mode() & 0o777, 0o640, "{context}");
                assert_eq!(now.ino(), inode, "{context}: the hard link");
            }
        },
    );
}

// ---------------------------------------------------------------------------
// 9. These kinds are still not offered to write
// ---------------------------------------------------------------------------

#[test]
fn c9_the_app_does_not_offer_to_write_these_blocks() {
    let library = Library::open("foreign-offer");
    for (format, kind) in FOREIGN {
        let own = if format == Flac { "vorbis" } else { "ape" };
        // From the own tag, and to another revision of the block that is there.
        for (has, from) in [(vec![], own), (vec![kind], own), (vec![kind], kind)] {
            let context = format!("{format:?}, {has:?}, {from} to {kind}");
            let bytes = with_blocks(format, &short(format), &has);
            let path = library.file(&format.file_name(), &bytes);
            let revision = (kind == V2).then_some("id3v24");
            let plan = library.app.preview_convert_tag_block(
                std::slice::from_ref(&path),
                from,
                kind,
                revision,
            );
            let refused = matches!(plan, Err(AppError::BlockNotWritable { .. }));
            assert!(refused, "{context}: {plan:?}");
            let format = TagEngine::read(&path).unwrap().format;
            let kind = TagBlockKind::from_storage_key(kind).unwrap();
            let offered = TagBlockKind::writable_for(format);
            assert!(!offered.contains(&kind), "{context}: {offered:?}");
        }
    }
}
