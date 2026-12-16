//! #1030: the undo of a write that removed the ID3v1 tag brings it back.
//!
//! A write that clears every field ID3v1 holds removes the ID3v1 tag (#194).
//! Its undo must put that tag back, byte for byte when every field the write
//! changed gets its old value back: the same spelling, padding and code page,
//! and a value only the ID3v1 tag held. Each test here holds one acceptance
//! criterion of the issue (1 to 6; criterion 7 is in `undo_id3v1_old_batch.rs`,
//! because it names a field of the journal that this change adds).
//!
//! The files are built from bytes by the rules of the formats (ID3v1 and
//! ID3v1.1, ID3v2.3 and 2.4, Lyrics3 v1 and v2, APEv2, MPEG audio frames), and
//! the ID3v1 tag a file ends with is read back from its bytes by the same
//! rules. The ID3v2 write revision and the legacy code page are process-wide,
//! so the tests take turns.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use tagrex_core::journal::{SqliteJournal, UndoJournal, VecJournal};
use tagrex_core::model::{
    set_legacy_code_page, set_write_id3v23, TagBlockKind, TagEngine, TagField,
};
use tagrex_core::plan::{
    BlockChange, ChangePlan, Executor, FieldChange, FileChange, KeptField, PlanError, UndoMode,
};

// Shared state and scratch files.

static TURN: Mutex<()> = Mutex::new(());

/// Holds the app-wide preferences for one test, and puts them back at its end.
struct Preferences(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Preferences {
    fn take() -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        set_write_id3v23(false);
        set_legacy_code_page("");
        Self(turn)
    }
}

impl Drop for Preferences {
    fn drop(&mut self) {
        set_write_id3v23(false);
        set_legacy_code_page("");
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A scratch directory for one case, removed when the case is done with it.
/// It is also the allowed root of the executor.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tagrex-undo-id3v1-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn roots(&self) -> Vec<PathBuf> {
        vec![self.0.clone()]
    }

    fn db(&self) -> PathBuf {
        self.0.join("journal.sqlite")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn bytes_of(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

fn tags_of(path: &Path, at: &str) -> BTreeMap<TagField, String> {
    TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{at}: {} does not read: {err}", path.display()))
        .tags
}

/// Run one case of a test and keep its failure, so one failing case does not
/// hide the next.
fn run_case(failed: &mut Vec<String>, case: impl FnOnce()) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(case)) {
        let why = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        failed.push(why);
    }
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

// Audio.

/// Twenty silent MPEG-1 Layer III frames (128 kbps, 44.1 kHz).
fn mpeg_audio() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat(20)
}

// ID3v2, by the ID3v2.3 and ID3v2.4 standards.

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

/// One frame of an ID3v2 tag of the minor `version`, no flags.
fn id3_frame(version: u8, id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&if version == 4 {
        syncsafe(body.len())
    } else {
        (body.len() as u32).to_be_bytes()
    });
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(body);
    out
}

/// An ID3v2 tag of the minor `version` around `frames`, with some padding.
fn id3_tag(version: u8, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut content = frames.concat();
    content.extend([0; 64]);
    let mut out = vec![b'I', b'D', b'3', version, 0, 0];
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend(content);
    out
}

/// A text frame body in ISO-8859-1. `\0` separates values in ID3v2.4.
fn latin1(text: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend(
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 text")),
    );
    out
}

/// A text frame body in UTF-16 with a little-endian byte order mark.
fn utf16_text(text: &str) -> Vec<u8> {
    let mut out = vec![1, 0xFF, 0xFE];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// A `COMM` body in ISO-8859-1: language `eng`, no description.
fn comm_latin1(text: &str) -> Vec<u8> {
    [b"\0eng\0".as_slice(), text.as_bytes()].concat()
}

/// A `COMM` body in UTF-16: language `eng`, no description.
fn comm_utf16(text: &str) -> Vec<u8> {
    let mut out = vec![1];
    out.extend_from_slice(b"eng");
    out.extend_from_slice(&[0xFF, 0xFE, 0, 0, 0xFF, 0xFE]);
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

// ID3v1 and ID3v1.1, by the standard: `TAG`, title 30, artist 30, album 30,
// year 4, comment 30 (28 + a zero byte + the track in 1.1), genre 1.

/// The text of an ID3v1 tag, as bytes already in the code page of the tag.
struct V1<'a> {
    title: &'a [u8],
    artist: &'a [u8],
    album: &'a [u8],
    year: &'a [u8],
    comment: &'a [u8],
    /// `Some` makes an ID3v1.1 tag with a track number.
    track: Option<u8>,
    genre: u8,
    /// The byte a field is padded with: zero by the standard, a space in some
    /// tags in the wild.
    pad: u8,
}

fn padded(text: &[u8], len: usize, pad: u8) -> Vec<u8> {
    assert!(text.len() <= len, "a fixture field is too long");
    let mut out = text.to_vec();
    out.resize(len, pad);
    out
}

fn id3v1(tag: &V1) -> Vec<u8> {
    let comment = match tag.track {
        Some(track) => [padded(tag.comment, 28, tag.pad), vec![0, track]].concat(),
        None => padded(tag.comment, 30, tag.pad),
    };
    let out = [
        b"TAG".to_vec(),
        padded(tag.title, 30, tag.pad),
        padded(tag.artist, 30, tag.pad),
        padded(tag.album, 30, tag.pad),
        padded(tag.year, 4, tag.pad),
        comment,
        vec![tag.genre],
    ]
    .concat();
    assert_eq!(out.len(), 128);
    out
}

/// The ID3v1 tag the file ends with, if it ends with one.
fn tail_id3v1(file: &[u8]) -> Option<&[u8]> {
    let at = file.len().checked_sub(128)?;
    (&file[at..at + 3] == b"TAG").then(|| &file[at..])
}

/// The fields of an ID3v1 tag by the standard, without their padding.
#[derive(Debug, PartialEq, Eq)]
struct V1Fields {
    title: String,
    artist: String,
    album: String,
    year: String,
    comment: String,
    track: Option<u8>,
    genre: u8,
}

fn read_v1(tag: &[u8]) -> V1Fields {
    assert_eq!(&tag[..3], b"TAG");
    let text = |range: std::ops::Range<usize>| {
        let raw = &tag[range];
        let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).trim_end().to_string()
    };
    let v11 = tag[125] == 0 && tag[126] != 0;
    V1Fields {
        title: text(3..33),
        artist: text(33..63),
        album: text(63..93),
        year: text(93..97),
        comment: text(97..if v11 { 125 } else { 127 }),
        track: v11.then_some(tag[126]),
        genre: tag[127],
    }
}

/// Cyrillic in windows-1251 (the code page table of the standard: А..я are
/// 0xC0..0xFF, Ё is 0xA8, ё is 0xB8), ASCII as itself.
fn cp1251(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c {
            '\0'..='\x7F' => c as u8,
            'Ё' => 0xA8,
            'ё' => 0xB8,
            'А'..='я' => (0xC0 + (u32::from(c) - u32::from('А'))) as u8,
            _ => panic!("{c:?} is not in the fixture's code page table"),
        })
        .collect()
}

// Lyrics3 and APEv2, the blocks criterion 6 names.

/// A Lyrics3 v1 block: `LYRICSBEGIN`, the lyrics, `LYRICSEND`.
fn lyrics3v1(text: &str) -> Vec<u8> {
    [b"LYRICSBEGIN".as_slice(), text.as_bytes(), b"LYRICSEND"].concat()
}

/// A Lyrics3v2 block: `LYRICSBEGIN`, the fields, the six-digit size of both,
/// `LYRICS200`.
fn lyrics3v2(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut content = b"LYRICSBEGIN".to_vec();
    for (id, value) in fields {
        assert_eq!(id.len(), 3);
        content.extend_from_slice(id.as_bytes());
        content.extend_from_slice(format!("{:05}", value.len()).as_bytes());
        content.extend_from_slice(value.as_bytes());
    }
    let size = format!("{:06}", content.len());
    [content, size.into_bytes(), b"LYRICS200".to_vec()].concat()
}

/// The item flags of an APEv2 item that holds binary data (bits 1 and 2 are
/// 01); 0 is UTF-8 text.
const APE_BINARY: u32 = 0b010;

/// One APEv2 item: key, value and item flags.
type ApeItem = (String, Vec<u8>, u32);

/// An APEv2 tag with a header and a footer.
fn ape_tag(items: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (key, value, flags) in items {
        body.extend_from_slice(&(value.len() as u32).to_le_bytes());
        body.extend_from_slice(&flags.to_le_bytes());
        body.extend_from_slice(key.as_bytes());
        body.push(0);
        body.extend_from_slice(value);
    }
    let size = (body.len() + 32) as u32;
    let part = |flags: u32| {
        let mut out = b"APETAGEX".to_vec();
        out.extend_from_slice(&2000u32.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(items.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out
    };
    [part(0xA000_0000), body, part(0x8000_0000)].concat()
}

/// The APEv2 tag whose footer ends at `end`: where it starts (its header, if
/// it has one) and its items, sorted.
fn ape_ending_at(file: &[u8], end: usize, at: &str) -> (usize, Vec<ApeItem>) {
    assert!(end >= 32, "{at}: no room for an APE footer");
    let footer = &file[end - 32..end];
    assert_eq!(&footer[..8], b"APETAGEX", "{at}: no APE footer there");
    let le = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap()) as usize;
    let size = le(&footer[12..16]);
    let items = le(&footer[16..20]);
    let has_header = le(&footer[20..24]) & 0x8000_0000 != 0;
    let body_start = end - size;
    let start = body_start - if has_header { 32 } else { 0 };
    let mut list = Vec::new();
    let mut pos = body_start;
    for _ in 0..items {
        let len = le(&file[pos..pos + 4]);
        let flags = le(&file[pos + 4..pos + 8]) as u32;
        let key_end = pos + 8 + file[pos + 8..].iter().position(|b| *b == 0).unwrap();
        let key = String::from_utf8_lossy(&file[pos + 8..key_end]).to_string();
        let value = file[key_end + 1..key_end + 1 + len].to_vec();
        list.push((key, value, flags));
        pos = key_end + 1 + len;
    }
    list.sort();
    (start, list)
}

// The files.

/// The ID3v2.3 tag of the plain files: the same values as [`full_id3v1`].
fn full_id3v2() -> Vec<u8> {
    id3_tag(
        3,
        &[
            id3_frame(3, b"TIT2", &latin1("Title")),
            id3_frame(3, b"TPE1", &latin1("Artist")),
            id3_frame(3, b"TALB", &latin1("Album")),
            id3_frame(3, b"TYER", &latin1("2020")),
            id3_frame(3, b"TRCK", &latin1("5")),
            id3_frame(3, b"TCON", &latin1("Rock")),
            id3_frame(3, b"COMM", &comm_latin1("Note")),
        ],
    )
}

/// An ID3v1.1 tag: Title, Artist, Album, 2020, Note, track 5, genre 17 (Rock
/// in the genre list of the standard).
fn full_id3v1() -> Vec<u8> {
    id3v1(&V1 {
        title: b"Title",
        artist: b"Artist",
        album: b"Album",
        year: b"2020",
        comment: b"Note",
        track: Some(5),
        genre: 17,
        pad: 0,
    })
}

/// The ID3v2.3 tag and the ID3v1 tag with the same values, the file most
/// tests start from.
fn full_file() -> (Vec<u8>, Vec<u8>) {
    let v1 = full_id3v1();
    ([full_id3v2(), mpeg_audio(), v1.clone()].concat(), v1)
}

/// An MP3 for criterion 1: what it is called, the legacy code page the app is
/// set to, the ID3v2 tag in front (may be empty) and the ID3v1 tag at the end.
struct Case {
    name: &'static str,
    code_page: &'static str,
    id3v2: Vec<u8>,
    id3v1: Vec<u8>,
}

impl Case {
    fn bytes(&self) -> Vec<u8> {
        [self.id3v2.clone(), mpeg_audio(), self.id3v1.clone()].concat()
    }
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "plain",
            code_page: "",
            id3v2: full_id3v2(),
            id3v1: full_id3v1(),
        },
        // A genre only the ID3v1 tag holds: 8, Jazz in the genre list.
        Case {
            name: "genre only in ID3v1",
            code_page: "",
            id3v2: id3_tag(
                3,
                &[
                    id3_frame(3, b"TIT2", &latin1("Title")),
                    id3_frame(3, b"TPE1", &latin1("Artist")),
                    id3_frame(3, b"TALB", &latin1("Album")),
                    id3_frame(3, b"TYER", &latin1("2020")),
                    id3_frame(3, b"TRCK", &latin1("5")),
                    id3_frame(3, b"COMM", &comm_latin1("Note")),
                ],
            ),
            id3v1: id3v1(&V1 {
                title: b"Title",
                artist: b"Artist",
                album: b"Album",
                year: b"2020",
                comment: b"Note",
                track: Some(5),
                genre: 8,
                pad: 0,
            }),
        },
        // ID3v1.0: no track, a comment of the whole 30 bytes, fields padded with
        // spaces rather than zero bytes.
        Case {
            name: "ID3v1.0 padded with spaces",
            code_page: "",
            id3v2: id3_tag(
                4,
                &[
                    id3_frame(4, b"TIT2", &latin1("Spaced")),
                    id3_frame(4, b"TPE1", &latin1("Padder")),
                    id3_frame(4, b"TALB", &latin1("Blanks")),
                    id3_frame(4, b"TDRC", &latin1("1999")),
                    id3_frame(4, b"TCON", &latin1("Pop")),
                    id3_frame(4, b"COMM", &comm_latin1("A comment of exactly 30 bytes!")),
                ],
            ),
            id3v1: id3v1(&V1 {
                title: b"Spaced",
                artist: b"Padder",
                album: b"Blanks",
                year: b"1999",
                comment: b"A comment of exactly 30 bytes!",
                track: None,
                genre: 13,
                pad: b' ',
            }),
        },
        // Cyrillic: UTF-16 in the ID3v2 tag, windows-1251 in the ID3v1 tag, and
        // the app set to read Latin-1 text in that code page.
        Case {
            name: "windows-1251",
            code_page: "windows-1251",
            id3v2: id3_tag(
                3,
                &[
                    id3_frame(3, b"TIT2", &utf16_text("Ёлка в лесу")),
                    id3_frame(3, b"TPE1", &utf16_text("Исполнитель")),
                    id3_frame(3, b"TALB", &utf16_text("Альбом")),
                    id3_frame(3, b"TYER", &latin1("2001")),
                    id3_frame(3, b"TRCK", &latin1("3")),
                    id3_frame(3, b"TCON", &latin1("Rock")),
                    id3_frame(3, b"COMM", &comm_utf16("Заметка")),
                ],
            ),
            id3v1: id3v1(&V1 {
                title: &cp1251("Ёлка в лесу"),
                artist: &cp1251("Исполнитель"),
                album: &cp1251("Альбом"),
                year: b"2001",
                comment: &cp1251("Заметка"),
                track: Some(3),
                genre: 17,
                pad: 0,
            }),
        },
        // Values longer than an ID3v1 field, two artists, a track pair and a
        // full date in ID3v2.4; the ID3v1 tag holds what fits.
        Case {
            name: "long values, two artists, a track pair, a date",
            code_page: "",
            id3v2: id3_tag(
                4,
                &[
                    id3_frame(4, b"TIT2", &latin1("A Title Much Longer Than Thirty Bytes")),
                    id3_frame(4, b"TPE1", &latin1("First Artist\0Second Artist")),
                    id3_frame(
                        4,
                        b"TALB",
                        &latin1("An Album Name Of Some Forty Characters"),
                    ),
                    id3_frame(4, b"TDRC", &latin1("2020-03-04")),
                    id3_frame(4, b"TRCK", &latin1("5/12")),
                    id3_frame(4, b"TCON", &latin1("Rock")),
                    id3_frame(4, b"COMM", &comm_latin1("Note")),
                ],
            ),
            id3v1: id3v1(&V1 {
                title: b"A Title Much Longer Than Thirt",
                artist: b"First Artist/Second Artist",
                album: b"An Album Name Of Some Forty Ch",
                year: b"2020",
                comment: b"Note",
                track: Some(5),
                genre: 17,
                pad: 0,
            }),
        },
        // No ID3v2 tag at all: the ID3v1 tag is the only tag of the file.
        Case {
            name: "ID3v1 only",
            code_page: "",
            id3v2: Vec::new(),
            id3v1: full_id3v1(),
        },
    ]
}

// Plans.

/// The change that clears every field a file shows that ID3v1 can hold, and
/// the halves of their pairs: what the clear action does to the fields
/// ID3v1 holds. Custom fields are left alone.
fn clear_change(path: &Path) -> FileChange {
    let shown = tags_of(path, "before the clear");
    let id3v1_fields = [
        TagField::Title,
        TagField::Artist,
        TagField::Album,
        TagField::Year,
        TagField::Comment,
        TagField::TrackNumber,
        TagField::TrackTotal,
        TagField::Genre,
    ];
    FileChange {
        path: path.to_path_buf(),
        tag_changes: shown
            .into_iter()
            .filter(|(field, _)| id3v1_fields.contains(field))
            .map(|(field, value)| FieldChange {
                field,
                old: Some(value),
                new: None,
            })
            .collect(),
        ..FileChange::default()
    }
}

fn plan_of(changes: Vec<FileChange>) -> ChangePlan {
    ChangePlan {
        description: "Clear tags".to_string(),
        changes,
        ..ChangePlan::default()
    }
}

/// A change that sets `field` from what the file shows to `new`.
fn set_change(path: &Path, edits: &[(TagField, &str)]) -> FileChange {
    let shown = tags_of(path, "before the edit");
    FileChange {
        path: path.to_path_buf(),
        tag_changes: edits
            .iter()
            .map(|(field, new)| FieldChange {
                field: field.clone(),
                old: shown.get(field).cloned(),
                new: Some(new.to_string()),
            })
            .collect(),
        ..FileChange::default()
    }
}

/// Read `path`, set `edits` on top of what it shows, and write it back: an
/// edit made after the batch, by another program or outside the journal.
fn edit(path: &Path, edits: &[(TagField, &str)]) {
    let mut file = TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{}: the file does not read: {err}", path.display()));
    for (field, value) in edits {
        file.tags.insert(field.clone(), value.to_string());
    }
    TagEngine::write(&file)
        .unwrap_or_else(|err| panic!("{}: the write failed: {err}", path.display()));
}

// Checks.

/// The write removed the ID3v1 tag: the case is the one the issue is about.
fn assert_id3v1_removed(path: &Path, at: &str) {
    assert!(
        tail_id3v1(&bytes_of(path)).is_none(),
        "{at}: the write kept an ID3v1 tag, so the case does not reach the issue"
    );
}

/// The file has no ID3v1 tag, neither at its end nor as a block the engine
/// reads.
fn assert_no_id3v1(path: &Path, at: &str) {
    assert!(
        tail_id3v1(&bytes_of(path)).is_none(),
        "{at}: the file ends with an ID3v1 tag it did not have"
    );
    assert_eq!(
        TagEngine::read_block(path, TagBlockKind::Id3v1)
            .unwrap_or_else(|err| panic!("{at}: {err}")),
        None,
        "{at}: an ID3v1 block is read"
    );
}

/// The file ends with `id3v1` byte for byte, after the audio, and has it once.
fn assert_id3v1_back(path: &Path, id3v1: &[u8], at: &str) {
    let after = bytes_of(path);
    let tail = tail_id3v1(&after)
        .unwrap_or_else(|| panic!("{at}: the ID3v1 tag is not back at the end of the file"));
    assert!(
        tail == id3v1,
        "{at}: the ID3v1 tag put back is not the one the file had:\n  was {:?}\n  now {:?}",
        String::from_utf8_lossy(id3v1),
        String::from_utf8_lossy(tail)
    );
    let rest = &after[..after.len() - 128];
    assert!(
        tail_id3v1(rest).is_none(),
        "{at}: the file holds a second ID3v1 tag"
    );
}

/// The file ends with the audio and then `id3v1`, byte for byte.
fn assert_audio_then(path: &Path, tail: &[u8], at: &str) {
    let after = bytes_of(path);
    let expected = [mpeg_audio(), tail.to_vec()].concat();
    assert!(
        after.ends_with(&expected),
        "{at}: the file does not end with the audio and the tags after it as they were"
    );
}

// Criterion 1: the undo puts the ID3v1 tag back, byte for byte.

/// For each kind of ID3v1 tag: a write that clears every field ID3v1 holds
/// removes the tag, and its undo puts back the tag the file had, byte for
/// byte, after the audio. The fields show as before.
#[test]
fn c1_the_undo_of_a_write_that_removed_the_id3v1_tag_puts_it_back_byte_for_byte() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for case in cases() {
        run_case(&mut failed, || {
            let at = case.name;
            set_legacy_code_page(case.code_page);
            let dir = TempDir::new("c1");
            let path = dir.file("track.mp3", &case.bytes());
            let before = tags_of(&path, at);

            let mut journal = VecJournal::new();
            let plan = plan_of(vec![clear_change(&path)]);
            let batch = Executor::apply(&plan, &mut journal, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            assert_id3v1_removed(&path, at);

            Executor::undo(&mut journal, batch.id, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            assert_id3v1_back(&path, &case.id3v1, at);
            assert_audio_then(&path, &case.id3v1, at);
            assert_eq!(tags_of(&path, at), before, "{at}: the fields differ");
            set_legacy_code_page("");
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// Every field the write changed gets its old value back in two more ways:
/// an undo that overwrites a later edit of a field the batch cleared, and a
/// plain undo after a later edit of a field the batch did not touch. Both
/// put back the ID3v1 tag the file had, byte for byte.
#[test]
fn c1_an_undo_after_a_later_edit_that_restores_every_field_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    let later: [(&str, TagField, UndoMode); 2] = [
        (
            "overwrite a later title",
            TagField::Title,
            UndoMode::Overwrite,
        ),
        ("a later BPM", TagField::Bpm, UndoMode::Strict),
    ];
    for (at, field, mode) in later {
        run_case(&mut failed, || {
            let dir = TempDir::new("c1-later");
            let (bytes, v1) = full_file();
            let path = dir.file("track.mp3", &bytes);
            let before = tags_of(&path, at);

            let mut journal = VecJournal::new();
            let batch = Executor::apply(
                &plan_of(vec![clear_change(&path)]),
                &mut journal,
                &dir.roots(),
            )
            .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            assert_id3v1_removed(&path, at);
            edit(&path, &[(field.clone(), "128")]);

            Executor::undo_with_mode(&mut journal, batch.id, &dir.roots(), mode, &mut |_| {})
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            assert_id3v1_back(&path, &v1, at);
            let mut expected = before.clone();
            if field == TagField::Bpm {
                expected.insert(TagField::Bpm, "128".to_string());
            }
            assert_eq!(tags_of(&path, at), expected, "{at}: the fields differ");
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// A batch that both removes the ID3v1 block and clears every field it holds:
/// the undo leaves one ID3v1 tag, the one the file had, byte for byte.
#[test]
fn c1_the_undo_of_a_block_removal_with_cleared_fields_leaves_one_id3v1_tag() {
    let _turn = Preferences::take();
    let at = "block removal and clear";
    let dir = TempDir::new("c1-block");
    let (bytes, v1) = full_file();
    let path = dir.file("track.mp3", &bytes);
    let before = tags_of(&path, at);

    let snapshot = TagEngine::read_block(&path, TagBlockKind::Id3v1)
        .unwrap()
        .expect("the fixture has an ID3v1 block");
    let mut change = clear_change(&path);
    change.block_changes = vec![BlockChange::removal(TagBlockKind::Id3v1, snapshot)];
    let mut journal = VecJournal::new();
    let batch = Executor::apply(&plan_of(vec![change]), &mut journal, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
    assert_id3v1_removed(&path, at);

    Executor::undo(&mut journal, batch.id, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_id3v1_back(&path, &v1, at);
    assert_audio_then(&path, &v1, at);
    assert_eq!(tags_of(&path, at), before, "{at}: the fields differ");
}

/// Two batches on a stack: the first clears every field ID3v1 holds and so
/// removes the tag, the second sets a title. Undoing both, newest first, ends
/// with the ID3v1 tag the file had before the first, byte for byte.
#[test]
fn c1_undoing_a_later_batch_and_then_the_clear_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let at = "two batches";
    let dir = TempDir::new("c1-stack");
    let (bytes, v1) = full_file();
    let path = dir.file("track.mp3", &bytes);
    let before = tags_of(&path, at);

    let mut journal = VecJournal::new();
    let clear = Executor::apply(
        &plan_of(vec![clear_change(&path)]),
        &mut journal,
        &dir.roots(),
    )
    .unwrap_or_else(|err| panic!("{at}: the clear failed: {err:?}"));
    assert_id3v1_removed(&path, at);
    let second = Executor::apply(
        &plan_of(vec![set_change(&path, &[(TagField::Title, "Second")])]),
        &mut journal,
        &dir.roots(),
    )
    .unwrap_or_else(|err| panic!("{at}: the second write failed: {err:?}"));

    Executor::undo(&mut journal, second.id, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the undo of the second failed: {err:?}"));
    Executor::undo(&mut journal, clear.id, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the undo of the clear failed: {err:?}"));
    assert_id3v1_back(&path, &v1, at);
    assert_eq!(tags_of(&path, at), before, "{at}: the fields differ");
}

// Criterion 2: the same after a rename or a move, and after a restart.

/// The batch clears every field ID3v1 holds and renames or moves the file.
/// The undo moves it back and puts the ID3v1 tag back, byte for byte.
#[test]
fn c2_the_undo_of_a_write_with_a_rename_or_move_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    // 245 bytes in UTF-8: long, but inside the 255-byte limit of ext4 on Linux.
    let long_name = format!("{}.mp3", "Длинное имя ".repeat(11).trim_end());
    assert!(
        long_name.len() <= 255,
        "the long name must fit in 255 bytes"
    );
    let targets: [(&str, Vec<&str>); 4] = [
        ("rename to a non-ASCII name", vec!["Ёлка - Песня ÄÖ.mp3"]),
        (
            "move into new folders",
            vec!["Moved Folder", "Deeper", "track.mp3"],
        ),
        ("rename that changes only the case", vec!["TRACK.mp3"]),
        ("rename to a long name", vec![long_name.as_str()]),
    ];
    for (at, parts) in targets {
        run_case(&mut failed, || {
            let dir = TempDir::new("c2-rename");
            let (bytes, v1) = full_file();
            let path = dir.file("track.mp3", &bytes);
            let before = tags_of(&path, at);
            let target = parts
                .iter()
                .fold(dir.0.clone(), |path, part| path.join(part));

            let mut change = clear_change(&path);
            change.rename_to = Some(target.clone());
            let mut journal = VecJournal::new();
            let batch = Executor::apply(&plan_of(vec![change]), &mut journal, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            assert_id3v1_removed(&target, at);

            Executor::undo(&mut journal, batch.id, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            let names: Vec<_> = std::fs::read_dir(&dir.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(
                names,
                vec![std::ffi::OsString::from("track.mp3")],
                "{at}: the file is not back under its own name alone"
            );
            assert_id3v1_back(&path, &v1, at);
            assert_eq!(tags_of(&path, at), before, "{at}: the fields differ");
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// The batch is applied, the app closes (the SQLite journal is dropped) and
/// opens again (the journal is opened from its file), and then the batch is
/// undone: the ID3v1 tag comes back byte for byte. One file is in
/// windows-1251 with zero bytes and a genre byte above 127, which a journal
/// must keep as bytes; the other is also moved into a new folder.
#[test]
fn c2_the_undo_after_a_restart_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    let windows_1251 = cases()
        .into_iter()
        .find(|case| case.code_page == "windows-1251")
        .unwrap();
    let mut cyrillic = windows_1251.id3v1.clone();
    cyrillic[127] = 0xFF; // No genre, by the standard.
    let runs = [
        (
            Case {
                name: "windows-1251, no genre",
                id3v1: cyrillic,
                ..windows_1251
            },
            false,
        ),
        (
            Case {
                name: "plain, moved",
                code_page: "",
                id3v2: full_id3v2(),
                id3v1: full_id3v1(),
            },
            true,
        ),
    ];
    for (case, moved) in runs {
        run_case(&mut failed, || {
            let at = case.name;
            set_legacy_code_page(case.code_page);
            let dir = TempDir::new("c2-restart");
            let path = dir.file("track.mp3", &case.bytes());
            let before = tags_of(&path, at);
            let mut change = clear_change(&path);
            if moved {
                change.rename_to = Some(dir.0.join("Artist").join("Moved.mp3"));
            }

            let mut journal = SqliteJournal::open(&dir.db()).unwrap();
            let batch = Executor::apply(&plan_of(vec![change]), &mut journal, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            assert_id3v1_removed(
                &dir.0.join(if moved {
                    "Artist/Moved.mp3"
                } else {
                    "track.mp3"
                }),
                at,
            );
            drop(journal);

            let mut journal = SqliteJournal::open(&dir.db()).unwrap();
            assert_eq!(journal.batches().unwrap().len(), 1, "{at}");
            Executor::undo(&mut journal, batch.id, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            assert_id3v1_back(&path, &case.id3v1, at);
            assert_audio_then(&path, &case.id3v1, at);
            assert_eq!(tags_of(&path, at), before, "{at}: the fields differ");
            set_legacy_code_page("");
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

// Criterion 3: a failed or cancelled batch is rolled back with its ID3v1 tag.

/// Two files whose fields are all cleared, `a` first. Both start with the
/// ID3v1 tag of [`full_id3v1`], `a` with the genre only that tag holds.
fn two_files(dir: &TempDir) -> (PathBuf, Vec<u8>, PathBuf, Vec<u8>) {
    let case = cases()
        .into_iter()
        .find(|case| case.name == "genre only in ID3v1")
        .unwrap();
    let a = dir.file("a.mp3", &case.bytes());
    let (b_bytes, _) = full_file();
    let b = dir.file("b.mp3", &b_bytes);
    (a, case.id3v1, b, b_bytes)
}

/// A cancel after two of three files were written: the batch stops, nothing
/// is journaled, and both written files have their ID3v1 tag back byte for
/// byte. The third file is not touched.
#[test]
fn c3_a_cancel_after_the_first_writes_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let at = "cancel";
    let dir = TempDir::new("c3-cancel");
    let (a, a_v1, b, b_bytes) = two_files(&dir);
    let b_v1 = full_id3v1();
    let c = dir.file("c.mp3", &b_bytes);
    let before_a = tags_of(&a, at);
    let before_b = tags_of(&b, at);
    let plan = plan_of(vec![clear_change(&a), clear_change(&b), clear_change(&c)]);

    let cancel = AtomicBool::new(false);
    let mut journal = VecJournal::new();
    let mut cancelled = false;
    let result = Executor::apply_with(
        &plan,
        &mut journal,
        &dir.roots(),
        &mut |progress| {
            // The preflight reads come first, then one step a file. The flag is
            // read after a step, so set as the second file is reported, the
            // batch stops after it.
            if progress.done == plan.changes.len() + 1 {
                assert_id3v1_removed(&a, "the first file once written");
                cancel.store(true, Ordering::SeqCst);
                cancelled = true;
            }
        },
        &cancel,
    );
    assert!(cancelled, "{at}: the cancel was never set");
    assert!(
        matches!(result, Err(PlanError::Cancelled)),
        "{at}: {result:?}"
    );
    assert!(journal.batches().unwrap().is_empty(), "{at}: journaled");
    assert_id3v1_back(&a, &a_v1, "cancel, the first file");
    assert_eq!(tags_of(&a, at), before_a, "{at}: the fields of a differ");
    assert_id3v1_back(&b, &b_v1, "cancel, the second file");
    assert_eq!(tags_of(&b, at), before_b, "{at}: the fields of b differ");
    assert!(bytes_of(&c) == b_bytes, "{at}: the third file changed");
}

/// A write that fails on the second file after the first was written (the
/// second file became read-only): the rollback gives the first file its
/// ID3v1 tag back byte for byte.
#[test]
fn c3_a_failure_after_the_first_write_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let at = "failure";
    let dir = TempDir::new("c3-failure");
    let (a, a_v1, b, b_bytes) = two_files(&dir);
    let before = tags_of(&a, at);
    let plan = plan_of(vec![clear_change(&a), clear_change(&b)]);
    let set_read_only = |read_only: bool| {
        let mut permissions = std::fs::metadata(&b).unwrap().permissions();
        permissions.set_readonly(read_only);
        std::fs::set_permissions(&b, permissions).unwrap();
    };

    let mut injected = false;
    let mut journal = VecJournal::new();
    let result = Executor::apply_with(
        &plan,
        &mut journal,
        &dir.roots(),
        &mut |progress| {
            // The step of the second file is reported: the first is written.
            if !injected && progress.done == plan.changes.len() + 1 {
                injected = true;
                assert_id3v1_removed(&a, "the first file once written");
                set_read_only(true);
            }
        },
        &AtomicBool::new(false),
    );
    set_read_only(false);
    assert!(injected, "{at}: the failure was never injected");
    let error = result.expect_err("the batch went through over a read-only file");
    assert!(
        !matches!(error, PlanError::RollbackIncomplete { .. }),
        "{at}: the rollback is incomplete: {error:?}"
    );

    assert!(journal.batches().unwrap().is_empty(), "{at}: journaled");
    assert_id3v1_back(&a, &a_v1, at);
    assert_eq!(tags_of(&a, at), before, "{at}: the fields differ");
    assert!(bytes_of(&b) == b_bytes, "{at}: the second file changed");
}

/// A failure whose rollback cannot reach the files leaves the batch in the
/// journal as interrupted (#659). Undone after a restart, it gives the file
/// it wrote its ID3v1 tag back byte for byte.
#[test]
fn c3_an_interrupted_batch_undone_after_a_restart_puts_the_id3v1_tag_back() {
    let _turn = Preferences::take();
    let at = "interrupted";
    let dir = TempDir::new("c3-interrupted");
    let (a, a_v1, b, _) = two_files(&dir);
    let saved = [dir.0.join("saved-a.bin"), dir.0.join("saved-b.bin")];
    let before_a = tags_of(&a, at);
    let before_b = tags_of(&b, at);
    let plan = plan_of(vec![clear_change(&a), clear_change(&b)]);

    let mut injected = false;
    let mut journal = SqliteJournal::open(&dir.db()).unwrap();
    let result = Executor::apply_with(
        &plan,
        &mut journal,
        &dir.roots(),
        &mut |progress| {
            if !injected && progress.done == plan.changes.len() + 1 {
                injected = true;
                for (from, to) in [(&a, &saved[0]), (&b, &saved[1])] {
                    std::fs::rename(from, to).unwrap();
                    std::fs::create_dir(from).unwrap();
                }
            }
        },
        &AtomicBool::new(false),
    );
    assert!(injected, "{at}: the failure was never injected");
    assert!(
        matches!(result, Err(PlanError::RollbackIncomplete { .. })),
        "{at}: {result:?}"
    );
    drop(journal);
    for (path, from) in [(&a, &saved[0]), (&b, &saved[1])] {
        std::fs::remove_dir(path).unwrap();
        std::fs::rename(from, path).unwrap();
    }
    assert_id3v1_removed(&a, "the first file once written");

    let mut journal = SqliteJournal::open(&dir.db()).unwrap();
    let batch = journal.batches().unwrap().pop().expect("the batch is kept");
    assert!(batch.interrupted, "{at}: the batch is not interrupted");
    Executor::undo(&mut journal, batch.id, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_id3v1_back(&a, &a_v1, at);
    assert_eq!(tags_of(&a, at), before_a, "{at}: the fields of a differ");
    assert!(
        tail_id3v1(&bytes_of(&b)).is_some(),
        "{at}: the file the batch never wrote lost its ID3v1 tag"
    );
    assert_eq!(tags_of(&b, at), before_b, "{at}: the fields of b differ");
}

// Criterion 4: an undo that keeps the newer values.

/// After the clear, the title is edited. An undo that keeps it restores the
/// other fields and puts an ID3v1 tag back that holds the kept title and the
/// old values of the rest, the way an ordinary write keeps ID3v1 in step.
#[test]
fn c4_an_undo_that_keeps_a_newer_title_puts_the_id3v1_tag_back_with_it() {
    let _turn = Preferences::take();
    let at = "keep the newer title";
    let dir = TempDir::new("c4-keep");
    let (bytes, _) = full_file();
    let path = dir.file("track.mp3", &bytes);
    let before = tags_of(&path, at);

    let mut journal = VecJournal::new();
    let batch = Executor::apply(
        &plan_of(vec![clear_change(&path)]),
        &mut journal,
        &dir.roots(),
    )
    .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
    assert_id3v1_removed(&path, at);
    edit(&path, &[(TagField::Title, "Later")]);

    let report = Executor::undo_with_mode(
        &mut journal,
        batch.id,
        &dir.roots(),
        UndoMode::KeepChanged,
        &mut |_| {},
    )
    .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_eq!(
        report.kept,
        vec![KeptField {
            path: path.clone(),
            field: TagField::Title,
        }],
        "{at}"
    );
    let mut expected = before.clone();
    expected.insert(TagField::Title, "Later".to_string());
    assert_eq!(tags_of(&path, at), expected, "{at}: the fields differ");

    let after = bytes_of(&path);
    let tail = tail_id3v1(&after)
        .unwrap_or_else(|| panic!("{at}: the ID3v1 tag is not back at the end of the file"));
    assert_eq!(
        read_v1(tail),
        V1Fields {
            title: "Later".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            year: "2020".to_string(),
            comment: "Note".to_string(),
            track: Some(5),
            genre: 17,
        },
        "{at}: the ID3v1 tag is not in step with the fields"
    );
    assert!(
        tail_id3v1(&after[..after.len() - 128]).is_none(),
        "{at}: the file holds a second ID3v1 tag"
    );
}

/// After the clear, every cleared field is edited. An undo that keeps them
/// restores no field of the file, and adds no ID3v1 tag to it.
#[test]
fn c4_an_undo_that_keeps_every_field_adds_no_id3v1_tag() {
    let _turn = Preferences::take();
    let at = "keep every field";
    let dir = TempDir::new("c4-none");
    let (bytes, _) = full_file();
    let path = dir.file("track.mp3", &bytes);

    let mut journal = VecJournal::new();
    let change = clear_change(&path);
    let cleared: Vec<TagField> = change.tag_changes.iter().map(|c| c.field.clone()).collect();
    let batch = Executor::apply(&plan_of(vec![change]), &mut journal, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
    assert_id3v1_removed(&path, at);
    let newer = [
        (TagField::Title, "New Title"),
        (TagField::Artist, "New Artist"),
        (TagField::Album, "New Album"),
        (TagField::Year, "1999"),
        (TagField::Comment, "New note"),
        (TagField::TrackNumber, "7"),
        (TagField::Genre, "Jazz"),
    ];
    for (field, _) in &newer {
        assert!(cleared.contains(field), "{at}: {field:?} was not cleared");
    }
    edit(&path, &newer);
    let edited = tags_of(&path, at);

    let report = Executor::undo_with_mode(
        &mut journal,
        batch.id,
        &dir.roots(),
        UndoMode::KeepChanged,
        &mut |_| {},
    )
    .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_eq!(report.kept.len(), cleared.len(), "{at}: {report:?}");
    assert_eq!(tags_of(&path, at), edited, "{at}: a kept field changed");
    assert_no_id3v1(&path, at);
}

// Criterion 5: no ID3v1 tag where there was none.

/// An MP3 with the ID3v2 tag of [`full_id3v2`] and no ID3v1 tag.
fn id3v2_only() -> Vec<u8> {
    [full_id3v2(), mpeg_audio()].concat()
}

/// A write that sets the fields ID3v1 holds on a file without an ID3v1 tag
/// adds none, and neither does its undo.
#[test]
fn c5_a_write_and_its_undo_add_no_id3v1_tag() {
    let _turn = Preferences::take();
    let at = "set fields";
    let dir = TempDir::new("c5-write");
    let path = dir.file("track.mp3", &id3v2_only());
    let before = tags_of(&path, at);

    let mut journal = VecJournal::new();
    let plan = plan_of(vec![set_change(
        &path,
        &[
            (TagField::Title, "New Title"),
            (TagField::Artist, "New Artist"),
            (TagField::Genre, "Jazz"),
        ],
    )]);
    let batch = Executor::apply(&plan, &mut journal, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
    assert_no_id3v1(&path, "after the write");

    Executor::undo(&mut journal, batch.id, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_no_id3v1(&path, "after the undo");
    assert_eq!(tags_of(&path, at), before, "{at}: the fields differ");
}

/// A write that clears every field on a file without an ID3v1 tag, undone in
/// each mode, the two that meet a later edit after one: no undo adds an ID3v1
/// tag.
#[test]
fn c5_an_undo_adds_no_id3v1_tag_to_a_file_that_had_none() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
        run_case(&mut failed, || {
            let at = format!("{mode:?}");
            let dir = TempDir::new("c5-undo");
            let path = dir.file("track.mp3", &id3v2_only());

            let mut journal = VecJournal::new();
            let batch = Executor::apply(
                &plan_of(vec![clear_change(&path)]),
                &mut journal,
                &dir.roots(),
            )
            .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            assert_no_id3v1(&path, &format!("{at}, after the write"));
            if mode != UndoMode::Strict {
                edit(&path, &[(TagField::Title, "Later")]);
            }

            Executor::undo_with_mode(&mut journal, batch.id, &dir.roots(), mode, &mut |_| {})
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            assert_no_id3v1(&path, &format!("{at}, after the undo"));
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// One batch over two files that it clears: one had an ID3v1 tag, one did
/// not. The undo gives the one without no ID3v1 tag, and the one with its own
/// tag back byte for byte.
#[test]
fn c5_a_batch_over_files_with_and_without_id3v1_gives_each_back_its_own() {
    let _turn = Preferences::take();
    let at = "two files";
    let dir = TempDir::new("c5-mixed");
    let (with_bytes, v1) = full_file();
    let without = dir.file("a without.mp3", &id3v2_only());
    let with = dir.file("b with.mp3", &with_bytes);

    let mut journal = VecJournal::new();
    let batch = Executor::apply(
        &plan_of(vec![clear_change(&without), clear_change(&with)]),
        &mut journal,
        &dir.roots(),
    )
    .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
    assert_id3v1_removed(&with, at);

    Executor::undo(&mut journal, batch.id, &dir.roots())
        .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_no_id3v1(&without, "the file that had none");
    assert_id3v1_back(&with, &v1, "the file that had one");
}

/// A batch on a file that lost its ID3v1 tag to an earlier batch: its undo
/// does not add one, since the file had none before it. Two ways to lose it:
/// a write that cleared every field it holds, and the remove-tag action.
#[test]
fn c5_undoing_a_later_batch_adds_no_id3v1_tag() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for removal in ["clear", "remove-tag action"] {
        run_case(&mut failed, || {
            let at = removal;
            let dir = TempDir::new("c5-later");
            let (bytes, _) = full_file();
            let path = dir.file("track.mp3", &bytes);

            let mut journal = VecJournal::new();
            let first = if removal == "clear" {
                clear_change(&path)
            } else {
                let snapshot = TagEngine::read_block(&path, TagBlockKind::Id3v1)
                    .unwrap()
                    .expect("the fixture has an ID3v1 block");
                FileChange {
                    path: path.clone(),
                    block_changes: vec![BlockChange::removal(TagBlockKind::Id3v1, snapshot)],
                    ..FileChange::default()
                }
            };
            Executor::apply(&plan_of(vec![first]), &mut journal, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the first batch failed: {err:?}"));
            assert_id3v1_removed(&path, at);
            let second = Executor::apply(
                &plan_of(vec![set_change(&path, &[(TagField::Title, "Second")])]),
                &mut journal,
                &dir.roots(),
            )
            .unwrap_or_else(|err| panic!("{at}: the second batch failed: {err:?}"));
            assert_no_id3v1(&path, &format!("{at}, after the second batch"));

            Executor::undo(&mut journal, second.id, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            assert_no_id3v1(&path, &format!("{at}, after its undo"));
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

// Criterion 6: a Lyrics3 block or an APE tag in front of the ID3v1 tag.

/// The Lyrics3 blocks criterion 6 names, by version.
fn lyrics_blocks() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("Lyrics3v1", lyrics3v1("La la la\r\nLa la")),
        (
            "Lyrics3v2",
            lyrics3v2(&[
                ("IND", "10"),
                ("LYR", "La la la\r\nLa la"),
                ("ETT", "Lyrics Title"),
                ("EAR", "Lyrics Artist"),
            ]),
        ),
    ]
}

/// An APE tag the clear keeps (criterion 6 as clarified): it holds an item
/// that is not text, a front cover by the APEv2 convention (a file name, a
/// zero byte, then the image), beside ReplayGain text items, as a gain tool
/// writes them.
fn ape_blocks() -> Vec<(&'static str, Vec<u8>)> {
    let cover = [
        b"cover.png\0".as_slice(),
        b"\x89PNG\r\n\x1a\n",
        b"\0\0\0\rIHDR not a real image",
    ]
    .concat();
    vec![(
        "APEv2 with a cover and ReplayGain items",
        ape_tag(&[
            ("REPLAYGAIN_TRACK_GAIN", b"-6.20 dB", 0),
            ("Cover Art (Front)", &cover, APE_BINARY),
            ("REPLAYGAIN_TRACK_PEAK", b"0.988525", 0),
        ]),
    )]
}

/// `block` ends at `end` of `file`, as it was, with the audio right before
/// it: byte for byte for a Lyrics3 block; for an APE tag, one that holds
/// each item of `block` that is not text, as it was. Its text items may go
/// (#656), so they are not checked.
fn assert_block_ends_at(file: &[u8], end: usize, block: &[u8], at: &str) {
    let start = if block.starts_with(b"APETAGEX") {
        assert_eq!(count(file, b"APETAGEX"), 2, "{at}: not one APE tag");
        let (start, items) = ape_ending_at(file, end, at);
        let (_, expected) = ape_ending_at(block, block.len(), "the fixture");
        let binary: Vec<&ApeItem> = expected
            .iter()
            .filter(|(_, _, flags)| flags & 0b110 == APE_BINARY)
            .collect();
        assert!(!binary.is_empty(), "{at}: the fixture has no binary item");
        for item in binary {
            assert!(
                items.contains(item),
                "{at}: the APE item {:?} is not kept as it was",
                item.0
            );
        }
        start
    } else {
        assert_eq!(
            count(file, b"LYRICSBEGIN"),
            1,
            "{at}: not one Lyrics3 block"
        );
        assert!(
            file[..end].ends_with(block),
            "{at}: the Lyrics3 block is not where it was, byte for byte"
        );
        end - block.len()
    };
    assert!(
        file[..start].ends_with(&mpeg_audio()),
        "{at}: the audio before the block changed"
    );
}

/// The write that clears every field ID3v1 holds keeps each block that was
/// in front of the ID3v1 tag, now at the end of the file, after the audio.
fn the_write_keeps(blocks: Vec<(&'static str, Vec<u8>)>) {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for (name, block) in blocks {
        run_case(&mut failed, || {
            let at = format!("{name}, after the write");
            let dir = TempDir::new("c6-write");
            let bytes = [full_id3v2(), mpeg_audio(), block.clone(), full_id3v1()].concat();
            let path = dir.file("track.mp3", &bytes);

            let mut journal = VecJournal::new();
            Executor::apply(
                &plan_of(vec![clear_change(&path)]),
                &mut journal,
                &dir.roots(),
            )
            .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            assert_id3v1_removed(&path, &at);
            let after = bytes_of(&path);
            assert_block_ends_at(&after, after.len(), &block, &at);
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// The undo of that write puts the ID3v1 tag back after each block, byte for
/// byte, and the block is as it was, between the audio and the ID3v1 tag.
fn the_undo_keeps(blocks: Vec<(&'static str, Vec<u8>)>) {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for (name, block) in blocks {
        run_case(&mut failed, || {
            let at = format!("{name}, after the undo");
            let dir = TempDir::new("c6-undo");
            let v1 = full_id3v1();
            let bytes = [full_id3v2(), mpeg_audio(), block.clone(), v1.clone()].concat();
            let path = dir.file("track.mp3", &bytes);
            let before = tags_of(&path, &at);

            let mut journal = VecJournal::new();
            let batch = Executor::apply(
                &plan_of(vec![clear_change(&path)]),
                &mut journal,
                &dir.roots(),
            )
            .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            Executor::undo(&mut journal, batch.id, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));

            assert_id3v1_back(&path, &v1, &at);
            let after = bytes_of(&path);
            assert_block_ends_at(&after, after.len() - 128, &block, &at);
            assert_eq!(tags_of(&path, &at), before, "{at}: the fields differ");
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

#[test]
fn c6_the_write_keeps_a_lyrics3_block_in_front_of_the_id3v1_tag() {
    the_write_keeps(lyrics_blocks());
}

#[test]
fn c6_the_undo_puts_the_id3v1_tag_back_after_the_lyrics3_block() {
    the_undo_keeps(lyrics_blocks());
}

#[test]
fn c6_the_write_keeps_an_ape_tag_in_front_of_the_id3v1_tag() {
    the_write_keeps(ape_blocks());
}

#[test]
fn c6_the_undo_puts_the_id3v1_tag_back_after_the_ape_tag() {
    the_undo_keeps(ape_blocks());
}

// Criterion 8: the undo puts back only an ID3v1 tag the batch removed.

/// A batch changes only the title, so the write keeps the ID3v1 tag. Then
/// something outside the batch removes that tag (the last 128 bytes are cut
/// off). The undo of the batch gives the title its old value and adds no
/// ID3v1 tag: the batch did not remove it. With a `VecJournal`, and with an
/// SQLite journal opened again from its file before the undo.
#[test]
fn c8_the_undo_does_not_put_back_an_id3v1_tag_removed_outside_the_batch() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for sqlite in [false, true] {
        run_case(&mut failed, || {
            let at = if sqlite {
                "sqlite journal"
            } else {
                "vec journal"
            };
            let dir = TempDir::new("c8");
            let (bytes, _) = full_file();
            let path = dir.file("track.mp3", &bytes);
            let plan = plan_of(vec![set_change(&path, &[(TagField::Title, "New Title")])]);

            let mut vec_journal = VecJournal::new();
            let mut sqlite_journal = sqlite.then(|| SqliteJournal::open(&dir.db()).unwrap());
            let journal: &mut dyn UndoJournal = match sqlite_journal.as_mut() {
                Some(journal) => journal,
                None => &mut vec_journal,
            };
            let batch = Executor::apply(&plan, journal, &dir.roots())
                .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
            let written = bytes_of(&path);
            let tail = tail_id3v1(&written)
                .unwrap_or_else(|| panic!("{at}: the write removed the ID3v1 tag"));
            assert_eq!(
                read_v1(tail).title,
                "New Title",
                "{at}: the ID3v1 tag is not in step"
            );

            // Removed outside the batch.
            std::fs::write(&path, &written[..written.len() - 128]).unwrap();
            assert_no_id3v1(&path, &format!("{at}, after the removal"));

            if sqlite {
                drop(sqlite_journal.take());
                let mut journal = SqliteJournal::open(&dir.db()).unwrap();
                Executor::undo(&mut journal, batch.id, &dir.roots())
                    .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            } else {
                Executor::undo(&mut vec_journal, batch.id, &dir.roots())
                    .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            }
            assert_no_id3v1(&path, &format!("{at}, after the undo"));
            assert_eq!(
                tags_of(&path, at).get(&TagField::Title).map(String::as_str),
                Some("Title"),
                "{at}: the title is not the old one"
            );
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}
