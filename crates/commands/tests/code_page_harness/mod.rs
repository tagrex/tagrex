//! For the tests of #1089 to #1092: WAV and AIFF files whose INFO list or text chunks
//! have bytes that a test states, and the same bytes read back with the parser of this
//! file, not through the app or the tag library.
//!
//! The layouts are those of RIFF, EA IFF 85, AIFF 1.3 and AIFF-C.
//!
//! "Old text" is text that is not UTF-8. The twin of a set of items says the same in
//! UTF-8, so a test can ask for "as for UTF-8 items" without a copy of the rules.
//!
//! The crate root must have `mod lyrics_fixture;`, `mod lyrics_harness;` and
//! `mod mka_fixture;`.
#![allow(dead_code)]

use std::cell::Cell;
use std::path::{Path, PathBuf};

use crate::lyrics_fixture::{
    cp1251, id3_frame, id3_tag, iff_chunk, latin1_bytes, text_utf16, txxx_utf16, utf16,
};
use crate::lyrics_harness::{key, put, Library};
use tagrex_commands::{App, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{TagEngine, TagField, TagMap};

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

/// The code page that a program wrote a text in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Page {
    Utf8,
    /// windows-1251.
    Cyrillic,
    /// windows-1252.
    Western,
}

use Page::*;

impl Page {
    pub fn bytes(self, text: &str) -> Vec<u8> {
        match self {
            Utf8 => text.as_bytes().to_vec(),
            Cyrillic => cp1251(text),
            // The signs of 0x80 to 0x9F are not those of Latin-1.
            Western => text
                .chars()
                .flat_map(|c| match c {
                    '’' => vec![0x92],
                    '–' => vec![0x96],
                    _ => latin1_bytes(&c.to_string()),
                })
                .collect(),
        }
    }
}

/// One entry of an INFO list, or one text chunk: the id, and every byte of the value
/// without the pad byte.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Item {
    pub id: String,
    pub value: Vec<u8>,
}

pub fn item(id: &str, value: impl AsRef<[u8]>) -> Item {
    Item {
        id: id.to_string(),
        value: value.as_ref().to_vec(),
    }
}

impl Item {
    pub fn is_old_text(&self) -> bool {
        // The numbers of a `COMT` chunk are no text.
        match self.id.as_str() {
            "COMT" => comments_in(&self.value)
                .iter()
                .any(|(_, _, text)| std::str::from_utf8(text).is_err()),
            _ => std::str::from_utf8(&self.value).is_err(),
        }
    }
}

/// What an item says: a text in a code page, with these bytes after it.
#[derive(Debug, Clone)]
pub enum Entry {
    Text(&'static str, Page, &'static str, &'static [u8]),
    /// A `COMT` chunk: the time, the marker and the text of each comment.
    Comments(Vec<(u32, u16, Page, &'static str)>),
}

pub fn text(id: &'static str, page: Page, text: &'static str, end: &'static [u8]) -> Entry {
    Entry::Text(id, page, text, end)
}

impl Entry {
    fn item(&self, is_twin: bool) -> Item {
        let page = |page: Page| {
            if is_twin {
                Utf8
            } else {
                page
            }
        };
        match self {
            Self::Text(id, in_page, text, end) => {
                item(id, [&page(*in_page).bytes(text), *end].concat())
            }
            Self::Comments(list) => {
                let list = list.iter();
                let list = list.map(|(time, marker, in_page, text)| {
                    (*time, *marker, page(*in_page).bytes(text))
                });
                comments(&list.collect::<Vec<_>>())
            }
        }
    }
}

pub fn items(entries: &[Entry]) -> Vec<Item> {
    entries.iter().map(|entry| entry.item(false)).collect()
}

/// The same texts in UTF-8.
pub fn twin(entries: &[Entry]) -> Vec<Item> {
    entries.iter().map(|entry| entry.item(true)).collect()
}

/// The fields that these entries say, for an ID3v2 tag that says the same.
pub fn fields_of(kind: Kind, entries: &[Entry]) -> Vec<(&'static str, &'static str)> {
    let field = |entry: &Entry| match entry {
        Entry::Text(id, _, text, _) => Some((kind.field_of(id)?, *text)),
        Entry::Comments(_) => None,
    };
    entries.iter().filter_map(field).collect()
}

/// A `COMT` chunk: a count, and for each comment the time, the marker, the length and
/// the text, which a zero byte makes even.
pub fn comments(list: &[(u32, u16, Vec<u8>)]) -> Item {
    let mut out = (list.len() as u16).to_be_bytes().to_vec();
    for (time, marker, text) in list {
        out.extend(time.to_be_bytes());
        out.extend(marker.to_be_bytes());
        out.extend((text.len() as u16).to_be_bytes());
        out.extend(text);
        out.extend(vec![0; text.len() % 2]);
    }
    item("COMT", out)
}

/// The comments of a whole `COMT` chunk.
pub fn comments_in(mut bytes: &[u8]) -> Vec<(u32, u16, Vec<u8>)> {
    let short = |bytes: &[u8]| u16::from_be_bytes([bytes[0], bytes[1]]);
    let count = short(bytes);
    bytes = &bytes[2..];
    let mut list = Vec::new();
    for _ in 0..count {
        let time = u32::from_be_bytes(bytes[..4].try_into().unwrap());
        let len = short(&bytes[6..]) as usize;
        list.push((time, short(&bytes[4..]), bytes[8..8 + len].to_vec()));
        bytes = &bytes[8 + len + len % 2..];
    }
    assert!(bytes.is_empty(), "junk after the comments");
    list
}

/// One item in one line, with every byte.
pub fn listed(items: &[Item]) -> Vec<String> {
    let line = |item: &Item| format!("{} {}", item.id, item.value.escape_ascii());
    items.iter().map(line).collect()
}

/// The same without the order of items that differ in their id.
pub fn sorted(items: &[Item]) -> Vec<String> {
    let mut items = items.to_vec();
    items.sort_by(|a, b| a.id.cmp(&b.id));
    listed(&items)
}

/// What the items say: without the zero bytes that end a value too.
pub fn stated(items: &[Item]) -> Vec<String> {
    let mut items = items.to_vec();
    for item in items.iter_mut().filter(|item| item.id != "COMT") {
        while item.value.last() == Some(&0) {
            item.value.pop();
        }
    }
    sorted(&items)
}

/// The bytes of each item with old text, and what the other items say: a write can end a
/// UTF-8 text in another way, which has tests of its own.
pub fn fair(items: &[Item]) -> Vec<String> {
    let mut items = items.to_vec();
    for item in items.iter_mut() {
        if item.id != "COMT" && !item.is_old_text() {
            while item.value.last() == Some(&0) {
                item.value.pop();
            }
        }
    }
    sorted(&items)
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Wav,
    Aiff,
    Aifc,
}

use Kind::*;

/// The chunks that are the text of an AIFF.
pub const TEXT_IDS: [&str; 5] = ["NAME", "AUTH", "(c) ", "ANNO", "COMT"];

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Wav => "wav",
            Aiff => "aiff",
            Aifc => "aifc",
        }
    }

    /// The name of the block for the commands of the app.
    pub fn block(self) -> &'static str {
        if self == Wav {
            "riff"
        } else {
            "aiff"
        }
    }

    pub fn field_of(self, id: &str) -> Option<&'static str> {
        Some(match (self, id) {
            (Wav, "INAM") | (Aiff | Aifc, "NAME") => "title",
            (Wav, "IART") | (Aiff | Aifc, "AUTH") => "artist",
            (Wav, "ICMT") | (Aiff | Aifc, "ANNO" | "COMT") => "comment",
            (Wav, "IPRD") => "album",
            (Wav, "ICRD") => "year",
            (Wav, "IGNR") => "genre",
            (Wav, "ITRK") => "track",
            _ => return None,
        })
    }
}

/// Where the items stand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    BeforeAudio,
    /// After the audio and the ID3v2 tag.
    AfterAudio,
    /// The first half before the audio, the rest after it. In a WAV these are two lists.
    BothSides,
}

pub const PLACES: [Place; 3] = [Place::BeforeAudio, Place::AfterAudio, Place::BothSides];

/// 8-bit mono sound at 8000 Hz.
pub fn sound(len: usize) -> Vec<u8> {
    (0..len).map(|n| (n * 7 % 251) as u8).collect()
}

type Chunk = (String, Vec<u8>);

fn chunk(id: &str, body: impl AsRef<[u8]>) -> Chunk {
    (id.to_string(), body.as_ref().to_vec())
}

fn chunk_bytes(is_little: bool, (id, body): &Chunk) -> Vec<u8> {
    iff_chunk(id.as_bytes().try_into().unwrap(), body, is_little)
}

/// The chunks that state the items.
fn block(kind: Kind, items: &[Item]) -> Vec<Chunk> {
    let chunks = items.iter().map(|item| chunk(&item.id, &item.value));
    if kind != Wav {
        return chunks.collect();
    }
    let list: Vec<u8> = chunks.flat_map(|item| chunk_bytes(true, &item)).collect();
    vec![chunk("LIST", [b"INFO".to_vec(), list].concat())]
}

/// A file with these tags, and with chunks that no tag edit may change.
pub fn file(kind: Kind, place: Place, id3v2: Option<&[u8]>, items: &[Item]) -> Vec<u8> {
    file_with_sound(kind, place, id3v2, items, &sound(801))
}

pub fn file_with_sound(
    kind: Kind,
    place: Place,
    id3v2: Option<&[u8]>,
    items: &[Item],
    sound: &[u8],
) -> Vec<u8> {
    let half = items.len().div_ceil(2);
    let (before, after) = match place {
        Place::BeforeAudio => (block(kind, items), Vec::new()),
        Place::AfterAudio => (Vec::new(), block(kind, items)),
        Place::BothSides => (block(kind, &items[..half]), block(kind, &items[half..])),
    };
    let id = if kind == Wav { "id3 " } else { "ID3 " };
    let id3v2: Vec<Chunk> = id3v2.iter().map(|tag| chunk(id, tag)).collect();
    let (head, audio, tail) = if kind == Wav {
        let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
        // One cue point, and its label in a list of another kind, which is old text too.
        let cue = [[1, 0, 0, 0], [1, 0, 0, 0], [0; 4], *b"data", [0; 4], [0; 4]].concat();
        let cue = [cue, vec![0; 4]].concat();
        let label = [vec![1, 0, 0, 0], cp1251("Метка"), vec![0]].concat();
        let labels = [b"adtl".to_vec(), iff_chunk(b"labl", &label, true)].concat();
        (
            vec![chunk("fmt ", format), chunk("bext", [0x20; 602])],
            chunk("data", sound),
            vec![chunk("cue ", cue), chunk("LIST", labels)],
        )
    } else {
        let mut common = vec![0, 1];
        common.extend((sound.len() as u32).to_be_bytes());
        common.extend([0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
        let mut head = Vec::new();
        if kind == Aifc {
            // The kind of compression, and its name as a Pascal string.
            common.extend(b"NONE\x0Enot compressed\0");
            // The version of 1990, the only one there is.
            head.push(chunk("FVER", 0xA280_5140u32.to_be_bytes()));
        }
        head.push(chunk("COMM", common));
        // One marker with the name `A`.
        let marker = chunk("MARK", [0, 1, 0, 1, 0, 0, 0, 9, 1, b'A']);
        let application = chunk("APPL", [b"test".to_vec(), cp1251("Чужое")].concat());
        (
            head,
            chunk("SSND", [&[0; 8], sound].concat()),
            vec![marker, application],
        )
    };
    let odd = vec![chunk("xtra", b"odd")];
    let chunks = [head, before, vec![audio], tail, id3v2, after, odd].concat();
    let form: &[u8] = match kind {
        Wav => b"WAVE",
        Aiff => b"AIFF",
        Aifc => b"AIFC",
    };
    let body = chunks
        .iter()
        .flat_map(|part| chunk_bytes(kind == Wav, part));
    let body = [form.to_vec(), body.collect()].concat();
    let form = if kind == Wav { b"RIFF" } else { b"FORM" };
    iff_chunk(form, &body, kind == Wav)
}

/// The chunks in `bytes`, which must end with the last one.
fn cut(mut bytes: &[u8], is_little: bool) -> Vec<Chunk> {
    let mut list = Vec::new();
    while !bytes.is_empty() {
        assert!(bytes.len() >= 8, "junk after a chunk: {bytes:?}");
        let id: String = bytes[..4].iter().map(|byte| char::from(*byte)).collect();
        let size: [u8; 4] = bytes[4..8].try_into().unwrap();
        let size = match is_little {
            true => u32::from_le_bytes(size),
            false => u32::from_be_bytes(size),
        } as usize;
        let whole = 8 + size + size % 2;
        assert!(whole <= bytes.len(), "the chunk {id} is cut");
        assert!(
            bytes[8 + size..whole].iter().all(|pad| *pad == 0),
            "the pad byte of {id}"
        );
        list.push((id, bytes[8..8 + size].to_vec()));
        bytes = &bytes[whole..];
    }
    list
}

/// The chunks of a file. It fails for a file with a wrong size in it, or with junk.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    kind: Kind,
    chunks: Vec<Chunk>,
}

impl Parts {
    pub fn of(path: &Path) -> Self {
        Self::cut(&std::fs::read(path).unwrap())
    }

    pub fn cut(bytes: &[u8]) -> Self {
        let is_little = bytes.starts_with(b"RIFF");
        let whole = cut(bytes, is_little);
        assert_eq!(whole.len(), 1, "one form");
        let kind = match (&whole[0].0[..], &whole[0].1[..4]) {
            ("RIFF", b"WAVE") => Wav,
            ("FORM", b"AIFF") => Aiff,
            ("FORM", b"AIFC") => Aifc,
            other => panic!("a form {other:?}"),
        };
        let chunks = cut(&whole[0].1[4..], is_little);
        Self { kind, chunks }
    }

    fn is_text(&self, (id, body): &Chunk) -> bool {
        match self.kind {
            Wav => id == "LIST" && body.starts_with(b"INFO"),
            _ => TEXT_IDS.contains(&&id[..]),
        }
    }

    /// The INFO lists or the text chunks as they are in the file.
    pub fn text_chunks(&self) -> Vec<Item> {
        let chunks = self.chunks.iter().filter(|chunk| self.is_text(chunk));
        chunks.map(|(id, body)| item(id, body)).collect()
    }

    /// The items of all INFO lists, or the text chunks.
    pub fn items(&self) -> Vec<Item> {
        let chunks = self.text_chunks();
        if self.kind != Wav {
            return chunks;
        }
        let items = chunks.iter().flat_map(|list| cut(&list.value[4..], true));
        items.map(|(id, value)| item(&id, value)).collect()
    }

    pub fn id3v2(&self) -> Option<&Vec<u8>> {
        let mut tags = self.chunks.iter().filter(|(id, _)| is_id3v2(id));
        let tag = tags.next();
        assert!(tags.next().is_none(), "two ID3v2 tags");
        tag.map(|(_, body)| body)
    }

    /// The audio and every chunk that is no tag, in their order.
    pub fn others(&self) -> Vec<Item> {
        let others = self.chunks.iter();
        let others = others.filter(|chunk| !is_id3v2(&chunk.0) && !self.is_text(chunk));
        others.map(|(id, body)| item(id, body)).collect()
    }

    /// The ids of all chunks in their order.
    pub fn ids(&self) -> Vec<&str> {
        self.chunks.iter().map(|(id, _)| &id[..]).collect()
    }
}

fn is_id3v2(id: &str) -> bool {
    id.eq_ignore_ascii_case("ID3 ")
}

// ---------------------------------------------------------------------------
// The ID3v2 tag
// ---------------------------------------------------------------------------

/// Values that differ from those of every item in the tests.
pub const MAIN: [(&str, &str); 9] = [
    ("title", "Main title"),
    ("artist", "Main artist"),
    ("album", "Main album"),
    ("year", "2021"),
    ("track", "5"),
    ("genre", "Techno"),
    ("comment", "Main note"),
    ("albumartist", "Main album artist"),
    ("bpm", "128"),
];

/// Fields that no INFO list and no text chunk has.
pub const NONE_OF_BLOCK: [(&str, &str); 2] = [("albumartist", "Main album artist"), ("bpm", "128")];

/// An ID3v2.4 tag in UTF-16.
pub fn id3v2(fields: &[(&str, &str)]) -> Vec<u8> {
    let frame = |(field, value): &(&str, &str)| {
        let id: &[u8; 4] = match *field {
            "title" => b"TIT2",
            "artist" => b"TPE1",
            "album" => b"TALB",
            "year" => b"TDRC",
            "track" => b"TRCK",
            "genre" => b"TCON",
            "albumartist" => b"TPE2",
            "bpm" => b"TBPM",
            "comment" => {
                let body = [b"\x01eng".to_vec(), utf16(""), vec![0, 0], utf16(value)];
                return id3_frame(4, b"COMM", &body.concat());
            }
            other => {
                let name = other.strip_prefix("custom:");
                let name = name.unwrap_or_else(|| panic!("no frame for {other}"));
                return id3_frame(4, b"TXXX", &txxx_utf16(name, value));
            }
        };
        id3_frame(4, id, &text_utf16(value))
    };
    id3_tag(4, &fields.iter().map(frame).collect::<Vec<_>>())
}

/// What the ID3v2 tag beside the items says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Beside {
    /// There is no ID3v2 tag.
    Nothing,
    /// The same as the items, and [`NONE_OF_BLOCK`].
    TheSame,
    /// Only [`NONE_OF_BLOCK`].
    OtherFields,
    /// [`MAIN`].
    OtherValues,
}

impl Beside {
    pub fn tag(self, kind: Kind, entries: &[Entry]) -> Option<Vec<u8>> {
        Some(match self {
            Self::Nothing => return None,
            Self::TheSame => id3v2(&[fields_of(kind, entries), NONE_OF_BLOCK.to_vec()].concat()),
            Self::OtherFields => id3v2(&NONE_OF_BLOCK),
            Self::OtherValues => id3v2(&MAIN),
        })
    }
}

// ---------------------------------------------------------------------------
// Batches
// ---------------------------------------------------------------------------

pub type Edit<'a> = (&'a str, Option<&'a str>);

pub const BPM: Edit = ("bpm", Some("140"));

pub fn tags(path: &Path) -> TagMap {
    let read = TagEngine::read(path);
    let read = read.unwrap_or_else(|err| panic!("{} does not read: {err}", path.display()));
    read.tags
}

/// `tags` with these edits.
pub fn edited(tags: &TagMap, edits: &[Edit]) -> TagMap {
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

pub fn plan_for(app: &App, paths: &[PathBuf], edits: &[Edit]) -> PlanDto {
    let edit = |path: &PathBuf, (field, value): &Edit| TagEditDto {
        path: key(path),
        field: field.to_string(),
        value: value.map(str::to_string),
    };
    let edits: Vec<_> = paths
        .iter()
        .flat_map(|path| edits.iter().map(move |change| edit(path, change)))
        .collect();
    let plan = app.preview_tag_edits(&edits).unwrap();
    assert_eq!(plan.changes.len(), paths.len(), "{edits:?}: {plan:?}");
    plan
}

pub fn choose_code_page(app: &App, label: &str) {
    app.apply_settings(&SettingsDto {
        legacy_code_page: label.to_string(),
        ..SettingsDto::default()
    });
}

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// A library with one file. A thread has one at a time: the next one would wait for the
/// lock of the first one for ever, so it fails instead.
pub struct Case {
    pub library: Library,
    pub path: PathBuf,
    pub kind: Kind,
    pub before: Parts,
}

impl Case {
    #[track_caller]
    pub fn new(name: &str, code_page: &str, bytes: &[u8]) -> Self {
        assert!(!OPEN.replace(true), "drop the other case first");
        let library = Library::open_in_code_page(name, code_page);
        let before = Parts::cut(bytes);
        let kind = before.kind;
        let path = library.file(&format!("track.{}", kind.extension()), bytes);
        Self {
            library,
            path,
            kind,
            before,
        }
    }

    /// Put another file at the path of the case.
    pub fn set(&mut self, bytes: &[u8]) {
        self.before = Parts::cut(bytes);
        assert_eq!(self.before.kind, self.kind);
        put(&self.path, bytes);
    }

    pub fn now(&self) -> Parts {
        Parts::of(&self.path)
    }

    pub fn tags(&self) -> TagMap {
        tags(&self.path)
    }

    pub fn plan(&self, edits: &[Edit]) -> PlanDto {
        plan_for(&self.library.app, std::slice::from_ref(&self.path), edits)
    }

    /// Apply a batch with these edits. The other fields stay.
    #[track_caller]
    pub fn edit(&mut self, edits: &[Edit], context: &str) -> i64 {
        let before = self.tags();
        let id = self.apply(&self.plan(edits));
        assert_eq!(
            self.tags(),
            edited(&before, edits),
            "{context}: the fields after the edit"
        );
        id
    }

    pub fn apply(&mut self, plan: &PlanDto) -> i64 {
        self.library.apply(plan).id
    }

    #[track_caller]
    pub fn undo(&mut self, id: i64, context: &str) {
        let report = self.library.app.undo(id);
        report.unwrap_or_else(|err| panic!("{context}: the undo: {err}"));
    }

    #[track_caller]
    pub fn redo(&mut self, context: &str) -> i64 {
        let batch = self.library.app.redo_with(&mut |_| {});
        let batch = batch.unwrap_or_else(|err| panic!("{context}: the redo: {err}"));
        batch.expect("a batch to redo").id
    }

    /// The items now are these, with the same bytes. An edit may give them another order.
    #[track_caller]
    pub fn assert_items(&self, items: &[Item], context: &str) {
        assert_eq!(sorted(&self.now().items()), sorted(items), "{context}");
        self.assert_others(context);
    }

    /// The items now are these, see [`fair`].
    #[track_caller]
    pub fn assert_left(&self, items: &[Item], context: &str) {
        assert_eq!(fair(&self.now().items()), fair(items), "{context}");
        self.assert_others(context);
    }

    /// An undo, a redo, a second undo and one after a restart give the same bytes back.
    /// `id` is the batch that was applied last.
    #[track_caller]
    pub fn assert_back_and_forth(&mut self, mut id: i64, tags: &TagMap, context: &str) {
        let applied = (self.tags(), self.now().items());
        for step in [
            "the first undo",
            "the second undo",
            "the undo after a restart",
        ] {
            let context = format!("{context}: {step}");
            if step == "the undo after a restart" {
                self.library.restart();
            }
            self.undo(id, &context);
            self.assert_back(&context);
            assert_eq!(self.tags(), *tags, "{context}: the fields");
            if step != "the undo after a restart" {
                id = self.redo(&context);
                assert_eq!(self.tags(), applied.0, "{context}, redone: the fields");
                self.assert_left(&applied.1, &format!("{context}, redone"));
            }
        }
    }

    /// The audio and the chunks that are no tags are as they were.
    #[track_caller]
    pub fn assert_others(&self, context: &str) {
        assert_same_others(&self.now(), &self.before, context);
    }

    /// The INFO list or the text chunks have the same bytes as before, in their order.
    #[track_caller]
    pub fn assert_back(&self, context: &str) {
        assert_same_text(&self.now(), &self.before, context);
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        OPEN.set(false);
    }
}

#[track_caller]
pub fn assert_same_others(now: &Parts, before: &Parts, context: &str) {
    let ids = |items: &[Item]| -> Vec<String> { items.iter().map(|i| i.id.clone()).collect() };
    let (now, before) = (now.others(), before.others());
    assert_eq!(ids(&now), ids(&before), "{context}: the other chunks");
    for (now, before) in now.iter().zip(&before) {
        assert!(now == before, "{context}: another chunk {}", now.id);
    }
}

#[track_caller]
pub fn assert_same_text(now: &Parts, before: &Parts, context: &str) {
    assert_eq!(
        listed(&now.text_chunks()),
        listed(&before.text_chunks()),
        "{context}: the text"
    );
    assert_same_others(now, before, context);
}

/// `items` without those of `field`.
pub fn without(kind: Kind, items: &[Item], field: &str) -> Vec<Item> {
    let others = items
        .iter()
        .filter(|item| kind.field_of(&item.id) != Some(field));
    others.cloned().collect()
}

/// The items of `field` only.
pub fn only(kind: Kind, items: &[Item], field: &str) -> Vec<Item> {
    let of_field = items
        .iter()
        .filter(|item| kind.field_of(&item.id) == Some(field));
    of_field.cloned().collect()
}

/// What an edit has to leave of these entries. Each field is in one of them at most.
///
/// An item of a field that the edit changes gets the new value or goes. Beside an ID3v2
/// tag that says something else, a write replaces an item, but not old text as long as no
/// code page is chosen. All other items stay.
pub fn after_edit(
    kind: Kind,
    entries: &[Entry],
    beside: Beside,
    code_page: &str,
    edits: &[Edit],
) -> Vec<Item> {
    let mut left = Vec::new();
    for old in items(entries) {
        let field = kind.field_of(&old.id);
        // A new comment is an annotation, also when the old one was in a `COMT` chunk.
        let id = if old.id == "COMT" { "ANNO" } else { &old.id };
        if let Some((_, value)) = edits.iter().find(|(name, _)| Some(*name) == field) {
            left.extend(value.map(|value| item(id, value)));
            continue;
        }
        let other = MAIN.iter().find(|(name, _)| Some(*name) == field);
        let is_unsure = old.is_old_text() && code_page.is_empty();
        left.push(match other {
            Some((_, value)) if beside == Beside::OtherValues && !is_unsure => item(id, value),
            _ => old,
        });
    }
    left
}

/// FNV-1a, for one line of a list instead of a whole file.
pub fn hash(bytes: &[u8]) -> u64 {
    let step = |hash: u64, byte: &u8| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01B3);
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, step)
}

/// A text in windows-1251 with a zero byte at the end.
pub fn cp1251_item(id: &str, text: &str) -> Item {
    item(id, [cp1251(text), vec![0]].concat())
}
