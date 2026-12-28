//! #1087: the undo of an edit gives the ID3v1 tag of an MP3 or AAC its own values
//! back, and not those of the ID3v2 tag. The numbers in the names are the acceptance
//! criteria of the issue. A test with `guard` in its name holds what the app did
//! before the issue too.
//!
//! The files are built from bytes by the rules of the formats. Every value of the
//! ID3v1 tag differs from the one of the ID3v2 tag. The ID3v1 tag is read from the
//! last 128 bytes of the file, not through the app.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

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

use std::ops::Range;
use std::path::{Path, PathBuf};

use audio_harness::Format::{Aac, MonkeysAudio, Mp3, Musepack7, Musepack8, WavPack};
use audio_harness::{file, run, short, undo, Format, Tags};
use audio_harness::{
    use_the_journal_of_an_older_version, KEEP, OVERWRITE, STRICT, WITHOUT_MISSING,
};
use lyrics_fixture::*;
use lyrics_harness::*;
use serde_json::Value;
use tagrex_commands::{App, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{CoverArt, TagEngine, TagField, TagMap};
use undo_harness::{code, cover, history};

const BOTH: [Format; 2] = [Mp3, Aac];

// ---------------------------------------------------------------------------
// The ID3v1 tag
// ---------------------------------------------------------------------------

/// An ID3v1 tag by the standard: `TAG`, title 30, artist 30, album 30, year 4,
/// comment 30 (in ID3v1.1 28, a zero byte and the track), genre 1.
#[derive(Clone)]
struct V1 {
    title: Vec<u8>,
    artist: Vec<u8>,
    album: Vec<u8>,
    year: Vec<u8>,
    comment: Vec<u8>,
    track: Option<u8>,
    genre: u8,
    /// The byte after each text: zero by the standard, a space in some files.
    pad: u8,
}

/// The values of the ID3v1 tag that most tests use. 17 is Rock in the list of the
/// standard.
fn old_v1() -> V1 {
    V1 {
        title: b"Old title".to_vec(),
        artist: b"Old artist".to_vec(),
        album: b"Old album".to_vec(),
        year: b"1987".to_vec(),
        comment: b"Old note".to_vec(),
        track: Some(9),
        genre: 17,
        pad: 0,
    }
}

/// What an ID3v1 tag that says the same as the ID3v2 tag holds. 18 is Techno.
fn copied_v1() -> V1 {
    V1 {
        title: b"Main title".to_vec(),
        artist: b"Main artist".to_vec(),
        album: b"Main album".to_vec(),
        year: b"2021".to_vec(),
        comment: b"Main note".to_vec(),
        track: Some(5),
        genre: 18,
        pad: 0,
    }
}

fn empty_v1(pad: u8, genre: u8) -> V1 {
    V1 {
        title: Vec::new(),
        artist: Vec::new(),
        album: Vec::new(),
        year: Vec::new(),
        comment: Vec::new(),
        track: None,
        genre,
        pad,
    }
}

impl V1 {
    fn bytes(&self) -> Vec<u8> {
        let field = |text: &[u8], len: usize| {
            assert!(text.len() <= len, "a value is too long for its field");
            let mut out = text.to_vec();
            out.resize(len, self.pad);
            out
        };
        let mut out = b"TAG".to_vec();
        out.extend(field(&self.title, 30));
        out.extend(field(&self.artist, 30));
        out.extend(field(&self.album, 30));
        out.extend(field(&self.year, 4));
        match self.track {
            Some(track) => {
                out.extend(field(&self.comment, 28));
                out.extend([0, track]);
            }
            None => out.extend(field(&self.comment, 30)),
        }
        out.push(self.genre);
        assert_eq!(out.len(), 128);
        out
    }

    /// The same tag with a later value of one field.
    fn with(&self, field: &str, value: &[u8]) -> Self {
        let mut v1 = self.clone();
        match field {
            "title" => v1.title = value.to_vec(),
            "artist" => v1.artist = value.to_vec(),
            "album" => v1.album = value.to_vec(),
            "year" => v1.year = value.to_vec(),
            "comment" => v1.comment = value.to_vec(),
            "track" => v1.track = Some(value[0]),
            "genre" => v1.genre = value[0],
            other => panic!("ID3v1 has no {other}"),
        }
        v1
    }
}

/// Where an ID3v1.1 tag has the value of a field.
const PLACES: [(&str, Range<usize>); 7] = [
    ("title", 3..33),
    ("artist", 33..63),
    ("album", 63..93),
    ("year", 93..97),
    ("comment", 97..125),
    ("track", 125..127),
    ("genre", 127..128),
];

/// What a reader finds in the tag: each value without its padding.
fn values(tag: &[u8]) -> Vec<(&'static str, String)> {
    let numbered = tag[125] == 0 && tag[126] != 0;
    let read = |(name, place): &(&'static str, Range<usize>)| {
        let bytes = match *name {
            "genre" => return (*name, tag[127].to_string()),
            "track" if numbered => return (*name, tag[126].to_string()),
            "track" => return (*name, "none".to_string()),
            "comment" if !numbered => &tag[97..127],
            _ => &tag[place.clone()],
        };
        let end = bytes.iter().position(|byte| *byte == 0);
        let text = bytes[..end.unwrap_or(bytes.len())].trim_ascii_end();
        (*name, text.escape_ascii().to_string())
    };
    PLACES.iter().map(read).collect()
}

/// The kinds of ID3v1 tag that there are in files, each with a name.
fn shapes() -> Vec<(&'static str, V1)> {
    let genre = |genre| V1 { genre, ..old_v1() };
    let version_1_0 = V1 {
        comment: b"A comment of exactly 30 bytes!".to_vec(),
        track: None,
        ..old_v1()
    };
    let full = V1 {
        title: b"A title of just thirty letters".to_vec(),
        artist: b"An artist of 30 letters, too..".to_vec(),
        album: b"A title that ID3v1 cuts after ".to_vec(),
        comment: b"A note of twenty-eight bytes".to_vec(),
        ..old_v1()
    };
    vec![
        ("padded with zeros", old_v1()),
        (
            "padded with spaces",
            V1 {
                pad: b' ',
                ..old_v1()
            },
        ),
        (
            "spaces, then zeros",
            V1 {
                title: b"Old title   ".to_vec(),
                artist: b"  Old artist ".to_vec(),
                ..old_v1()
            },
        ),
        ("version 1.0, a comment of 30 bytes", version_1_0.clone()),
        (
            "version 1.0, padded with spaces",
            V1 {
                pad: b' ',
                comment: b"Old note".to_vec(),
                ..version_1_0
            },
        ),
        ("version 1.1, every field full", full),
        (
            "bytes after the end of a value",
            V1 {
                title: b"Old\0rest of a longer title".to_vec(),
                album: b"\0no album, but bytes".to_vec(),
                comment: b"Old note\0\0\0more".to_vec(),
                ..old_v1()
            },
        ),
        (
            "windows-1251",
            V1 {
                title: cp1251("Старое название"),
                artist: cp1251("Исполнитель"),
                album: cp1251("Ёлка"),
                comment: cp1251("Заметка"),
                ..old_v1()
            },
        ),
        (
            "bytes that are Shift JIS",
            V1 {
                title: b"\x83\x5E\x83\x43\x83\x67\x83\x8B".to_vec(),
                ..old_v1()
            },
        ),
        ("a genre number out of the list", genre(200)),
        ("no genre", genre(255)),
        ("the first genre", genre(0)),
        (
            "a year that is not a number",
            V1 {
                year: b"19??".to_vec(),
                ..old_v1()
            },
        ),
        (
            "the last track number",
            V1 {
                track: Some(255),
                ..old_v1()
            },
        ),
        (
            "only an album",
            V1 {
                album: b"Old album".to_vec(),
                ..empty_v1(0, 255)
            },
        ),
        ("no values", empty_v1(0, 255)),
        ("no values, all zeros", empty_v1(0, 0)),
        ("no values, all spaces", empty_v1(b' ', 255)),
        (
            "the values of the ID3v2 tag, padded with spaces",
            V1 {
                pad: b' ',
                ..copied_v1()
            },
        ),
    ]
}

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

/// The values of the ID3v2 tag: one for each field that ID3v1 has, and some more.
const MAIN: [(&str, &str); 12] = [
    ("title", "Main title"),
    ("artist", "Main artist"),
    ("album", "Main album"),
    ("year", "2021"),
    ("track", "5/12"),
    ("genre", "Techno"),
    ("comment", "Main note"),
    ("albumartist", "Main album artist"),
    ("bpm", "128"),
    ("composer", "Main composer"),
    ("isrc", "USRC17607839"),
    ("custom:MOOD", "Main mood"),
];

fn frame(version: u8, field: &str, value: &str) -> Vec<u8> {
    let id: &[u8; 4] = match field {
        "title" => b"TIT2",
        "artist" => b"TPE1",
        "album" => b"TALB",
        "year" if version == 4 => b"TDRC",
        "year" => b"TYER",
        "track" => b"TRCK",
        "genre" => b"TCON",
        "albumartist" => b"TPE2",
        "bpm" => b"TBPM",
        "composer" => b"TCOM",
        "isrc" => b"TSRC",
        "custom:MOOD" => {
            return id3_frame(version, b"TXXX", &txxx_utf16("MOOD", value));
        }
        "comment" => {
            let body = [b"\x01eng".to_vec(), utf16(""), vec![0, 0], utf16(value)];
            return id3_frame(version, b"COMM", &body.concat());
        }
        other => panic!("no frame for {other}"),
    };
    id3_frame(version, id, &text_utf16(value))
}

fn image_frame(version: u8) -> Vec<u8> {
    let image = mka_fixture::jpeg_bytes(1);
    let body = [b"\0image/jpeg\0\x03\0".to_vec(), image].concat();
    id3_frame(version, b"APIC", &body)
}

/// The ID3v2 tag with [`MAIN`], but with the values of `other` where it has any.
fn id3v2_but(version: u8, other: &[Edit]) -> Vec<u8> {
    let frames = MAIN.iter().filter_map(|(field, value)| {
        let mut found = other.iter().rev();
        let value = match found.find(|(name, _)| name == field) {
            Some((_, other)) => (*other)?,
            None => value,
        };
        // The total of the tracks is in the same frame.
        let value = match *field == "track" && !value.contains('/') {
            true => format!("{value}/12"),
            false => value.to_string(),
        };
        Some(frame(version, field, &value))
    });
    id3_tag(version, &frames.collect::<Vec<_>>())
}

fn main_id3v2(version: u8) -> Vec<u8> {
    id3v2_but(version, &[])
}

/// The audio of a file with no tag.
fn sound(format: Format) -> Vec<u8> {
    file(format, &short(format), &Tags::default())
}

fn ape() -> Vec<u8> {
    let text = |key: &str, value: &str| (key.to_string(), value.as_bytes().to_vec(), 0);
    ape_tag(&[
        text("Title", "Название в APE"),
        text("Album", "APE album"),
        text("MOOD", "APE mood"),
    ])
}

fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn tail(bytes: &[u8]) -> Option<Vec<u8>> {
    let tail = &bytes[bytes.len() - 128..];
    tail.starts_with(b"TAG").then(|| tail.to_vec())
}

/// The ID3v1 tag of a file.
fn v1_of(path: &Path) -> Option<Vec<u8>> {
    tail(&read_file(path))
}

fn tags(path: &Path) -> TagMap {
    TagEngine::read(path).unwrap().tags
}

fn covers(path: &Path) -> Vec<CoverArt> {
    TagEngine::read_covers(path).unwrap()
}

// ---------------------------------------------------------------------------
// The batches
// ---------------------------------------------------------------------------

type Edit<'a> = (&'a str, Option<&'a str>);

const ARTIST: Edit = ("artist", Some("New artist"));

fn edits_of(path: &Path, edits: &[Edit]) -> Vec<TagEditDto> {
    let edit = |(field, value): &Edit| TagEditDto {
        path: key(path),
        field: field.to_string(),
        value: value.map(str::to_string),
    };
    edits.iter().map(edit).collect()
}

fn plan_of(app: &App, path: &Path, edits: &[Edit]) -> PlanDto {
    let plan = app.preview_tag_edits(&edits_of(path, edits)).unwrap();
    assert_eq!(plan.changes.len(), 1, "the edits change the file");
    assert_eq!(plan.changes[0].tag_changes.len(), edits.len(), "{edits:?}");
    plan
}

/// `tags` with these edits.
fn edited(tags: &TagMap, edits: &[Edit]) -> TagMap {
    let mut tags = tags.clone();
    for (field, value) in edits {
        let field = TagField::from_storage_key(field);
        match value {
            Some(value) => tags.insert(field, value.to_string()),
            None => tags.remove(&field),
        };
    }
    tags
}

/// Who edits a file after the batch.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    /// The app, in a later batch.
    App,
    /// A program that writes both tags.
    BothTags,
    /// A program that does not know the ID3v1 tag.
    Id3v2Only,
}

const BY: [By; 3] = [By::App, By::BothTags, By::Id3v2Only];

/// A library with one file, and the state that an undo has to give.
struct Case {
    library: Library,
    path: PathBuf,
    bytes: Vec<u8>,
    /// Everything after the ID3v2 tag.
    end: Vec<u8>,
    v1: Vec<u8>,
    tags: TagMap,
}

impl Case {
    fn new(name: &str, format: Format, v1: &V1) -> Self {
        Self::with(name, format, &main_id3v2(4), &[], v1, "")
    }

    /// `between` stands after the audio and before the ID3v1 tag.
    fn with(
        name: &str,
        format: Format,
        id3v2: &[u8],
        between: &[u8],
        v1: &V1,
        code_page: &str,
    ) -> Self {
        let library = Library::open_in_code_page(name, code_page);
        let v1 = v1.bytes();
        let end = [sound(format), between.to_vec(), v1.clone()].concat();
        let bytes = [id3v2.to_vec(), end.clone()].concat();
        let path = library.file(&format!("track.{}", format.extension()), &bytes);
        let tags = tags(&path);
        Self {
            library,
            path,
            bytes,
            end,
            v1,
            tags,
        }
    }

    /// The same file with another ID3v1 tag, in the same library.
    fn set_v1(&mut self, v1: &V1) {
        self.v1 = v1.bytes();
        for bytes in [&mut self.bytes, &mut self.end] {
            bytes.truncate(bytes.len() - 128);
            bytes.extend(&self.v1);
        }
        put(&self.path, &self.bytes);
        self.tags = tags(&self.path);
    }

    /// Put the file of the case back and apply a batch with these edits.
    fn apply(&mut self, edits: &[Edit]) -> i64 {
        put(&self.path, &self.bytes);
        let plan = plan_of(&self.library.app, &self.path, edits);
        let id = self.library.apply(&plan).id;
        assert_eq!(tags(&self.path), edited(&self.tags, edits), "{edits:?}");
        id
    }

    fn undo(&mut self, id: i64, context: &str) {
        let report = undo(&mut self.library.app, id, STRICT, context);
        assert_eq!(kept(&report), [""; 0], "{context}");
    }

    /// The file ends with its audio, its other blocks and the ID3v1 tag it had, once,
    /// and shows the same values.
    #[track_caller]
    fn assert_back(&self, context: &str) {
        self.assert_v1(&self.v1, context);
        assert_eq!(tags(&self.path), self.tags, "{context}: the fields");
    }

    /// The same with another ID3v1 tag.
    #[track_caller]
    fn assert_v1(&self, v1: &[u8], context: &str) {
        let bytes = read_file(&self.path);
        assert_same_v1(tail(&bytes).as_deref(), v1, context);
        let end = [&self.end[..self.end.len() - 128], v1].concat();
        assert!(
            bytes.ends_with(&end),
            "{context}: not only the ID3v1 tag stands after the audio"
        );
    }

    /// The file has no ID3v1 tag, and nothing in place of it.
    #[track_caller]
    fn assert_no_v1(&self, context: &str) {
        let bytes = read_file(&self.path);
        assert!(
            bytes.ends_with(&self.end[..self.end.len() - 128]),
            "{context}: something stands after the audio"
        );
    }

    /// An edit after the batch, whose edits were `batch`.
    fn edit_later(&mut self, by: By, batch: &[Edit], later: &[Edit]) {
        let expected = edited(&tags(&self.path), later);
        match by {
            By::App => {
                let plan = plan_of(&self.library.app, &self.path, later);
                self.library.apply(&plan);
            }
            By::BothTags => {
                let mut file = TagEngine::read(&self.path).unwrap();
                file.tags = expected.clone();
                TagEngine::write(&file).unwrap();
            }
            By::Id3v2Only => {
                let v1 = v1_of(&self.path).expect("an ID3v1 tag");
                let id3v2 = id3v2_but(4, &[batch, later].concat());
                let end = &self.end[..self.end.len() - 128];
                put(&self.path, &[&id3v2, end, &v1].concat());
            }
        }
        assert_eq!(tags(&self.path), expected, "{by:?}: {later:?}");
    }

    /// The ID3v1 tag after an ordinary edit of the file.
    fn ordinary_edit(&mut self, edits: &[Edit]) -> Vec<u8> {
        self.apply(edits);
        v1_of(&self.path).expect("an ID3v1 tag")
    }
}

/// The fields that a report names as kept, sorted.
fn kept(report: &Value) -> Vec<String> {
    let list = report["kept"].as_array().unwrap().iter();
    let mut fields: Vec<String> = list
        .map(|kept| kept["field"].as_str().unwrap().to_string())
        .collect();
    fields.sort();
    fields
}

#[track_caller]
fn assert_same_v1(found: Option<&[u8]>, expected: &[u8], context: &str) {
    let found = found.unwrap_or_else(|| panic!("{context}: no ID3v1 tag"));
    assert_eq!(values(found), values(expected), "{context}: the values");
    assert_eq!(
        found.escape_ascii().to_string(),
        expected.escape_ascii().to_string(),
        "{context}: the 128 bytes"
    );
}

/// A new value for each field of [`MAIN`], and for some that the file does not have.
const NEW: [(&str, &str); 17] = [
    ("title", "New title"),
    ("artist", "New artist"),
    ("album", "New album"),
    ("year", "2024"),
    ("comment", "New note"),
    ("genre", "Jazz"),
    ("track", "7"),
    ("albumartist", "New album artist"),
    ("bpm", "140"),
    ("composer", "New composer"),
    ("isrc", "GBAYE0601498"),
    ("custom:MOOD", "New mood"),
    ("tracktotal", "20"),
    ("disc", "2"),
    ("publisher", "New label"),
    ("key", "8A"),
    ("custom:LYRICS", "New lyrics\nin two lines"),
];

/// A change of each field, the removal of each field but the number of a pair, and
/// values that ID3v1 cannot hold in full.
fn single_edits() -> Vec<Vec<Edit<'static>>> {
    let set = NEW.iter().map(|(field, new)| vec![(*field, Some(*new))]);
    let clear = MAIN.iter().filter(|(field, _)| *field != "track");
    let clear = clear.map(|(field, _)| vec![(*field, None)]);
    let odd = [
        ("title", "A new title with many more than thirty letters"),
        ("title", "Новое название"),
        ("artist", "One; Two; Three"),
        ("year", "2024-05-17"),
        ("genre", "A genre that no list has"),
        ("track", "300"),
    ];
    let odd = odd.iter().map(|(field, new)| vec![(*field, Some(*new))]);
    set.chain(clear).chain(odd).collect()
}

/// One edit of a field that ID3v1 has, one of a field that it does not have, and one
/// of several fields.
fn few_edits() -> [Vec<Edit<'static>>; 3] {
    [
        vec![ARTIST],
        vec![("albumartist", Some("New album artist"))],
        vec![("genre", None), ("composer", None), ("title", Some("New"))],
    ]
}

// ---------------------------------------------------------------------------
// 1. The same 128 bytes
// ---------------------------------------------------------------------------

/// The steps of the issue.
#[test]
fn c1_the_album_of_the_id3v1_tag_is_back_after_an_edit_of_the_artist() {
    for format in BOTH {
        let mut case = Case::new("issue", format, &old_v1());
        let id = case.apply(&[ARTIST]);
        let edited = v1_of(&case.path).unwrap();
        let copied = copied_v1().with("artist", b"New artist").bytes();
        assert_same_v1(Some(&edited), &copied, "the edit itself");
        case.undo(id, "the undo");
        case.assert_back(&format!("{format:?}"));
    }
}

#[test]
fn c1_the_id3v1_tag_is_back_after_an_edit_of_each_field() {
    for format in BOTH {
        for (version, edits) in [(3, few_edits().to_vec()), (4, single_edits())] {
            let id3v2 = main_id3v2(version);
            let mut case = Case::with("each-field", format, &id3v2, &[], &old_v1(), "");
            for edits in edits {
                let context = format!("{format:?}, ID3v2.{version}, {edits:?}");
                put(&case.path, &case.bytes);
                let plan = plan_of(&case.library.app, &case.path, &edits);
                let id = case.library.apply(&plan).id;
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

#[test]
fn c1_the_id3v1_tag_is_back_after_an_edit_of_many_fields() {
    for format in BOTH {
        let mut case = Case::new("many-fields", format, &old_v1());
        let set: Vec<Edit> = NEW
            .iter()
            .map(|(field, new)| (*field, Some(*new)))
            .collect();
        // The title stays, so the ID3v1 tag does too.
        let clear: Vec<Edit> = MAIN[1..].iter().map(|(field, _)| (*field, None)).collect();
        for edits in [set, clear] {
            put(&case.path, &case.bytes);
            let plan = case
                .library
                .app
                .preview_tag_edits(&edits_of(&case.path, &edits));
            let id = case.library.apply(&plan.unwrap()).id;
            assert!(v1_of(&case.path).is_some());
            case.undo(id, "many fields");
            case.assert_back(&format!("{format:?}, {} fields", edits.len()));
        }
    }
}

#[test]
fn c1_every_kind_of_id3v1_tag_is_back() {
    for format in BOTH {
        for code_page in ["", "windows-1251", "shift_jis"] {
            let id3v2 = main_id3v2(4);
            let mut case = Case::with("each-kind", format, &id3v2, &[], &old_v1(), code_page);
            for (name, v1) in shapes() {
                case.set_v1(&v1);
                for edit in [ARTIST, ("title", None), ("bpm", Some("140"))] {
                    let context = format!("{format:?}, {name}, {code_page:?}, {edit:?}");
                    let id = case.apply(&[edit]);
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

/// "Clear tags" of a file whose ID3v1 tag has nothing to clear.
#[test]
fn c1_an_id3v1_tag_with_no_values_is_back_after_all_fields_were_cleared() {
    for format in BOTH {
        let mut case = Case::new("clear-all", format, &old_v1());
        for v1 in [empty_v1(0, 255), empty_v1(0, 0), empty_v1(b' ', 255)] {
            case.set_v1(&v1);
            let paths = std::slice::from_ref(&case.path);
            let plan = case.library.app.preview_clear_tags(paths).unwrap();
            let id = case.library.apply(&plan).id;
            assert!(tags(&case.path).is_empty());
            case.undo(id, "clear all");
            case.assert_back(&format!("{format:?}, pad {}, genre {}", v1.pad, v1.genre));
        }
    }
}

/// The code page is a setting of the app, and the person can change it in between.
#[test]
fn c1_the_id3v1_tag_is_back_in_another_code_page() {
    let shapes = shapes();
    let (_, cyrillic) = shapes
        .iter()
        .find(|(name, _)| *name == "windows-1251")
        .unwrap();
    for (before, after) in [
        ("", "windows-1251"),
        ("windows-1251", "koi8-r"),
        ("shift_jis", ""),
    ] {
        let id3v2 = main_id3v2(4);
        let mut case = Case::with("code-page", Mp3, &id3v2, &[], cyrillic, before);
        let id = case.apply(&[ARTIST]);
        case.library.app.apply_settings(&SettingsDto {
            legacy_code_page: after.to_string(),
            ..SettingsDto::default()
        });
        let context = format!("{before:?}, then {after:?}");
        case.undo(id, &context);
        case.assert_back(&context);
    }
}

/// Values that only the ID3v1 tag has, in a file with a short ID3v2 tag and in one
/// with none.
#[test]
fn c1_the_id3v1_tag_is_back_beside_a_short_id3v2_tag() {
    let artist = id3_tag(4, &[frame(4, "artist", "Main artist")]);
    for format in BOTH {
        for (name, id3v2) in [("only an artist", artist.as_slice()), ("no ID3v2 tag", &[])] {
            for v1 in [
                old_v1(),
                V1 {
                    pad: b' ',
                    genre: 200,
                    ..old_v1()
                },
            ] {
                let mut case = Case::with("short-id3v2", format, id3v2, &[], &v1, "");
                for edit in [ARTIST, ("album", Some("New album")), ("bpm", Some("140"))] {
                    let context = format!("{format:?}, {name}, pad {}, {edit:?}", v1.pad);
                    let id = case.apply(&[edit]);
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

/// The batch puts an image in, or takes the one of the file out.
#[test]
fn c1_the_id3v1_tag_is_back_after_a_change_of_images_too() {
    let frames = MAIN.map(|(field, value)| frame(4, field, value));
    let with_image = id3_tag(4, &[frames.concat(), image_frame(4)]);
    for format in BOTH {
        for (id3v2, images) in [(main_id3v2(4), 0), (with_image.clone(), 1)] {
            let mut case = Case::with("images", format, &id3v2, &[], &old_v1(), "");
            let before = covers(&case.path);
            assert_eq!(before.len(), images);
            for edits in few_edits() {
                let context = format!("{format:?}, {images} images, {edits:?}");
                put(&case.path, &case.bytes);
                let app = &case.library.app;
                let mut plan = plan_of(app, &case.path, &edits);
                let paths = std::slice::from_ref(&case.path);
                let change = match images {
                    0 => app.preview_cover_embed(paths, &cover()),
                    _ => app.preview_cover_remove(paths),
                };
                plan.changes[0].cover_change = change.unwrap().changes[0].cover_change.clone();
                assert!(plan.changes[0].cover_change.is_some());
                let id = case.library.apply(&plan).id;
                assert_eq!(covers(&case.path).len(), 1 - images, "{context}");
                case.undo(id, &context);
                case.assert_back(&context);
                assert_eq!(covers(&case.path), before, "{context}");
            }
        }
    }
}

/// The batch also removes the APE block, or changes the version of the ID3v2 tag.
#[test]
fn c1_the_id3v1_tag_is_back_after_a_change_of_another_block_too() {
    for change in ["ape", "id3v2"] {
        let mut case = Case::with("blocks", Mp3, &main_id3v2(4), &ape(), &old_v1(), "");
        for edits in few_edits() {
            let context = format!("{change}, {edits:?}");
            put(&case.path, &case.bytes);
            let app = &case.library.app;
            let mut plan = plan_of(app, &case.path, &edits);
            let paths = std::slice::from_ref(&case.path);
            let blocks = match change {
                "ape" => app.preview_remove_tag_block(paths, "ape"),
                _ => app.preview_convert_tag_block(paths, "id3v2", "id3v2", Some("id3v23")),
            };
            plan.changes[0].block_changes = blocks.unwrap().changes[0].block_changes.clone();
            assert_eq!(plan.changes[0].block_changes.len(), 1);
            let id = case.library.apply(&plan).id;
            case.undo(id, &context);
            let bytes = read_file(&case.path);
            assert_same_v1(tail(&bytes).as_deref(), &case.v1, &context);
            // The APE block is in front of it.
            let (start, _) = ape_tag_at_end(&bytes).expect("the APE block");
            assert!(bytes[..start].ends_with(&sound(Mp3)), "{context}");
            assert_eq!(tags(&case.path), case.tags, "{context}");
        }
    }
}

#[test]
fn c1_the_id3v1_tag_is_back_under_the_old_name() {
    let long = "Длинное имя ".repeat(9);
    let names = [
        vec!["Новое имя"],
        // Only the case differs.
        vec!["TRACK"],
        vec![long.trim_end()],
        vec!["New folder", "Second", "track"],
    ];
    for format in BOTH {
        let mut case = Case::new("rename", format, &old_v1());
        for name in &names {
            for edits in few_edits() {
                let context = format!("{format:?}, {name:?}, {edits:?}");
                put(&case.path, &case.bytes);
                let mut renamed = name
                    .iter()
                    .fold(case.library.dir.clone(), |dir, name| dir.join(name));
                renamed.set_extension(format.extension());
                let mut plan = plan_of(&case.library.app, &case.path, &edits);
                plan.changes[0].rename_to = Some(key(&renamed));
                let id = case.library.apply(&plan).id;
                assert!(renamed.is_file(), "{context}");
                assert!(v1_of(&renamed).is_some(), "{context}");
                case.undo(id, &context);
                assert_eq!(case.library.tree().len(), 1, "{context}");
                case.assert_back(&context);
            }
        }
    }
}

/// Fields, an image, another block and the name in one batch.
#[test]
fn c1_the_id3v1_tag_is_back_after_a_batch_with_all_kinds_of_changes() {
    let spaces = V1 {
        pad: b' ',
        genre: 200,
        ..old_v1()
    };
    for restart in [false, true] {
        let mut case = Case::with("all-kinds", Mp3, &main_id3v2(3), &ape(), &spaces, "");
        let app = &case.library.app;
        let paths = std::slice::from_ref(&case.path);
        let mut plan = plan_of(app, &case.path, &[ARTIST, ("bpm", None)]);
        let image = app.preview_cover_embed(paths, &cover()).unwrap();
        let block = app.preview_remove_tag_block(paths, "ape").unwrap();
        let renamed = case.library.dir.join("Новое").join("имя.mp3");
        plan.changes[0].cover_change = image.changes[0].cover_change.clone();
        plan.changes[0].block_changes = block.changes[0].block_changes.clone();
        plan.changes[0].rename_to = Some(key(&renamed));
        let id = case.library.apply(&plan).id;
        assert!(renamed.is_file() && covers(&renamed).len() == 1);
        if restart {
            case.library.restart();
        }
        case.undo(id, "all kinds");
        assert_same_v1(v1_of(&case.path).as_deref(), &case.v1, "all kinds");
        assert_eq!(tags(&case.path), case.tags);
        assert!(covers(&case.path).is_empty() && !renamed.exists());
        assert!(ape_tag_at_end(&read_file(&case.path)).is_some());
    }
}

/// Files with ID3v1 tags of their own, and one with none.
fn several(library: &Library) -> (Vec<PathBuf>, Vec<Option<Vec<u8>>>) {
    let own = |title: &str, genre| V1 {
        title: title.as_bytes().to_vec(),
        genre,
        ..old_v1()
    };
    let files = [
        ("a.mp3", Mp3, Some(own("Old A", 1))),
        ("б.aac", Aac, Some(own("Old B", 200))),
        ("c.mp3", Mp3, None),
        ("d.mp3", Mp3, Some(own("Old D", 255))),
    ];
    let mut paths = Vec::new();
    let mut ends = Vec::new();
    for (name, format, v1) in files {
        let v1 = v1.map(|v1| v1.bytes());
        let end = v1.clone().unwrap_or_default();
        let bytes = [main_id3v2(4), sound(format), end].concat();
        paths.push(library.file(name, &bytes));
        ends.push(v1);
    }
    (paths, ends)
}

fn plan_for(app: &App, paths: &[PathBuf], edits: &[Edit]) -> PlanDto {
    let all: Vec<_> = paths
        .iter()
        .flat_map(|path| edits_of(path, edits))
        .collect();
    let plan = app.preview_tag_edits(&all).unwrap();
    assert_eq!(plan.changes.len(), paths.len());
    plan
}

#[track_caller]
fn assert_ends(path: &Path, v1: Option<&[u8]>, context: &str) {
    let context = format!("{context}, {}", path.display());
    match v1 {
        Some(v1) => assert_same_v1(v1_of(path).as_deref(), v1, &context),
        None => assert_eq!(v1_of(path), None, "{context}: a new ID3v1 tag"),
    }
}

#[test]
fn c1_each_file_of_a_batch_has_its_own_id3v1_tag_back() {
    let mut library = Library::open("own-tags");
    let (paths, ends) = several(&library);
    let mut plan = plan_for(&library.app, &paths, &[ARTIST, ("isrc", None)]);
    for change in &mut plan.changes {
        change.rename_to = Some(change.path.replace(".mp3", " new.mp3"));
    }
    let id = library.apply(&plan).id;
    undo(&mut library.app, id, STRICT, "own tags");
    for (path, v1) in paths.iter().zip(&ends) {
        assert_ends(path, v1.as_deref(), "own tags");
    }
}

/// "Undo the others": a file of the batch is no longer there.
#[test]
fn c1_the_other_files_have_their_id3v1_tag_back_when_one_is_missing() {
    for gone in [0, 1] {
        let mut library = Library::open("missing");
        let (paths, ends) = several(&library);
        let id = library.apply(&plan_for(&library.app, &paths, &[ARTIST])).id;
        std::fs::remove_file(&paths[gone]).unwrap();
        undo(&mut library.app, id, WITHOUT_MISSING, "missing");
        assert!(!paths[gone].exists());
        for (n, (path, v1)) in paths.iter().zip(&ends).enumerate() {
            if n != gone {
                assert_ends(path, v1.as_deref(), "missing");
            }
        }
    }
}

/// "Undo all, overwrite later edits": the field of the batch does not stay.
#[test]
fn c1_an_undo_over_later_edits_gives_the_id3v1_tag_back() {
    for format in BOTH {
        for by in BY {
            let mut case = Case::new("overwrite", format, &old_v1());
            let batch = [ARTIST, ("composer", Some("New composer"))];
            for later in [
                ("artist", Some("Later artist")),
                ("artist", None),
                ("composer", Some("Later composer")),
            ] {
                let context = format!("{format:?}, {by:?}, {later:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &[later]);
                let report = undo(&mut case.library.app, id, OVERWRITE, &context);
                assert_eq!(kept(&report), [""; 0], "{context}");
                case.assert_back(&context);
            }
        }
    }
}

/// Each undo takes the newest batch. The state before the second batch is the one
/// that the first batch left, with the copied values.
#[test]
fn c1_c2_a_stack_of_batches_goes_back_and_forward_step_by_step() {
    for format in BOTH {
        for restart in [false, true] {
            let mut case = Case::new(
                "stack",
                format,
                &V1 {
                    pad: b' ',
                    ..old_v1()
                },
            );
            let steps: [&[Edit]; 3] = [
                &[ARTIST],
                &[
                    ("album", Some("New album")),
                    ("artist", Some("Third artist")),
                ],
                &[("bpm", None), ("genre", Some("Jazz"))],
            ];
            let mut states = vec![case.v1.clone()];
            let mut ids = Vec::new();
            for edits in steps {
                let plan = plan_of(&case.library.app, &case.path, edits);
                ids.push(case.library.apply(&plan).id);
                states.push(v1_of(&case.path).unwrap());
            }
            // The app removes the tag, and this is undone first.
            let paths = std::slice::from_ref(&case.path);
            let removal = case.library.app.preview_remove_tag_block(paths, "id3v1");
            let removal = case.library.apply(&removal.unwrap()).id;
            case.assert_no_v1("removed");
            case.undo(removal, "the removal");
            if restart {
                case.library.restart();
            }
            for (n, id) in ids.iter().enumerate().rev() {
                let context = format!("{format:?}, undo of batch {n}, restart: {restart}");
                assert_same_v1(v1_of(&case.path).as_deref(), &states[n + 1], &context);
                case.undo(*id, &context);
                assert_same_v1(v1_of(&case.path).as_deref(), &states[n], &context);
            }
            case.assert_back("all undone");
            for (n, state) in states[1..].iter().enumerate() {
                let context = format!("{format:?}, redo of batch {n}");
                let redone = case.library.app.redo_with(&mut |_| {});
                assert!(redone.unwrap().is_some(), "{context}");
                assert_same_v1(v1_of(&case.path).as_deref(), state, &context);
            }
        }
    }
}

/// The person put the file back from a copy: the undo has nothing to correct.
#[test]
fn guard_a_file_that_is_back_already_keeps_its_id3v1_tag() {
    for format in BOTH {
        let mut case = Case::new("back-already", format, &old_v1());
        for edits in few_edits() {
            let id = case.apply(&edits);
            put(&case.path, &case.bytes);
            case.undo(id, "back already");
            case.assert_back(&format!("{format:?}, {edits:?}"));
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Redo, and a second undo
// ---------------------------------------------------------------------------

#[test]
fn c2_a_redo_gives_the_file_of_the_apply_and_a_second_undo_the_same_file() {
    for format in BOTH {
        let mut case = Case::new("redo", format, &old_v1());
        for (name, v1) in shapes() {
            case.set_v1(&v1);
            for edits in few_edits() {
                let context = format!("{format:?}, {name}, {edits:?}");
                let mut id = case.apply(&edits);
                let applied = read_file(&case.path);
                case.undo(id, &context);
                case.assert_back(&context);
                let undone = read_file(&case.path);
                for _ in 0..2 {
                    assert_eq!(case.library.app.redo_count(), 1, "{context}");
                    let again = case.library.app.redo_with(&mut |_| {});
                    let again = again.unwrap_or_else(|err| panic!("{context}: redo: {err}"));
                    id = again.expect("a batch to redo").id;
                    let redone = read_file(&case.path);
                    let expected = tail(&applied).unwrap();
                    assert_same_v1(tail(&redone).as_deref(), &expected, &context);
                    assert!(redone == applied, "{context}: another file after the redo");
                    case.undo(id, &context);
                    assert!(
                        read_file(&case.path) == undone,
                        "{context}: another file after the next undo"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Newer values
// ---------------------------------------------------------------------------

/// A later value of each field that ID3v1 has, and the bytes of it by the standard.
/// 8 is Jazz.
const LATER: [(&str, &str, &[u8]); 7] = [
    ("title", "Later title", b"Later title"),
    ("artist", "Later artist", b"Later artist"),
    ("album", "Later album", b"Later album"),
    ("year", "2025", b"2025"),
    ("comment", "Later note", b"Later note"),
    ("track", "8", &[8]),
    ("genre", "Jazz", &[8]),
];

/// "Undo the untouched": the batch changed two fields, and one was edited since.
#[test]
fn c3_a_kept_field_has_its_newer_value_in_id3v1_and_the_others_their_own() {
    for format in BOTH {
        for by in BY {
            let mut case = Case::new("kept", format, &old_v1());
            for (n, (field, later, bytes)) in LATER.iter().enumerate() {
                let batch_value = match *field {
                    "genre" => "Pop",
                    "track" => "7",
                    "year" => "2024",
                    _ => "New",
                };
                // The other field of the batch: one that ID3v1 has, or not.
                let other = match n % 2 {
                    0 => ("composer", Some("New composer")),
                    _ if *field == "artist" => ("title", Some("New title")),
                    _ => ARTIST,
                };
                let batch = [(*field, Some(batch_value)), other];
                let later = [(*field, Some(*later))];
                let context = format!("{format:?}, {by:?}, {later:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &later);
                let refused = run(&mut case.library.app, id, STRICT).unwrap_err();
                assert_eq!(code(&refused), "error.plan.changedSinceApplied");
                if n % 3 == 0 {
                    case.library.restart();
                }
                let report = undo(&mut case.library.app, id, KEEP, &context);
                assert_eq!(kept(&report), [*field], "{context}");
                case.assert_v1(&old_v1().with(field, bytes).bytes(), &context);
                assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
            }
        }
    }
}

/// The batch did not change the field, so the undo does not ask and leaves it.
#[test]
fn c3_a_field_outside_the_batch_has_its_newer_value_in_id3v1() {
    for format in BOTH {
        for by in BY {
            let mut case = Case::new("outside", format, &old_v1());
            for (n, (field, later, bytes)) in LATER.iter().enumerate() {
                for batch in [ARTIST, ("title", None), ("composer", Some("New composer"))] {
                    if batch.0 == *field {
                        continue;
                    }
                    for (mode, restart) in [(STRICT, n % 2 == 0), (KEEP, false), (OVERWRITE, false)]
                    {
                        let later = [(*field, Some(*later))];
                        let context = format!("{format:?}, {by:?}, {batch:?}, {later:?}, {mode:?}");
                        let id = case.apply(&[batch]);
                        case.edit_later(by, &[batch], &later);
                        if restart {
                            case.library.restart();
                        }
                        let report = undo(&mut case.library.app, id, mode, &context);
                        assert_eq!(kept(&report), [""; 0], "{context}");
                        case.assert_v1(&old_v1().with(field, bytes).bytes(), &context);
                        assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
                    }
                }
            }
        }
    }
}

/// Both kinds of a newer value together, and an overwritten one.
#[test]
fn c3_several_newer_values_of_one_file() {
    for by in BY {
        let batch = [
            ARTIST,
            ("title", Some("New title")),
            ("year", Some("2024")),
            ("isrc", None),
        ];
        let later = [
            ("artist", Some("Later artist")),
            ("album", Some("Later album")),
            ("genre", None),
        ];
        let outside = old_v1().with("album", b"Later album").with("genre", &[255]);
        let mut case = Case::new("several", Mp3, &old_v1());
        for (mode, v1, stays) in [
            (KEEP, outside.with("artist", b"Later artist"), &later[..]),
            (OVERWRITE, outside, &later[1..]),
        ] {
            let context = format!("{by:?}, {mode:?}");
            let id = case.apply(&batch);
            case.edit_later(by, &batch, &later);
            undo(&mut case.library.app, id, mode, &context);
            case.assert_v1(&v1.bytes(), &context);
            assert_eq!(tags(&case.path), edited(&case.tags, stays), "{context}");
        }
    }
}

/// The newer value is that there is none.
#[test]
fn c3_a_field_that_was_cleared_later_is_empty_in_id3v1() {
    for by in BY {
        for field in ["title", "album", "comment"] {
            let mut case = Case::new("cleared", Mp3, &old_v1());
            let expected = old_v1().with(field, b"").bytes();
            // In the batch with another field, and outside the batch.
            for (batch, mode) in [
                (vec![(field, Some("New")), ARTIST], KEEP),
                (vec![ARTIST], STRICT),
            ] {
                let context = format!("{by:?}, {field}, {mode:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &[(field, None)]);
                undo(&mut case.library.app, id, mode, &context);
                case.assert_v1(&expected, &context);
                let expected = edited(&case.tags, &[(field, None)]);
                assert_eq!(tags(&case.path), expected, "{context}");
            }
        }
    }
}

/// "As after an ordinary edit": the same edit of the file as it was before the batch
/// says how ID3v1 holds a value for which it has no exact place.
#[test]
fn c3_a_newer_value_is_held_as_after_an_ordinary_edit() {
    let odd = [
        ("title", "A later title with many more than thirty letters"),
        ("title", "Более позднее название, длинное"),
        ("album", "Позже"),
        ("artist", "Later; And another"),
        (
            "comment",
            "A later note with more than twenty-eight letters",
        ),
        ("genre", "A genre that no list has"),
        ("genre", "Jazz; Pop"),
        ("year", "2025-06-07"),
        ("track", "300"),
    ];
    for code_page in ["", "windows-1251"] {
        let id3v2 = main_id3v2(4);
        let mut case = Case::with("ordinary", Mp3, &id3v2, &[], &old_v1(), code_page);
        for (field, value) in odd {
            let later = [(field, Some(value))];
            let ordinary = case.ordinary_edit(&later);
            let (_, place) = PLACES.iter().find(|(name, _)| *name == field).unwrap();
            let mut expected = case.v1.clone();
            expected[place.clone()].copy_from_slice(&ordinary[place.clone()]);
            for by in BY {
                let other = if field == "artist" { "title" } else { "artist" };
                let in_batch = match field {
                    "year" => "2024",
                    "track" => "7",
                    _ => "New",
                };
                for (batch, mode) in [
                    (vec![(other, Some("New"))], STRICT),
                    (vec![(other, Some("New")), (field, Some(in_batch))], KEEP),
                ] {
                    let context = format!("{code_page:?}, {by:?}, {mode:?}, {later:?}");
                    let id = case.apply(&batch);
                    case.edit_later(by, &batch, &later);
                    undo(&mut case.library.app, id, mode, &context);
                    case.assert_v1(&expected, &context);
                }
            }
        }
    }
}

/// ID3v1 has no place for the newer value, so the tag is the one it was.
#[test]
fn c3_a_newer_value_that_id3v1_cannot_hold_leaves_the_old_tag() {
    let mut case = Case::new("no-place", Mp3, &old_v1());
    for (name, v1) in shapes() {
        case.set_v1(&v1);
        for later in [
            ("bpm", Some("150")),
            ("composer", None),
            ("custom:MOOD", Some("Later mood")),
            ("publisher", Some("Later label")),
        ] {
            for by in [By::App, By::BothTags] {
                for (batch, mode) in [
                    (vec![ARTIST], STRICT),
                    (vec![ARTIST, (later.0, Some("90"))], KEEP),
                ] {
                    let context = format!("{name}, {by:?}, {mode:?}, {later:?}");
                    let id = case.apply(&batch);
                    case.edit_later(by, &batch, &[later]);
                    undo(&mut case.library.app, id, mode, &context);
                    // With a newer value in the file, the values are enough.
                    let found = v1_of(&case.path).expect("an ID3v1 tag");
                    assert_eq!(values(&found), values(&case.v1), "{context}");
                    let expected = edited(&case.tags, &[later]);
                    assert_eq!(tags(&case.path), expected, "{context}");
                }
            }
        }
    }
}

/// The total of a track number is in one ID3v2 frame with the number, but ID3v1 has
/// no place for it.
#[test]
fn c3_a_later_total_of_tracks_does_not_bring_the_track_number() {
    for by in [By::App, By::BothTags] {
        let mut case = Case::new("total", Mp3, &old_v1());
        let id = case.apply(&[ARTIST]);
        case.edit_later(by, &[ARTIST], &[("tracktotal", Some("20"))]);
        case.undo(id, "the total");
        case.assert_v1(&case.v1, &format!("{by:?}"));
    }
}

/// One newer value in an ID3v1 tag of each kind: the others are their own, whatever
/// the padding is after it.
#[test]
fn c3_the_other_fields_of_every_kind_of_id3v1_tag_are_their_own() {
    for code_page in ["", "windows-1251"] {
        let id3v2 = main_id3v2(4);
        let mut case = Case::with("own-kinds", Mp3, &id3v2, &[], &old_v1(), code_page);
        for (name, v1) in shapes() {
            case.set_v1(&v1);
            for (field, later) in [("artist", "Later artist"), ("year", "2025")] {
                let mut expected = values(&case.v1);
                for (name, value) in &mut expected {
                    if *name == field {
                        *value = later.to_string();
                    }
                }
                let batch = [("title", Some("New title")), ("bpm", None)];
                let with_field = [&batch[..], &[(field, Some("1999"))]].concat();
                for (batch, mode) in [(batch.to_vec(), STRICT), (with_field, KEEP)] {
                    let context = format!("{name}, {code_page:?}, {field}, {mode:?}");
                    let id = case.apply(&batch);
                    case.edit_later(By::BothTags, &batch, &[(field, Some(later))]);
                    undo(&mut case.library.app, id, mode, &context);
                    let found = v1_of(&case.path).expect("an ID3v1 tag");
                    assert_eq!(values(&found), expected, "{context}");
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. A tag that was removed
// ---------------------------------------------------------------------------

#[test]
fn c4_an_id3v1_tag_removed_after_the_batch_does_not_come_back() {
    for format in BOTH {
        let mut case = Case::new("removed", format, &old_v1());
        for by_app in [false, true] {
            for (n, edits) in few_edits().into_iter().enumerate() {
                for mode in [STRICT, KEEP, OVERWRITE] {
                    let context = format!("{format:?}, {by_app}, {edits:?}, {mode:?}");
                    let id = case.apply(&edits);
                    if by_app {
                        let paths = std::slice::from_ref(&case.path);
                        let plan = case.library.app.preview_remove_tag_block(paths, "id3v1");
                        case.library.apply(&plan.unwrap());
                    } else {
                        let mut bytes = read_file(&case.path);
                        bytes.truncate(bytes.len() - 128);
                        put(&case.path, &bytes);
                    }
                    case.assert_no_v1("removed");
                    if n == 1 {
                        case.library.restart();
                    }
                    undo(&mut case.library.app, id, mode, &context);
                    case.assert_no_v1(&context);
                    assert_eq!(tags(&case.path), case.tags, "{context}");
                }
            }
        }
    }
}

/// An ordinary edit removes the ID3v1 tag when it clears every field that it holds.
#[test]
fn c4_an_id3v1_tag_that_a_later_edit_emptied_does_not_come_back() {
    // The number of the track goes with the total.
    let mut clear = vec![("tracktotal", None)];
    clear.extend(LATER.map(|(field, _, _)| (field, None)));
    for by in [By::App, By::BothTags] {
        let mut case = Case::new("emptied", Mp3, &old_v1());
        for (batch, mode, back) in [
            (("composer", Some("New composer")), STRICT, &[][..]),
            (ARTIST, OVERWRITE, &[("artist", Some("Main artist"))]),
        ] {
            let context = format!("{by:?}, {batch:?}");
            let id = case.apply(&[batch]);
            case.edit_later(by, &[batch], &clear);
            case.assert_no_v1("emptied");
            undo(&mut case.library.app, id, mode, &context);
            case.assert_no_v1(&context);
            let expected = edited(&edited(&case.tags, &clear), back);
            assert_eq!(tags(&case.path), expected, "{context}");
        }
    }
}

/// The batch removed it: with the block, or because it cleared every field.
#[test]
fn c4_guard_an_id3v1_tag_that_the_batch_removed_comes_back() {
    for format in BOTH {
        let mut case = Case::new("comes-back", format, &old_v1());
        for (name, v1) in shapes() {
            case.set_v1(&v1);
            for block in [true, false] {
                if !block && name.starts_with("no values") {
                    // Nothing in the tag is cleared, so it can stay: see criterion 1.
                    continue;
                }
                let context = format!("{format:?}, {name}, block: {block}");
                put(&case.path, &case.bytes);
                let app = &case.library.app;
                let paths = std::slice::from_ref(&case.path);
                let plan = if block {
                    let mut plan = plan_of(app, &case.path, &[ARTIST]);
                    let removal = app.preview_remove_tag_block(paths, "id3v1").unwrap();
                    plan.changes[0].block_changes = removal.changes[0].block_changes.clone();
                    plan
                } else {
                    app.preview_clear_tags(paths).unwrap()
                };
                let id = case.library.apply(&plan).id;
                case.assert_no_v1(&context);
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. "Undo the untouched" that restores no field
// ---------------------------------------------------------------------------

#[test]
fn c5_a_file_of_which_no_field_goes_back_keeps_its_id3v1_tag() {
    let one = (vec![ARTIST], vec![("artist", Some("Later artist"))]);
    let two = (
        vec![ARTIST, ("bpm", None)],
        vec![("artist", None), ("bpm", Some("150"))],
    );
    let and_another = (
        vec![("composer", None)],
        vec![("composer", Some("Later")), ("album", Some("Later album"))],
    );
    for format in BOTH {
        for by in BY {
            let mut case = Case::new("nothing-back", format, &old_v1());
            for (n, (batch, later)) in [&one, &two, &and_another].into_iter().enumerate() {
                let context = format!("{format:?}, {by:?}, {batch:?}, {later:?}");
                let id = case.apply(batch);
                case.edit_later(by, batch, later);
                let before = v1_of(&case.path).unwrap();
                if n == 1 {
                    case.library.restart();
                }
                let report = undo(&mut case.library.app, id, KEEP, &context);
                assert_eq!(kept(&report).len(), batch.len(), "{context}");
                case.assert_v1(&before, &context);
                assert_eq!(tags(&case.path), edited(&case.tags, later), "{context}");
            }
        }
    }
}

/// The image and the name go back, but no field does.
#[test]
fn c5_the_id3v1_tag_stays_when_only_the_image_and_the_name_go_back() {
    for format in BOTH {
        for by in [By::BothTags, By::Id3v2Only] {
            let mut library = Library::open("no-field");
            let end = [sound(format), old_v1().bytes()].concat();
            let old = library.file("старое имя.mp3", &[main_id3v2(4), end.clone()].concat());
            let new = library.dir.join("new.mp3");
            let paths = std::slice::from_ref(&old);
            let mut plan = plan_of(&library.app, &old, &[ARTIST]);
            plan.changes[0].rename_to = Some(key(&new));
            // A program that writes only the ID3v2 tag here has no image in it.
            if by == By::BothTags {
                let image = library.app.preview_cover_embed(paths, &cover()).unwrap();
                plan.changes[0].cover_change = image.changes[0].cover_change.clone();
            }
            let id = library.apply(&plan).id;
            let later = ("artist", Some("Later artist"));
            if by == By::BothTags {
                undo_harness::edit_outside(&new, TagField::Artist, "Later artist");
            } else {
                let v1 = v1_of(&new).unwrap();
                put(&new, &[id3v2_but(4, &[later]), sound(format), v1].concat());
            }
            let before = v1_of(&new).unwrap();
            let context = format!("{format:?}, {by:?}");
            let report = undo(&mut library.app, id, KEEP, &context);
            assert_eq!(kept(&report), ["artist"], "{context}");
            assert!(!new.exists() && covers(&old).is_empty(), "{context}");
            assert_same_v1(v1_of(&old).as_deref(), &before, &context);
            assert_eq!(tags(&old)[&TagField::Artist], "Later artist", "{context}");
        }
    }
}

/// One file keeps its fields, the other files get theirs back.
#[test]
fn c5_c1_only_the_file_that_was_edited_keeps_its_id3v1_tag() {
    let mut library = Library::open("one-edited");
    let (paths, ends) = several(&library);
    let id = library.apply(&plan_for(&library.app, &paths, &[ARTIST])).id;
    undo_harness::edit_outside(&paths[0], TagField::Artist, "Later artist");
    let before = v1_of(&paths[0]).unwrap();
    undo(&mut library.app, id, KEEP, "one edited");
    assert_ends(&paths[0], Some(&before), "one edited");
    for (path, v1) in paths.iter().zip(&ends).skip(1) {
        assert_ends(path, v1.as_deref(), "one edited");
    }
}

/// Another file was saved over the edited one. "Undo the untouched" does not write
/// into it.
#[test]
fn c5_guard_another_file_keeps_its_id3v1_tag() {
    let mut case = Case::new("another-file", Mp3, &old_v1());
    let id = case.apply(&[ARTIST]);
    let audio = audio_harness::other(Mp3, &short(Mp3), audio_harness::Other::AllOfIt);
    let audio = file(Mp3, &audio, &Tags::default());
    let v1 = old_v1().with("title", b"Another file").bytes();
    let another = [main_id3v2(4), audio, v1].concat();
    put(&case.path, &another);
    undo(&mut case.library.app, id, KEEP, "another file");
    assert!(read_file(&case.path) == another);
}

// ---------------------------------------------------------------------------
// 6. An undo that stops part-way
// ---------------------------------------------------------------------------

/// Everything is written, and then the history cannot be. The next undo, in a new
/// session, gives the same, also where a newer value stays.
#[test]
fn c6_an_undo_that_stops_at_the_history_can_be_started_again() {
    let mut library = Library::open("history");
    let (paths, ends) = several(&library);
    let batch = [ARTIST, ("title", Some("New title"))];
    let mut plan = plan_for(&library.app, &paths, &batch);
    let renamed = paths[1].with_file_name("новое.aac");
    plan.changes[1].rename_to = Some(key(&renamed));
    let id = library.apply(&plan).id;
    // A field of the batch, and one that is not in it.
    let mut later = TagEngine::read(&paths[0]).unwrap();
    for (field, value) in [
        (TagField::Artist, "Later artist"),
        (TagField::Album, "Later"),
    ] {
        later.tags.insert(field, value.to_string());
    }
    TagEngine::write(&later).unwrap();

    let journal = library.base.join("journal.sqlite");
    let other = rusqlite::Connection::open(journal).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let failed = run(&mut library.app, id, KEEP).unwrap_err();
    assert_eq!(code(&failed), "error.journal", "{failed}");
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    assert_eq!(history(&library.app), [id]);
    library.restart();
    undo(&mut library.app, id, KEEP, "started again");
    let mut first = ends[0].clone().unwrap();
    first[33..63].copy_from_slice(b"Later artist\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
    first[63..93].copy_from_slice(b"Later\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
    assert_ends(&paths[0], Some(&first), "started again");
    for (path, v1) in paths.iter().zip(&ends).skip(1) {
        assert_ends(path, v1.as_deref(), "started again");
    }
    assert_eq!(history(&library.app), [0i64; 0]);
}

/// The app was killed between the write of the fields and the one of the ID3v1 tag:
/// the ID3v2 tag is back, and the ID3v1 tag says the same as it.
#[test]
fn c6_an_undo_that_stopped_after_the_fields_gives_the_id3v1_tag_back() {
    for format in BOTH {
        for restart in [false, true] {
            let mut case = Case::new("after-fields", format, &old_v1());
            for edits in few_edits() {
                let context = format!("{format:?}, {edits:?}, restart: {restart}");
                let id = case.apply(&edits);
                let half = [main_id3v2(4), sound(format), copied_v1().bytes()].concat();
                put(&case.path, &half);
                if restart {
                    case.library.restart();
                }
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// One file of the batch cannot be written, each in turn.
#[cfg(unix)]
#[test]
fn c6_an_undo_that_stops_at_a_read_only_file_can_be_started_again() {
    use undo_harness::Shut;
    for locked in [0, 1] {
        for restart in [false, true] {
            let mut library = Library::open("read-only");
            let bytes = [main_id3v2(4), sound(Mp3), old_v1().bytes()].concat();
            let paths = ["A", "B"].map(|dir| library.file(&format!("{dir}/track.mp3"), &bytes));
            let id = library.apply(&plan_for(&library.app, &paths, &[ARTIST])).id;
            let applied = read_file(&paths[locked]);
            let (Some(folder), Some(file)) = (
                Shut::folder(paths[locked].parent().unwrap()),
                Shut::new(&paths[locked], 0o444),
            ) else {
                return;
            };
            run(&mut library.app, id, STRICT).unwrap_err();
            assert!(read_file(&paths[locked]) == applied, "the locked file");
            assert_eq!(history(&library.app), [id]);
            drop((folder, file));
            if restart {
                library.restart();
            }
            undo(&mut library.app, id, STRICT, "started again");
            for path in &paths {
                assert_ends(path, Some(&old_v1().bytes()), "started again");
            }
        }
    }
}

/// A write that a full disk stops, at many places of the file: no part of a tag is
/// left, and the next undo gives the ID3v1 tag back.
#[cfg(unix)]
#[test]
fn c6_an_undo_that_a_failed_write_stops_can_be_started_again() {
    write_limit::alone(
        "c6_an_undo_that_a_failed_write_stops_can_be_started_again",
        || {
            for format in BOTH {
                let mut library = Library::open("full-disk");
                // The journal is a file too, and must stay shorter than the limits.
                let sound = sound(format);
                let audio = sound.repeat(1_000_000 / sound.len());
                let v1 = old_v1().bytes();
                let title = "A long title ".repeat(1000);
                let long = [("title", Some(title.trim_end()))];
                let bytes = [id3v2_but(4, &long), audio.clone(), v1.clone()].concat();
                let path = library.file(&format!("a.{}", format.extension()), &bytes);
                let before = tags(&path);
                let edits = [("title", Some("New title")), ARTIST];
                // As one apply and one undo leave it, so that the lengths are known.
                let plan = plan_of(&library.app, &path, &edits);
                let id = library.apply(&plan).id;
                let short_v1 = v1_of(&path).unwrap();
                let short = read_file(&path).len();
                undo(&mut library.app, id, STRICT, "the lengths");
                let whole = read_file(&path).len();
                assert!(short + 1000 < whole, "{short}, {whole}");

                let mut stopped = 0;
                for limit in [
                    short - 200,
                    short - 125,
                    short - 64,
                    short - 1,
                    short,
                    (short + whole) / 2,
                    whole - 200,
                    whole - 125,
                    whole - 64,
                    whole - 1,
                ] {
                    for once in [false, true] {
                        let context = format!("{format:?}, {limit} of {whole}, once: {once}");
                        put(&path, &bytes);
                        let plan = plan_of(&library.app, &path, &edits);
                        let id = library.apply(&plan).id;
                        let (result, reached) =
                            write_limit::with(limit, once, || run(&mut library.app, id, STRICT));
                        if reached && result.is_err() {
                            stopped += 1;
                            let now = read_file(&path);
                            let found = tail(&now).unwrap_or_else(|| panic!("{context}: no tag"));
                            let end = [audio.as_slice(), &found].concat();
                            assert!(now.ends_with(&end), "{context}: junk after the audio");
                            let copied = values(&found);
                            let whole_tags = [&short_v1, &v1].map(|tag| values(tag));
                            // The step of the fields alone copies the title in part.
                            assert!(
                                whole_tags.contains(&copied)
                                    || found[63..] == copied_v1().bytes()[63..],
                                "{context}: a tag in part: {copied:?}"
                            );
                            let now = tags(&path);
                            assert!(
                                now == before || now == edited(&before, &edits),
                                "{context}: the fields in part: {now:?}"
                            );
                            assert_eq!(history(&library.app)[0], id, "{context}");
                            undo(&mut library.app, id, STRICT, &context);
                        } else {
                            result.unwrap_or_else(|err| panic!("{context}: {err}"));
                        }
                        assert_ends(&path, Some(&v1), &context);
                        assert!(read_file(&path).len() == whole, "{context}: the length");
                        assert_eq!(tags(&path), before, "{context}");
                    }
                }
                assert!(stopped >= 10, "{format:?}: {stopped} undos failed");
            }
        },
    );
}

// ---------------------------------------------------------------------------
// 7. After a restart, and from the journal of an older version
// ---------------------------------------------------------------------------

#[test]
fn c7_the_id3v1_tag_is_back_after_a_restart() {
    for format in BOTH {
        let mut case = Case::new("restart", format, &old_v1());
        for (name, v1) in shapes() {
            case.set_v1(&v1);
            for edits in few_edits() {
                let context = format!("{format:?}, {name}, {edits:?}");
                let id = case.apply(&edits);
                case.library.restart();
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// Make the journal one that version 1.19.1 wrote. It kept an ID3v1 tag only when the
/// batch took it from the file.
fn use_older_journal(library: &mut Library, keeps_tag: bool) {
    use_the_journal_of_an_older_version(library);
    if !keeps_tag {
        let older = rusqlite::Connection::open(library.base.join("older.sqlite")).unwrap();
        older.execute_batch("DELETE FROM id3v1_tags").unwrap();
    }
}

/// "As today": the ID3v1 tag says the same as the ID3v2 tag.
#[test]
fn c7_guard_a_batch_of_an_older_version_is_undone_as_before() {
    for format in BOTH {
        for edits in few_edits() {
            let context = format!("{format:?}, {edits:?}");
            let mut case = Case::new("older", format, &old_v1());
            let id = case.apply(&edits);
            use_older_journal(&mut case.library, false);
            case.undo(id, &context);
            case.assert_v1(&copied_v1().bytes(), &context);
            assert_eq!(tags(&case.path), case.tags, "{context}");
            let redo = case.library.app.redo_with(&mut |_| {});
            assert!(redo.is_ok_and(|batch| batch.is_some()), "{context}: redo");
        }
    }
}

/// The older history has the 128 bytes of a tag that the batch took from the file.
#[test]
fn c7_guard_an_id3v1_tag_that_an_older_version_removed_comes_back() {
    for format in BOTH {
        let v1 = V1 {
            pad: b' ',
            genre: 200,
            ..old_v1()
        };
        let mut case = Case::new("older-cleared", format, &v1);
        let paths = std::slice::from_ref(&case.path);
        let plan = case.library.app.preview_clear_tags(paths).unwrap();
        let id = case.library.apply(&plan).id;
        case.assert_no_v1("cleared");
        use_older_journal(&mut case.library, true);
        case.undo(id, "the older history");
        case.assert_back(&format!("{format:?}"));
    }
}

// ---------------------------------------------------------------------------
// 8. A file without an ID3v1 tag, and the rest of the file
// ---------------------------------------------------------------------------

#[test]
fn c8_guard_a_file_without_an_id3v1_tag_does_not_get_one() {
    for format in BOTH {
        for between in [Vec::new(), ape()] {
            let mut library = Library::open("no-tag");
            let end = [sound(format), between.clone()].concat();
            let bytes = [main_id3v2(4), end].concat();
            let path = library.file(&format!("a.{}", format.extension()), &bytes);
            let before = tags(&path);
            for edits in few_edits() {
                for mode in [STRICT, KEEP, OVERWRITE] {
                    put(&path, &bytes);
                    let id = library.apply(&plan_of(&library.app, &path, &edits)).id;
                    undo_harness::edit_outside(&path, TagField::Album, "Later album");
                    let context = format!("{format:?}, {edits:?}, {mode:?}");
                    undo(&mut library.app, id, mode, &context);
                    let now = read_file(&path);
                    assert_eq!(tail(&now), None, "{context}");
                    if between.is_empty() {
                        assert!(now.ends_with(&sound(format)), "{context}");
                    }
                    let expected = edited(&before, &[("album", Some("Later album"))]);
                    assert_eq!(tags(&path), expected, "{context}");
                }
            }
        }
    }
}

/// "As today" is what the undo of the same edit leaves in a file that has no ID3v1
/// tag: what stands before the tag does not depend on it.
#[test]
fn c8_the_rest_of_the_file_is_the_one_of_a_file_without_an_id3v1_tag() {
    for format in BOTH {
        for (version, between) in [(3, Vec::new()), (4, Vec::new()), (4, ape())] {
            let id3v2 = main_id3v2(version);
            let rest = [id3v2.clone(), sound(format), between.clone()].concat();
            let all = match version {
                3 => few_edits().to_vec(),
                _ => single_edits(),
            };
            let mut library = Library::open("control");
            let path = library.dir.join(format!("track.{}", format.extension()));
            let mut expected = Vec::new();
            for edits in &all {
                put(&path, &rest);
                let id = library.apply(&plan_of(&library.app, &path, edits)).id;
                undo(&mut library.app, id, STRICT, "control");
                expected.push(read_file(&path));
            }
            // One library at a time.
            drop(library);
            let mut case = Case::with("rest", format, &id3v2, &between, &old_v1(), "");
            for (edits, expected) in all.iter().zip(&expected) {
                let context = format!("{format:?}, ID3v2.{version}, {edits:?}");
                put(&case.path, &case.bytes);
                let id = case
                    .library
                    .apply(&plan_of(&case.library.app, &case.path, edits))
                    .id;
                case.undo(id, &context);
                let now = read_file(&case.path);
                assert_same_v1(tail(&now).as_deref(), &case.v1, &context);
                assert!(
                    now[..now.len() - 128] == expected[..],
                    "{context}: another file before the ID3v1 tag"
                );
            }
        }
    }
}

/// A Lyrics3 block has its place right in front of the ID3v1 tag.
#[test]
fn c8_a_lyrics3_block_stays_in_front_of_the_id3v1_tag() {
    let lyrics = lyrics3v2(&[("LYR", "Words of a song"), ("EAL", "An album")]);
    for between in [lyrics3v1("Words of a song"), lyrics] {
        let mut case = Case::with("lyrics3", Mp3, &main_id3v2(4), &between, &old_v1(), "");
        for edits in few_edits() {
            let id = case.apply(&edits);
            case.undo(id, "lyrics3");
            case.assert_back(&format!("{edits:?}"));
        }
    }
}

/// A batch with only an image, and an edit in a format where the ID3v1 tag does not
/// follow the other tag, did not touch the ID3v1 tag before either.
#[test]
fn guard_an_id3v1_tag_that_the_batch_did_not_write_stays() {
    for format in BOTH {
        let mut case = Case::new("only-image", format, &old_v1());
        for (name, v1) in shapes() {
            case.set_v1(&v1);
            let paths = std::slice::from_ref(&case.path);
            let plan = case.library.app.preview_cover_embed(paths, &cover());
            let id = case.library.apply(&plan.unwrap()).id;
            case.undo(id, name);
            case.assert_back(&format!("{format:?}, {name}"));
        }
    }
    for format in [WavPack, MonkeysAudio, Musepack7, Musepack8] {
        let mut library = Library::open("other-formats");
        let v1 = V1 {
            pad: b' ',
            ..old_v1()
        };
        let bytes = [file(format, &short(format), &Tags::by("Main")), v1.bytes()].concat();
        let path = library.file(&format.file_name(), &bytes);
        let id = library.apply(&plan_of(&library.app, &path, &[ARTIST])).id;
        undo(&mut library.app, id, STRICT, "other formats");
        assert_ends(&path, Some(&v1.bytes()), &format!("{format:?}"));
    }
}

// ---------------------------------------------------------------------------
// More of criterion 3
// ---------------------------------------------------------------------------

/// With no title, artist and album in the ID3v2 tag, the ID3v1 tag is the only one
/// that could name the track. It must not name it again.
#[test]
fn c3_names_that_were_all_cleared_later_stay_empty() {
    let clear = [("title", None), ("artist", None), ("album", None)];
    let expected = clear
        .iter()
        .fold(old_v1(), |v1, (field, _)| v1.with(field, b""));
    for format in BOTH {
        let mut case = Case::new("all-names", format, &old_v1());
        for by in [By::App, By::BothTags] {
            for mode in [STRICT, KEEP, OVERWRITE] {
                let context = format!("{format:?}, {by:?}, {mode:?}");
                let batch = [("bpm", Some("140"))];
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &clear);
                undo(&mut case.library.app, id, mode, &context);
                let found = v1_of(&case.path).expect("an ID3v1 tag");
                assert_eq!(values(&found), values(&expected.bytes()), "{context}");
                assert_eq!(tags(&case.path), edited(&case.tags, &clear), "{context}");
            }
        }
    }
}

/// The app shows the values of the ID3v1 tag when it is the first in the read
/// priority.
#[test]
fn c3_a_newer_value_stays_when_the_app_reads_id3v1_first() {
    let settings = SettingsDto {
        read_priority: vec!["id3v1".to_string(), "id3v2".to_string()],
        ..SettingsDto::default()
    };
    let later = [("album", Some("Later album"))];
    let expected = old_v1().with("album", b"Later album").bytes();
    for format in BOTH {
        let mut case = Case::new("id3v1-first", format, &old_v1());
        case.library.app.apply_settings(&settings);
        case.tags = tags(&case.path);
        assert_eq!(case.tags[&TagField::Album], "Old album");
        for by in [By::App, By::BothTags] {
            for (batch, mode) in [
                (vec![ARTIST], STRICT),
                (vec![ARTIST], KEEP),
                (vec![ARTIST, ("album", Some("New album"))], KEEP),
            ] {
                let context = format!("{format:?}, {by:?}, {batch:?}, {mode:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &later);
                let report = undo(&mut case.library.app, id, mode, &context);
                assert_eq!(kept(&report).len(), batch.len() - 1, "{context}");
                let found = v1_of(&case.path).expect("an ID3v1 tag");
                assert_eq!(values(&found), values(&expected), "{context}");
                assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
            }
        }
    }
}

/// Another program changed a value only in the ID3v1 tag, in a field that the batch
/// did not change.
#[test]
fn c3_a_value_that_was_changed_later_only_in_id3v1_stays() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for format in BOTH {
        let mut case = Case::new("only-id3v1", format, &old_v1());
        for (n, (field, _, bytes)) in LATER.iter().enumerate() {
            for batch in [ARTIST, ("title", Some("New title")), ("bpm", None)] {
                if batch.0 == *field {
                    continue;
                }
                let mode = modes[n % 3];
                let context = format!("{format:?}, {batch:?}, {field}, {mode:?}");
                let id = case.apply(&[batch]);
                let mut now = read_file(&case.path);
                let (_, place) = PLACES.iter().find(|(name, _)| name == field).unwrap();
                let at = now.len() - 128;
                let later = old_v1().with(field, bytes).bytes();
                now[at + place.start..at + place.end].copy_from_slice(&later[place.clone()]);
                put(&case.path, &now);
                if n == 0 {
                    case.library.restart();
                }
                undo(&mut case.library.app, id, mode, &context);
                let found = v1_of(&case.path).expect("an ID3v1 tag");
                assert_eq!(values(&found), values(&later), "{context}");
                // The ID3v2 tag does not have the newer value.
                assert_eq!(tags(&case.path), case.tags, "{context}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// More of criterion 1: other blocks in the same plan
// ---------------------------------------------------------------------------

/// The change of a block that a plan makes besides its edits.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Block {
    Remove(&'static str),
    Convert(&'static str, &'static str),
    Version,
    Encoding,
}

impl Block {
    /// Put this change into a plan with one file.
    fn add_to(self, app: &App, path: &Path, plan: &mut PlanDto) {
        let paths = &[path.to_path_buf()];
        let blocks = match self {
            Self::Remove(kind) => app.preview_remove_tag_block(paths, kind),
            Self::Convert(from, to) => app.preview_convert_tag_block(paths, from, to, None),
            Self::Version => app.preview_convert_tag_block(paths, "id3v2", "id3v2", Some("id3v23")),
            Self::Encoding => app.preview_fix_encoding(paths),
        };
        let blocks = blocks.unwrap();
        assert_eq!(blocks.changes.len(), 1, "{self:?} has nothing to do");
        plan.changes[0].block_changes = blocks.changes[0].block_changes.clone();
        assert!(!plan.changes[0].block_changes.is_empty());
    }
}

/// An ID3v2.3 tag with windows-1251 text that it calls Latin-1.
fn cyrillic_id3v2() -> Vec<u8> {
    let text = |id, value| id3_frame(3, id, &[vec![0], cp1251(value)].concat());
    id3_tag(
        3,
        &[
            text(b"TIT2", "Название"),
            text(b"TPE1", "Исполнитель"),
            text(b"TALB", "Альбом"),
            text(b"TBPM", "128"),
        ],
    )
}

#[test]
fn c1_the_id3v1_tag_is_back_after_a_removed_or_converted_block_too() {
    let main = main_id3v2(4);
    let cyrillic = V1 {
        title: cp1251("Старое название"),
        pad: b' ',
        ..old_v1()
    };
    let cases = [
        (Mp3, Block::Remove("id3v2"), &main, vec![], old_v1(), ""),
        (Aac, Block::Remove("id3v2"), &main, vec![], old_v1(), ""),
        (Mp3, Block::Remove("id3v2"), &main, ape(), old_v1(), ""),
        (
            Mp3,
            Block::Convert("id3v2", "ape"),
            &main,
            vec![],
            old_v1(),
            "",
        ),
        (
            Mp3,
            Block::Convert("id3v2", "ape"),
            &main,
            ape(),
            old_v1(),
            "",
        ),
        (
            Mp3,
            Block::Convert("ape", "id3v2"),
            &main,
            ape(),
            old_v1(),
            "",
        ),
        (
            Mp3,
            Block::Convert("ape", "id3v2"),
            &vec![],
            ape(),
            old_v1(),
            "",
        ),
        (
            Mp3,
            Block::Encoding,
            &cyrillic_id3v2(),
            vec![],
            cyrillic.clone(),
            "windows-1251",
        ),
        (
            Aac,
            Block::Encoding,
            &cyrillic_id3v2(),
            vec![],
            cyrillic,
            "windows-1251",
        ),
    ];
    for (format, block, id3v2, between, v1, code_page) in cases {
        let mut case = Case::with("block-too", format, id3v2, &between, &v1, code_page);
        for edits in [
            vec![ARTIST],
            vec![("bpm", Some("140"))],
            vec![("title", Some("New")), ("publisher", Some("New label"))],
        ] {
            for rename in [false, true] {
                let context = format!(
                    "{format:?}, {block:?}, {} bytes of ID3v2, {edits:?}, rename: {rename}",
                    id3v2.len()
                );
                put(&case.path, &case.bytes);
                let app = &case.library.app;
                let mut plan = plan_of(app, &case.path, &edits);
                block.add_to(app, &case.path, &mut plan);
                if rename {
                    let new = case.path.with_file_name("новое имя");
                    let new = new.with_extension(format.extension());
                    plan.changes[0].rename_to = Some(key(&new));
                }
                let id = case.library.apply(&plan).id;
                assert_eq!(case.path.exists(), !rename, "{context}");
                case.undo(id, &context);
                assert_eq!(case.library.tree().len(), 1, "{context}");
                assert_same_v1(v1_of(&case.path).as_deref(), &case.v1, &context);
                assert_eq!(tags(&case.path), case.tags, "{context}: the fields");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// ID3v1 tags that read as empty, beside no name in ID3v2
// ---------------------------------------------------------------------------

/// Tags with nothing that a reader shows, but with bytes of their own.
fn unread() -> [(&'static str, V1); 4] {
    let blank = empty_v1(0, 255);
    let year = b"19??".to_vec();
    let title = b"\0text after the end".to_vec();
    [
        ("blank", blank.clone()),
        (
            "the year 19??",
            V1 {
                year,
                ..blank.clone()
            },
        ),
        ("the genre 200", empty_v1(0, 200)),
        ("text after a zero byte", V1 { title, ..blank }),
    ]
}

/// ID3v2 tags with no field that ID3v1 has.
fn nameless() -> [(&'static str, Vec<u8>); 3] {
    [
        ("only a BPM", id3_tag(4, &[frame(4, "bpm", "128")])),
        ("only an image", id3_tag(4, &[image_frame(4)])),
        ("no ID3v2 tag", Vec::new()),
    ]
}

const NAMES: [Edit; 3] = [
    ("title", Some("New title")),
    ARTIST,
    ("album", Some("New album")),
];

/// A file of each kind: its name, its bytes, and its ID3v1 tag.
fn unread_files() -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let mut files = Vec::new();
    for format in BOTH {
        for (id3v2, (_, bytes)) in nameless().into_iter().enumerate() {
            for (tag, (_, v1)) in unread().into_iter().enumerate() {
                let name = format!("{id3v2}-{tag}.{}", format.extension());
                let v1 = v1.bytes();
                let bytes = [bytes.clone(), sound(format), v1.clone()].concat();
                files.push((name, bytes, v1));
            }
        }
    }
    files
}

#[test]
fn c1_an_id3v1_tag_that_reads_as_empty_is_back_after_the_first_name() {
    for format in BOTH {
        for (name, id3v2) in nameless() {
            let mut case = Case::with("first-name", format, &id3v2, &[], &old_v1(), "");
            for (shape, v1) in unread() {
                case.set_v1(&v1);
                for (n, edit) in NAMES.into_iter().enumerate() {
                    let context = format!("{format:?}, {name}, {shape}, {edit:?}");
                    let id = case.apply(&[edit]);
                    assert!(v1_of(&case.path).is_some(), "{context}: the edit");
                    if n == 0 {
                        case.library.restart();
                    }
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

#[test]
fn c4_an_id3v1_tag_that_read_as_empty_and_is_gone_does_not_come_back() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for format in BOTH {
        for (name, id3v2) in nameless() {
            let mut case = Case::with("empty-gone", format, &id3v2, &[], &old_v1(), "");
            for (shape, v1) in unread() {
                case.set_v1(&v1);
                for (n, by_app) in [true, false].into_iter().enumerate() {
                    let edit = NAMES[n];
                    let context = format!("{format:?}, {name}, {shape}, by the app: {by_app}");
                    let id = case.apply(&[edit]);
                    if by_app {
                        let paths = std::slice::from_ref(&case.path);
                        let plan = case.library.app.preview_remove_tag_block(paths, "id3v1");
                        case.library.apply(&plan.unwrap());
                    } else {
                        let mut bytes = read_file(&case.path);
                        assert!(tail(&bytes).is_some(), "{context}: the edit");
                        bytes.truncate(bytes.len() - 128);
                        put(&case.path, &bytes);
                    }
                    case.assert_no_v1(&context);
                    undo(&mut case.library.app, id, modes[n], &context);
                    case.assert_no_v1(&context);
                    assert_eq!(tags(&case.path), case.tags, "{context}");
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// More of criterion 6
// ---------------------------------------------------------------------------

/// The app was killed in the undo: the name, the blocks and the fields are back, and
/// the ID3v1 tag still has the values of the batch or those of the ID3v2 tag. The
/// journal has no fingerprint of the file then.
#[test]
fn c6_an_undo_that_was_killed_before_the_id3v1_tag_is_finished() {
    for (format, block) in [
        (Mp3, None),
        (Aac, None),
        (Mp3, Some(Block::Remove("ape"))),
        (Mp3, Some(Block::Version)),
        (Aac, Some(Block::Version)),
    ] {
        let between = match block {
            Some(Block::Remove(_)) => ape(),
            _ => Vec::new(),
        };
        let id3v2 = main_id3v2(4);
        let mut case = Case::with("killed", format, &id3v2, &between, &old_v1(), "");
        for rename in [false, true] {
            let new = case
                .path
                .with_file_name("new")
                .with_extension(format.extension());
            put(&case.path, &case.bytes);
            let app = &case.library.app;
            let mut plan = plan_of(app, &case.path, &[ARTIST, ("isrc", None)]);
            if let Some(block) = block {
                block.add_to(app, &case.path, &mut plan);
            }
            let mut end = case.path.clone();
            if rename {
                plan.changes[0].rename_to = Some(key(&new));
                end.clone_from(&new);
            }
            // What an undo leaves in front of the ID3v1 tag.
            let id = case.library.apply(&plan).id;
            let of_batch = v1_of(&end).unwrap();
            case.undo(id, "the whole undo");
            let whole = read_file(&case.path);
            let rest = &whole[..whole.len() - 128];

            for v1 in [of_batch, copied_v1().bytes()] {
                let context = format!("{format:?}, {block:?}, rename: {rename}, {:?}", values(&v1));
                put(&case.path, &case.bytes);
                let id = case.library.apply(&plan).id;
                let _ = std::fs::remove_file(&new);
                put(&case.path, &[rest, &v1].concat());
                let journal = case.library.base.join("journal.sqlite");
                let journal = rusqlite::Connection::open(journal).unwrap();
                journal.execute("DELETE FROM applied_files", []).unwrap();
                drop(journal);
                case.library.restart();
                case.undo(id, &context);
                assert_same_v1(v1_of(&case.path).as_deref(), &case.v1, &context);
                assert_eq!(tags(&case.path), case.tags, "{context}: the fields");
                assert_eq!(case.library.tree().len(), 1, "{context}");
            }
        }
    }
}

/// The undo writes the files with a tag that reads as empty, and stops at the last
/// file of the batch.
#[cfg(unix)]
#[test]
fn c6_tags_that_read_as_empty_are_back_after_an_undo_that_stopped_at_another_file() {
    use undo_harness::Shut;
    for restart in [false, true] {
        let mut library = Library::open("stopped-empty");
        let files = unread_files();
        let mut paths = Vec::new();
        for (name, bytes, _) in &files {
            paths.push(library.file(name, bytes));
        }
        let last = [main_id3v2(4), sound(Mp3), old_v1().bytes()].concat();
        paths.push(library.file("Locked/last.mp3", &last));
        let id = library
            .apply(&plan_for(&library.app, &paths, &[NAMES[0]]))
            .id;
        assert!(paths.iter().all(|path| v1_of(path).is_some()));
        let locked = paths.pop().unwrap();
        let (Some(folder), Some(file)) = (
            Shut::folder(locked.parent().unwrap()),
            Shut::new(&locked, 0o444),
        ) else {
            return;
        };
        run(&mut library.app, id, STRICT).unwrap_err();
        assert_eq!(tags(&locked)[&TagField::Title], "New title");
        drop((folder, file));
        if restart {
            library.restart();
        }
        undo(&mut library.app, id, STRICT, "the second try");
        for (path, (_, _, v1)) in paths.iter().zip(&files) {
            assert_ends(path, Some(v1), "the second try");
            assert!(!tags(path).contains_key(&TagField::Title), "{path:?}");
        }
        assert_ends(&locked, Some(&old_v1().bytes()), "the second try");
    }
}

/// The first write of the undo that gets to the end of the file fails. The file gets
/// shorter, so it fails once: the limit would also stop the bytes that go back.
#[cfg(unix)]
#[test]
fn c6_a_tag_that_reads_as_empty_is_back_after_a_failed_write() {
    write_limit::alone(
        "c6_a_tag_that_reads_as_empty_is_back_after_a_failed_write",
        || {
            let mut stopped = 0;
            let mut library = Library::open("full-disk-empty");
            // Longer than the journal, which is a file too.
            let audio = sound(Mp3).repeat(200);
            for (name, id3v2) in nameless() {
                for (shape, v1) in unread() {
                    let v1 = v1.bytes();
                    let bytes = [id3v2.clone(), audio.clone(), v1.clone()].concat();
                    let path = library.file("a.mp3", &bytes);
                    let before = tags(&path);
                    let plan = plan_of(&library.app, &path, &[NAMES[0]]);
                    let id = library.apply(&plan).id;
                    undo(&mut library.app, id, STRICT, "the lengths");
                    let undone = read_file(&path);
                    let rest = undone.len() - tail(&undone).map_or(0, |tag| tag.len());
                    for limit in [rest + 64, rest - 1] {
                        let context = format!("{name}, {shape}, {limit}, {rest}");
                        put(&path, &bytes);
                        let id = library.apply(&plan).id;
                        let (result, reached) =
                            write_limit::with(limit, true, || run(&mut library.app, id, STRICT));
                        if result.is_err() {
                            assert!(reached, "{context}: {result:?}");
                            stopped += 1;
                            if stopped % 3 == 0 {
                                library.restart();
                            }
                            undo(&mut library.app, id, STRICT, &context);
                        }
                        assert_ends(&path, Some(&v1), &context);
                        assert!(
                            read_file(&path).ends_with(&[&audio[..], &v1].concat()),
                            "{context}: not only the tag stands after the audio"
                        );
                        assert_eq!(tags(&path), before, "{context}");
                    }
                }
            }
            let journal = std::fs::metadata(library.base.join("journal.sqlite")).unwrap();
            assert!((journal.len() as usize) < audio.len(), "a long journal");
            assert!(stopped >= 12, "{stopped} undos failed");
        },
    );
}

// ---------------------------------------------------------------------------
// Criterion 3: the same value in another spelling
// ---------------------------------------------------------------------------

/// What another program writes into the ID3v1 tag: the bytes of a field, cut to its
/// place and padded with zeros.
fn spelled(v1: &[u8], field: &str, bytes: &[u8]) -> Vec<u8> {
    let (_, place) = PLACES.iter().find(|(name, _)| *name == field).unwrap();
    // The track number is the second byte of its place.
    let mut text = if field == "track" {
        vec![0]
    } else {
        Vec::new()
    };
    text.extend(bytes);
    text.resize(place.len(), 0);
    let mut v1 = v1.to_vec();
    v1[place.clone()].copy_from_slice(&text);
    v1
}

/// Apply `batch`, let another program change the BPM and write both tags, with these
/// bytes in ID3v1, and undo the batch: the tag is the one from before the batch.
#[track_caller]
fn assert_no_newer_value(
    case: &mut Case,
    main: &[Edit],
    batch: Edit,
    spellings: &[(&str, &[u8])],
    context: &str,
) {
    let id = case.apply(&[batch]);
    let applied = v1_of(&case.path).unwrap();
    let v1 = spellings
        .iter()
        .fold(applied, |v1, (field, bytes)| spelled(&v1, field, bytes));
    let later = ("bpm", Some("150"));
    let id3v2 = id3v2_but(4, &[main, &[batch, later]].concat());
    let end = &case.end[..case.end.len() - 128];
    put(&case.path, &[&id3v2, end, &v1].concat());
    let expected = edited(&case.tags, &[batch, later]);
    assert_eq!(tags(&case.path), expected, "{context}: the later edit");
    case.undo(id, context);
    case.assert_v1(&case.v1, context);
    assert_eq!(tags(&case.path), edited(&case.tags, &[later]), "{context}");
}

#[test]
fn c3_a_cyrillic_value_in_another_code_page_is_not_a_newer_value() {
    let short = [("title", Some("Название")), ("album", Some("Альбом"))];
    let long = [
        ("title", Some("Очень длинное название одной старой песни")),
        ("album", Some("Альбом с длинным названием и годом 1999")),
    ];
    for format in BOTH {
        for code_page in ["", "windows-1251"] {
            for main in [&short, &long] {
                let id3v2 = id3v2_but(4, main);
                let mut case = Case::with("spelling", format, &id3v2, &[], &old_v1(), code_page);
                let texts = main.map(|(field, value)| (field, value.unwrap()));
                for (name, encode) in [
                    ("windows-1251", cp1251 as fn(&str) -> Vec<u8>),
                    ("UTF-8", |text| text.as_bytes().to_vec()),
                ] {
                    let bytes = texts.map(|(field, text)| {
                        let mut bytes = encode(text);
                        bytes.truncate(30);
                        (field, bytes)
                    });
                    let bytes = bytes.each_ref().map(|(field, text)| (*field, &text[..]));
                    let context = format!("{format:?}, {code_page:?}, {name}, {}", texts[0].1);
                    assert_no_newer_value(&mut case, main, ARTIST, &bytes, &context);
                }
            }
        }
    }
}

/// The app writes the same Cyrillic values with other bytes after a change of the
/// setting.
#[test]
fn c3_a_later_edit_in_another_code_page_brings_no_newer_values() {
    let main = [("title", Some("Название")), ("album", Some("Альбом"))];
    for format in BOTH {
        for (before, after) in [
            ("", "windows-1251"),
            ("windows-1251", "koi8-r"),
            ("windows-1251", ""),
        ] {
            let id3v2 = id3v2_but(4, &main);
            let mut case = Case::with("setting", format, &id3v2, &[], &old_v1(), before);
            let id = case.apply(&[ARTIST]);
            let applied = v1_of(&case.path).unwrap();
            case.library.app.apply_settings(&SettingsDto {
                legacy_code_page: after.to_string(),
                ..SettingsDto::default()
            });
            let later = ("bpm", Some("150"));
            case.edit_later(By::App, &[ARTIST], &[later]);
            let context = format!("{format:?}, {before:?}, then {after:?}");
            if after == "windows-1251" {
                let edited = v1_of(&case.path).unwrap();
                assert_ne!(edited, applied, "{context}: the same spelling");
            }
            case.undo(id, &context);
            case.assert_v1(&case.v1, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &[later]), "{context}");
        }
    }
}

/// ID3v1 cannot hold these values as they are, and each program has its own way.
/// 44 is what is left of 300 in one byte, and 12 is "Other".
#[test]
fn c3_a_value_that_id3v1_holds_in_another_way_is_not_a_newer_value() {
    let main = [
        (
            "title",
            Some("A long title that has many more than thirty letters"),
        ),
        ("artist", Some("One artist\0Another one")),
        ("genre", Some("A genre that no list has")),
        ("track", Some("300")),
    ];
    let spellings: [(&str, &[u8]); 4] = [
        ("title", b"A long title that has many"),
        ("artist", b"One artist/Another one"),
        ("track", &[44]),
        ("genre", &[12]),
    ];
    let shown = "One artist; Another one";
    for format in BOTH {
        let id3v2 = id3v2_but(4, &main);
        let mut case = Case::with("other-way", format, &id3v2, &[], &old_v1(), "");
        assert_eq!(case.tags[&TagField::Artist], shown);
        for batch in [("album", Some("New album")), ("composer", None)] {
            for spelling in &spellings {
                let context = format!("{format:?}, {batch:?}, {spelling:?}");
                let one = std::slice::from_ref(spelling);
                assert_no_newer_value(&mut case, &main, batch, one, &context);
            }
            let context = format!("{format:?}, {batch:?}, all of them");
            assert_no_newer_value(&mut case, &main, batch, &spellings, &context);
        }
    }
}

// ---------------------------------------------------------------------------
// The undo of a block brings its old values back, over a newer one
// ---------------------------------------------------------------------------

/// The undo of a fixed encoding puts the whole old ID3v2 block back. So the later
/// album stays nowhere, and not in ID3v1 either.
#[test]
fn c1_c3_a_later_value_that_the_old_block_replaces_is_not_in_id3v1() {
    let cyrillic = V1 {
        album: cp1251("Старый альбом"),
        pad: b' ',
        ..old_v1()
    };
    for format in BOTH {
        for v1 in [old_v1(), cyrillic.clone()] {
            let id3v2 = cyrillic_id3v2();
            let mut case = Case::with("fixed", format, &id3v2, &[], &v1, "windows-1251");
            assert_eq!(case.tags[&TagField::Album], "Альбом");
            for by in [By::App, By::BothTags] {
                for restart in [false, true] {
                    let context = format!("{format:?}, {by:?}, restart: {restart}");
                    put(&case.path, &case.bytes);
                    let app = &case.library.app;
                    let mut plan = plan_of(app, &case.path, &[ARTIST]);
                    Block::Encoding.add_to(app, &case.path, &mut plan);
                    let id = case.library.apply(&plan).id;
                    case.edit_later(by, &[ARTIST], &[("album", Some("Later album"))]);
                    let later = v1_of(&case.path).unwrap();
                    assert!(later[63..].starts_with(b"Later album\0"), "{context}");
                    if restart {
                        case.library.restart();
                    }
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Criterion 6: an edit between the two tries
// ---------------------------------------------------------------------------

/// The undo gives the name and the fields back, in an ID3v2.4 tag with UTF-8 text, and
/// then the disk is full for the ID3v2.3 tag that the file had, with UTF-16 text. Another
/// program changes the BPM before the next try.
#[cfg(unix)]
#[test]
fn c6_an_edit_after_an_undo_that_stopped_does_not_change_the_result() {
    write_limit::alone(
        "c6_an_edit_after_an_undo_that_stopped_does_not_change_the_result",
        || {
            let composer = "A long list of composers ".repeat(2000);
            let main = [("composer", Some(composer.trim_end()))];
            let id3v2 = id3v2_but(3, &main);
            let v1 = old_v1().bytes();
            for format in BOTH {
                let sound = sound(format);
                // Longer than the journal, which is a file too.
                let audio = sound.repeat(1_000_000 / sound.len());
                let mut library = Library::open("edit-between");
                let old = library.dir.join(format!("old.{}", format.extension()));
                let new = old.with_file_name(format!("новое.{}", format.extension()));
                for by in [By::BothTags, By::Id3v2Only] {
                    for restart in [false, true] {
                        let context = format!("{format:?}, {by:?}, restart: {restart}");
                        put(&old, &[&id3v2[..], &audio, &v1].concat());
                        let before = tags(&old);
                        let mut plan = plan_of(&library.app, &old, &[ARTIST, ("composer", None)]);
                        plan.changes[0].rename_to = Some(key(&new));
                        let id = library.apply(&plan).id;

                        // The 50,000 letters fit in UTF-8, but not in UTF-16.
                        let limit = read_file(&new).len() + 70_000;
                        let (result, reached) =
                            write_limit::with(limit, false, || run(&mut library.app, id, STRICT));
                        assert!(reached && result.is_err(), "{context}: {result:?}");
                        // Where it stopped: the name and the fields are back, and the
                        // ID3v2 tag has another version than before the batch.
                        assert!(old.exists() && !new.exists(), "{context}");
                        assert_eq!(tags(&old), before, "{context}: the fields");
                        assert!(read_file(&old).starts_with(b"ID3\x04"), "{context}");
                        if restart {
                            library.restart();
                        }

                        let later = ("bpm", Some("150"));
                        if by == By::BothTags {
                            undo_harness::edit_outside(&old, TagField::Bpm, "150");
                        } else {
                            let v1 = v1_of(&old).expect("an ID3v1 tag");
                            let id3v2 = id3v2_but(4, &[main[0], later]);
                            put(&old, &[&id3v2[..], &audio, &v1].concat());
                        }
                        undo(&mut library.app, id, STRICT, &context);
                        let found = v1_of(&old).expect("an ID3v1 tag");
                        assert_eq!(values(&found), values(&v1), "{context}");
                        assert_eq!(tags(&old), edited(&before, &[later]), "{context}");
                    }
                }
                let journal = std::fs::metadata(library.base.join("journal.sqlite"));
                assert!((journal.unwrap().len() as usize) < audio.len());
            }
        },
    );
}
