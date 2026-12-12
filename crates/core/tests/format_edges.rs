//! Rare file layouts from the format edge-case sweep (#1004): each fixture is
//! built here, from bytes, so the tests need no encoder.

use std::path::{Path, PathBuf};

use tagrex_core::model::{TagEngine, TagField, TagIoError};

const MINIMAL_M4A: &[u8] = include_bytes!("fixtures/minimal.m4a");

/// The FLAC of `tag_engine.rs`: STREAMINFO, PADDING, one frame of silence.
const MINIMAL_FLAC: [u8; 76] = [
    0x66, 0x4c, 0x61, 0x43, 0x00, 0x00, 0x00, 0x22, 0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xf8,
    0xc9, 0x18, 0x00, 0xc2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xb8, 0xee,
];

fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tagrex-format-edges-{}-{name}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path
}

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((8 + body.len()) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// An `ilst` atom holding one `data` box of the given type code.
fn ilst_atom(kind: &[u8; 4], code: u32, value: &[u8]) -> Vec<u8> {
    let mut data = code.to_be_bytes().to_vec();
    data.extend_from_slice(&[0, 0, 0, 0]);
    data.extend_from_slice(value);
    mp4_box(kind, &mp4_box(b"data", &data))
}

/// Where each box on the way to `path` starts, from the top of `file`.
fn box_starts(file: &[u8], path: &[&[u8; 4]]) -> Vec<usize> {
    let mut starts = Vec::new();
    let (mut pos, mut end) = (0usize, file.len());
    for kind in path {
        loop {
            assert!(pos + 8 <= end, "no {:?} box", std::str::from_utf8(*kind));
            let size = u32::from_be_bytes(file[pos..pos + 4].try_into().unwrap()) as usize;
            if &file[pos + 4..pos + 8] == *kind {
                starts.push(pos);
                end = pos + size;
                pos += if *kind == b"meta" { 12 } else { 8 };
                break;
            }
            pos += size;
        }
    }
    starts
}

/// The minimal M4A (its `moov` after its `mdat`, so no chunk offset moves)
/// with `atoms` in its `ilst` and `handler` as the handler of its tag `meta`.
fn m4a_with(atoms: &[u8], handler: &[u8; 4]) -> Vec<u8> {
    let mut file = MINIMAL_M4A.to_vec();
    let starts = box_starts(&file, &[b"moov", b"udta", b"meta", b"ilst"]);
    let hdlr = box_starts(&file, &[b"moov", b"udta", b"meta", b"hdlr"])[3];
    file[hdlr + 16..hdlr + 20].copy_from_slice(handler);
    let ilst = starts[3];
    let ilst_end = ilst + u32::from_be_bytes(file[ilst..ilst + 4].try_into().unwrap()) as usize;
    file.splice(ilst_end..ilst_end, atoms.iter().copied());
    for start in starts {
        let size = u32::from_be_bytes(file[start..start + 4].try_into().unwrap());
        file[start..start + 4].copy_from_slice(&(size + atoms.len() as u32).to_be_bytes());
    }
    file
}

fn set_title(path: &Path, title: &str) -> Result<(), TagIoError> {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(TagField::Title, title.to_string());
    TagEngine::write(&file)
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

/// #1005: a fragmented MP4 lost its audio on a save: the writer grows `moov`
/// and leaves every fragment's absolute data offset behind. Writing to one is
/// refused now, its tags and its covers alike, before a byte changes.
#[test]
fn a_fragmented_mp4_is_refused_and_left_as_it_was() {
    let mut bytes = m4a_with(&ilst_atom(b"\xa9nam", 1, b"Old"), b"mdir");
    let mfhd = mp4_box(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
    bytes.extend(mp4_box(b"moof", &mfhd));
    let path = temp_file("fragmented.m4a", &bytes);

    let tags = set_title(&path, "New");
    let covers = TagEngine::write_covers(&path, &[]);
    let after = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();

    for outcome in [tags, covers] {
        match outcome {
            Err(TagIoError::UnsupportedFormat(why)) => assert!(why.contains("fragmented")),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    assert_eq!(after, bytes);
}

/// #1006: an MP4 that keeps its tags as QuickTime keys (an `mdta` handler)
/// had them overwritten by ordinary atoms the `keys` box does not name. The
/// write is refused now, and the file is left alone.
#[test]
fn an_mp4_with_quicktime_keys_is_refused_and_left_as_it_was() {
    let bytes = m4a_with(&ilst_atom(&[0, 0, 0, 1], 1, b"Keyed"), b"mdta");
    let path = temp_file("keys.m4a", &bytes);

    let outcome = set_title(&path, "New");
    let after = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).ok();

    match outcome {
        Err(TagIoError::UnsupportedFormat(why)) => assert!(why.contains("QuickTime keys")),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(after, bytes);
}

/// #1007: a 64-bit integer under the 32-bit signed integer type code, such as
/// a store catalog id above 2^31, is not readable by the tag library outside
/// `plID`, and every save dropped it. It goes back exactly as it was, once,
/// however many saves follow, while the edit itself lands.
#[test]
fn a_64_bit_integer_atom_survives_every_save() {
    let catalog = ilst_atom(b"cnID", 21, &9_876_543_210i64.to_be_bytes());
    let mut atoms = ilst_atom(b"\xa9nam", 1, b"Old");
    atoms.extend_from_slice(&catalog);
    let path = temp_file("int64.m4a", &m4a_with(&atoms, b"mdir"));

    set_title(&path, "New").unwrap();
    set_title(&path, "Newer").unwrap();
    TagEngine::write_covers(&path, &[]).unwrap();
    let after = std::fs::read(&path).unwrap();
    let title = TagEngine::read(&path)
        .unwrap()
        .tags
        .get(&TagField::Title)
        .cloned();
    std::fs::remove_file(&path).ok();

    assert_eq!(title.as_deref(), Some("Newer"));
    assert_eq!(count(&after, &catalog), 1);
}

fn vorbis_block(last: bool, vendor: &str, comments: &[&str]) -> Vec<u8> {
    let mut body = (vendor.len() as u32).to_le_bytes().to_vec();
    body.extend_from_slice(vendor.as_bytes());
    body.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for comment in comments {
        body.extend_from_slice(&(comment.len() as u32).to_le_bytes());
        body.extend_from_slice(comment.as_bytes());
    }
    let mut block = vec![if last { 0x84 } else { 0x04 }];
    block.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    block.extend_from_slice(&body);
    block
}

/// The FLAC block types in file order, the last-block flag left off.
fn flac_blocks(file: &[u8]) -> Vec<u8> {
    let mut kinds = Vec::new();
    let mut pos = 4;
    loop {
        kinds.push(file[pos] & 0x7f);
        let size = u32::from_be_bytes([0, file[pos + 1], file[pos + 2], file[pos + 3]]);
        if file[pos] & 0x80 != 0 {
            return kinds;
        }
        pos += 4 + size as usize;
    }
}

/// #1008: a FLAC with two `VORBIS_COMMENT` blocks showed only the last, and a
/// save deleted the first, the artist in it with it. Both read as one block
/// now; reading changes nothing, and the next save writes that one block.
#[test]
fn every_comment_block_of_a_flac_is_read_and_kept() {
    let mut bytes = MINIMAL_FLAC[..42].to_vec();
    bytes.extend(vorbis_block(
        false,
        "first",
        &["ARTIST=Artist A", "TITLE=First"],
    ));
    bytes.extend(vorbis_block(
        false,
        "second",
        &["TITLE=Second", "GENRE=Ambient"],
    ));
    bytes.extend_from_slice(&MINIMAL_FLAC[42..]);
    let path = temp_file("two-blocks.flac", &bytes);

    let read = TagEngine::read(&path).unwrap();
    let untouched = std::fs::read(&path).unwrap();
    let mut file = read.clone();
    file.tags.insert(TagField::Genre, "Drone".to_string());
    TagEngine::write(&file).unwrap();
    let after = std::fs::read(&path).unwrap();
    let reread = TagEngine::read(&path).unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(untouched, bytes, "reading changed the file");
    assert_eq!(
        read.tags.get(&TagField::Artist).map(String::as_str),
        Some("Artist A")
    );
    assert_eq!(
        read.tags.get(&TagField::Genre).map(String::as_str),
        Some("Ambient")
    );
    assert_eq!(count(&flac_blocks(&after), &[4]), 1);
    assert_eq!(
        reread.tags.get(&TagField::Artist).map(String::as_str),
        Some("Artist A")
    );
    assert_eq!(
        reread.tags.get(&TagField::Genre).map(String::as_str),
        Some("Drone")
    );
    // Neither title was the edit's to drop.
    assert_eq!(count(&after, b"TITLE=First"), 1);
    assert_eq!(count(&after, b"TITLE=Second"), 1);
}

/// #1009: an RF64 WAV was listed as a damaged MP3 ("failed to parse Mpeg
/// file"). It is named as a format TagRex does not read now.
#[test]
fn an_rf64_wav_is_named_as_unsupported() {
    let mut bytes = b"RF64\xff\xff\xff\xffWAVE".to_vec();
    let mut ds64 = vec![0u8; 28];
    ds64[0..8].copy_from_slice(&52u64.to_le_bytes());
    ds64[8..16].copy_from_slice(&4u64.to_le_bytes());
    bytes.extend_from_slice(b"ds64");
    bytes.extend_from_slice(&28u32.to_le_bytes());
    bytes.extend_from_slice(&ds64);
    bytes.extend_from_slice(
        b"fmt \x10\x00\x00\x00\x01\x00\x02\x00\x44\xac\x00\x00\x10\xb1\x02\x00\x04\x00\x10\x00",
    );
    bytes.extend_from_slice(b"data\xff\xff\xff\xff\x00\x00\x00\x00");
    let path = temp_file("rf64.wav", &bytes);

    let read = TagEngine::read_with_props(&path);
    std::fs::remove_file(&path).ok();

    match read {
        Err(TagIoError::UnsupportedFormat(what)) => assert_eq!(what, "RF64 WAV"),
        other => panic!(
            "expected unsupported, got {:?}",
            other.map(|r| r.file.format)
        ),
    }
}
