//! #1021: a `WXXX` frame (user-defined link) inside a `CHAP` or a `CTOC` frame
//! lost its URL on a write when its description was UTF-16, or UTF-8 written as
//! ID3v2.3, and of two links under one description in one chapter only the last
//! stayed.
//!
//! The criteria of #1010 and #1019 apply to these links too: every file type
//! that carries ID3v2, both revisions in the file and as the setting,
//! unsynchronisation, every operation that rewrites the tag and keeps it, no new
//! copies, and the URL in ISO-8859-1. The rest of each chapter frame does not
//! change.
//!
//! The tag library keeps one `WXXX` per description, inside a chapter as well,
//! so nothing here reads a chapter through it. The fixtures are built from
//! bytes, and what a write leaves is walked from bytes by the rules of the
//! ID3v2.3 and ID3v2.4 standards and of the ID3v2 Chapter Frame Addendum. The
//! write revision and the code page are process-wide, so the tests take turns.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use tagrex_core::model::{
    set_legacy_code_page, set_write_id3v23, AudioFormat, CoverArt, CoverKind, Id3v2Revision,
    TagBlockKind, TagEngine, TagField,
};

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

/// A fixture on disk, removed when the test is done with it.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, container: Container, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tagrex-chapter-links-{}-{name}.{}",
            std::process::id(),
            container.extension()
        ));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl std::ops::Deref for TempFile {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

// Building fixtures.

#[derive(Debug, Clone, Copy, PartialEq)]
enum Container {
    Mp3,
    Aac,
    Aiff,
    Wav,
}

/// The file types that carry ID3v2, as #1010 lists them.
const CONTAINERS: [Container; 4] = [
    Container::Mp3,
    Container::Aac,
    Container::Aiff,
    Container::Wav,
];

impl Container {
    fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Aac => "aac",
            Self::Aiff => "aiff",
            Self::Wav => "wav",
        }
    }

    fn format(self) -> AudioFormat {
        match self {
            Self::Mp3 => AudioFormat::Mp3,
            Self::Aac => AudioFormat::Aac,
            Self::Aiff => AudioFormat::Aiff,
            Self::Wav => AudioFormat::Wav,
        }
    }

    /// This file type with `tag` as its ID3v2 tag.
    fn with_tag(self, tag: &[u8]) -> Vec<u8> {
        match self {
            Self::Mp3 => [tag, &mpeg_audio()].concat(),
            Self::Aac => [tag, &adts_audio()].concat(),
            Self::Aiff => {
                let mut comm = vec![0, 1];
                comm.extend_from_slice(&800u32.to_be_bytes());
                comm.extend_from_slice(&[0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
                let sound: Vec<u8> = (0..808u32)
                    .map(|i| if i < 8 { 0 } else { i as u8 })
                    .collect();
                let body = [
                    chunk(b"COMM", &comm, false),
                    chunk(b"SSND", &sound, false),
                    chunk(b"ID3 ", tag, false),
                ]
                .concat();
                chunk(b"FORM", &[b"AIFF", &body[..]].concat(), false)
            }
            Self::Wav => {
                let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0u8];
                let samples: Vec<u8> = (0..800u32).map(|i| i as u8).collect();
                let mut body = b"WAVE".to_vec();
                body.extend(chunk(b"fmt ", &format, true));
                body.extend(chunk(b"data", &samples, true));
                body.extend(chunk(b"id3 ", tag, true));
                chunk(b"RIFF", &body, true)
            }
        }
    }
}

fn chunk(id: &[u8; 4], body: &[u8], little: bool) -> Vec<u8> {
    let size = body.len() as u32;
    let mut out = id.to_vec();
    out.extend_from_slice(&if little {
        size.to_le_bytes()
    } else {
        size.to_be_bytes()
    });
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// Twenty silent MPEG-1 Layer III frames (128 kbps, 44.1 kHz).
fn mpeg_audio() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat(20)
}

/// Twenty 100-byte ADTS frames (MPEG-4 AAC LC, 44.1 kHz, stereo).
fn adts_audio() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xF1, 0x50, 0x80, 0x0C, 0x9F, 0xFC];
    frame.resize(100, 0x21);
    frame.repeat(20)
}

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

/// The unsynchronisation of the standards: a zero after each `0xFF` that a
/// decoder could take for the start of a sync, or that a zero follows.
fn unsynchronise(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, byte) in data.iter().enumerate() {
        out.push(*byte);
        let next = data.get(i + 1).copied();
        if *byte == 0xFF && next.is_none_or(|next| next == 0 || next >= 0xE0) {
            out.push(0);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Layout {
    Plain,
    /// The unsynchronisation flag set on the tag. In 2.3 the whole tag is
    /// unsynchronised; in 2.4 each frame is, flagged so, with a data length
    /// indicator. A chapter is one frame: its sub-frames go with its body.
    Unsynchronised,
}

#[derive(Debug, Clone, PartialEq)]
struct Frame {
    id: [u8; 4],
    body: Vec<u8>,
}

fn frame(id: &[u8; 4], body: impl AsRef<[u8]>) -> Frame {
    Frame {
        id: *id,
        body: body.as_ref().to_vec(),
    }
}

fn frame_bytes(version: u8, id: &[u8; 4], flags: [u8; 2], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&if version == 4 {
        syncsafe(body.len())
    } else {
        (body.len() as u32).to_be_bytes()
    });
    out.extend_from_slice(&flags);
    out.extend_from_slice(body);
    out
}

/// An ID3v2 tag of the given minor version holding `frames` and some padding.
fn tag(version: u8, layout: Layout, frames: &[Frame]) -> Vec<u8> {
    let mut content = Vec::new();
    for frame in frames {
        if version == 4 && layout == Layout::Unsynchronised {
            let mut body = syncsafe(frame.body.len()).to_vec();
            body.extend(unsynchronise(&frame.body));
            content.extend(frame_bytes(version, &frame.id, [0, 0x03], &body));
        } else {
            content.extend(frame_bytes(version, &frame.id, [0, 0], &frame.body));
        }
    }
    let mut flags = 0;
    if layout == Layout::Unsynchronised {
        flags = 0x80;
        if version == 3 {
            content = unsynchronise(&content);
        }
    }
    content.extend([0; 32]);
    let mut out = vec![b'I', b'D', b'3', version, 0, flags];
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend(content);
    out
}

/// A text in one of the four ID3v2 encodings. The two UTF-16 ones that need a
/// byte order mark get it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Text {
    Latin1,
    Utf16Le,
    Utf16Be,
    /// Encoding 2, ID3v2.4 only.
    Utf16NoBom,
    /// Encoding 3, ID3v2.4 only.
    Utf8,
}

/// The encodings each revision has, by its standard.
fn encodings(version: u8) -> &'static [Text] {
    if version == 3 {
        &[Text::Latin1, Text::Utf16Le, Text::Utf16Be]
    } else {
        &[
            Text::Latin1,
            Text::Utf16Le,
            Text::Utf16Be,
            Text::Utf16NoBom,
            Text::Utf8,
        ]
    }
}

impl Text {
    fn encoding(self) -> u8 {
        match self {
            Self::Latin1 => 0,
            Self::Utf16Le | Self::Utf16Be => 1,
            Self::Utf16NoBom => 2,
            Self::Utf8 => 3,
        }
    }

    fn terminated(self, text: &str) -> Vec<u8> {
        let wide = |bom: &[u8], bytes: fn(u16) -> [u8; 2]| {
            let mut out = bom.to_vec();
            out.extend(text.encode_utf16().flat_map(bytes));
            out.extend([0, 0]);
            out
        };
        match self {
            Self::Latin1 => text
                .chars()
                .map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 text"))
                .chain([0])
                .collect(),
            Self::Utf16Le => wide(&[0xFF, 0xFE], u16::to_le_bytes),
            Self::Utf16Be => wide(&[0xFE, 0xFF], u16::to_be_bytes),
            Self::Utf16NoBom => wide(&[], u16::to_be_bytes),
            Self::Utf8 => [text.as_bytes(), &[0]].concat(),
        }
    }

    /// A description that only this encoding, among the two of a link, makes
    /// out: Latin-1 with a `0xFF` before the terminator, which
    /// unsynchronisation stretches, and Cyrillic in the Unicode ones.
    fn own_description(self) -> &'static str {
        if self == Self::Latin1 {
            "Café ÿ"
        } else {
            "Магазин"
        }
    }
}

/// A `WXXX` body: the encoding, the description in it, the URL in Latin-1.
fn link(text: Text, description: &str, url: &str) -> Frame {
    let mut body = vec![text.encoding()];
    body.extend(text.terminated(description));
    body.extend_from_slice(url.as_bytes());
    frame(b"WXXX", body)
}

fn latin1_text(id: &[u8; 4], text: &str) -> Frame {
    frame(id, [&[0], text.as_bytes()].concat())
}

fn url(path: &str) -> String {
    format!("https://example.com/{path}")
}

/// A `CHAP` frame: the element id, the start and end time, the start and end
/// offset, then the sub-frames.
fn chap(version: u8, element: &str, times: [u32; 4], children: &[Frame]) -> Frame {
    let mut body = [element.as_bytes(), &[0]].concat();
    for value in times {
        body.extend_from_slice(&value.to_be_bytes());
    }
    for child in children {
        body.extend(frame_bytes(version, &child.id, [0, 0], &child.body));
    }
    frame(b"CHAP", body)
}

/// A `CTOC` frame: the element id, the flags, the entry count, the entries,
/// then the sub-frames.
fn ctoc(version: u8, element: &str, flags: u8, entries: &[&str], children: &[Frame]) -> Frame {
    let mut body = [element.as_bytes(), &[0, flags, entries.len() as u8]].concat();
    for entry in entries {
        body.extend_from_slice(entry.as_bytes());
        body.push(0);
    }
    for child in children {
        body.extend(frame_bytes(version, &child.id, [0, 0], &child.body));
    }
    frame(b"CTOC", body)
}

/// A small chapter picture, `0xFF` bytes included.
fn chapter_picture() -> Frame {
    frame(
        b"APIC",
        b"\0image/png\0\x00\0\x89PNG\r\n\x1a\nchapter \xFF\xFE\0\xFF",
    )
}

/// A tag with a table of contents and two chapters, each holding links in
/// `text` and other sub-frames, beside two links of the tag itself.
///
/// - The table of contents: two links under one description, one under a
///   description of its own.
/// - The first chapter: three links under one description, two under another,
///   two with an empty description, among a title, a picture and a private
///   frame.
/// - The second chapter: one description in `text` and in Latin-1, and a
///   link long enough that a 2.4 sub-frame states its size in two bytes.
fn tag_frames(version: u8, text: Text, own: &str) -> Vec<Frame> {
    let toc = ctoc(
        version,
        "toc",
        0x03,
        &["ch1", "ch2"],
        &[
            latin1_text(b"TIT2", "Contents"),
            link(text, "Shop", &url("toc/shop/1")),
            link(text, own, &url("toc/own/1")),
            link(text, "Shop", &url("toc/shop/2")),
        ],
    );
    let first = chap(
        version,
        "ch1",
        [0, 60_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
        &[
            latin1_text(b"TIT2", "Chapter one"),
            link(text, "Shop", &url("ch1/shop/1")),
            chapter_picture(),
            link(text, own, &url("ch1/own/1")),
            link(text, "Shop", &url("ch1/shop/2")),
            link(text, "", &url("ch1/empty/1")),
            link(text, "Shop", &url("ch1/shop/3")),
            link(text, own, &url("ch1/own/2")),
            link(text, "", &url("ch1/empty/2")),
            frame(b"PRIV", b"owner\0\x01\x02\xFF\0"),
        ],
    );
    let long = format!("{}{}", url("ch2/long/"), "a".repeat(300));
    let second = chap(
        version,
        "ch2",
        [60_000, 120_000, 1_000, 2_000],
        &[
            latin1_text(b"TIT2", "Chapter two"),
            link(text, "Shop", &url("ch2/shop/1")),
            link(Text::Latin1, "Shop", &url("ch2/shop/2")),
            link(text, own, &long),
            latin1_text(b"TIT3", "Second part"),
        ],
    );
    vec![
        latin1_text(b"TIT2", "Old"),
        link(Text::Latin1, "Shop", &url("top/shop/1")),
        toc,
        latin1_text(b"TPE1", "Artist"),
        first,
        second,
        link(Text::Latin1, "Shop", &url("top/shop/2")),
    ]
}

// Reading what a write left.

/// The chunks of an AIFF or a WAV.
fn chunks(file: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let little = file.starts_with(b"RIFF");
    let mut out = Vec::new();
    let mut pos = 12;
    while pos + 8 <= file.len() {
        let size: [u8; 4] = file[pos + 4..pos + 8].try_into().unwrap();
        let size = if little {
            u32::from_le_bytes(size)
        } else {
            u32::from_be_bytes(size)
        } as usize;
        out.push((
            file[pos..pos + 4].try_into().unwrap(),
            file[pos + 8..pos + 8 + size].to_vec(),
        ));
        pos += 8 + size + size % 2;
    }
    out
}

fn is_chunked(file: &[u8]) -> bool {
    file.starts_with(b"FORM") || file.starts_with(b"RIFF")
}

/// The ID3v2 tag of `file`, `None` when it has none.
fn id3v2_of(file: &[u8]) -> Option<Vec<u8>> {
    if !is_chunked(file) {
        return file.starts_with(b"ID3").then(|| file.to_vec());
    }
    let mut tags: Vec<Vec<u8>> = chunks(file)
        .into_iter()
        .filter(|(id, _)| id.eq_ignore_ascii_case(b"ID3 "))
        .map(|(_, body)| body)
        .collect();
    assert!(tags.len() <= 1, "{} ID3v2 chunks", tags.len());
    tags.pop()
}

fn from_syncsafe(bytes: &[u8]) -> usize {
    bytes.iter().fold(0, |size, byte| {
        assert!(*byte < 0x80, "not a syncsafe size: {bytes:02X?}");
        size << 7 | usize::from(*byte)
    })
}

fn resynchronise(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut after_ff = false;
    for byte in data {
        if !(after_ff && *byte == 0) {
            out.push(*byte);
        }
        after_ff = *byte == 0xFF;
    }
    out
}

/// A frame's own body, by what its flags and the flags of the tag say was done
/// to it. A sub-frame takes no flag from the tag: its chapter's body is
/// already undone.
fn frame_body(version: u8, tag_flags: u8, format: u8, stored: &[u8]) -> Vec<u8> {
    let (packed, grouped) = if version == 3 {
        (0xC0, 0x20)
    } else {
        (0x0C, 0x40)
    };
    assert_eq!(
        format & packed,
        0,
        "a frame flagged compressed or encrypted"
    );
    let mut body = stored;
    if format & grouped != 0 {
        body = &body[1..];
    }
    if version == 3 {
        return body.to_vec();
    }
    let mut length = None;
    if format & 0x01 != 0 {
        length = Some(from_syncsafe(&body[..4]));
        body = &body[4..];
    }
    let body = if format & 0x02 != 0 || tag_flags & 0x80 != 0 {
        resynchronise(body)
    } else {
        body.to_vec()
    };
    if let Some(length) = length {
        assert_eq!(length, body.len(), "a data length indicator is off");
    }
    body
}

/// The frames in `content`, each with its own body. `tag_flags` are those of
/// the tag for its frames, zero for the sub-frames of a chapter. Whatever is
/// not a frame has to be zero padding, which only a tag has.
fn frames_in(version: u8, tag_flags: u8, content: &[u8], what: &str) -> Vec<Frame> {
    let mut frames = Vec::new();
    let mut pos = 0;
    while pos < content.len() && content[pos] != 0 {
        assert!(
            pos + 10 <= content.len(),
            "{what}: a frame header is cut off"
        );
        let id: [u8; 4] = content[pos..pos + 4].try_into().unwrap();
        assert!(
            id.iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
            "{what}: no frame id at {pos}: {id:02X?}"
        );
        let size = &content[pos + 4..pos + 8];
        let size = if version == 4 {
            from_syncsafe(size)
        } else {
            u32::from_be_bytes(size.try_into().unwrap()) as usize
        };
        let stored = content
            .get(pos + 10..pos + 10 + size)
            .unwrap_or_else(|| panic!("{what}: frame {id:?} runs past its end"));
        frames.push(Frame {
            id,
            body: frame_body(version, tag_flags, content[pos + 9], stored),
        });
        pos += 10 + size;
    }
    assert!(
        content[pos.min(content.len())..].iter().all(|b| *b == 0),
        "{what}: something that is not a frame after the last frame"
    );
    frames
}

/// The revision and the frames of `file`'s ID3v2 tag in file order.
fn tag_at(path: &Path) -> Option<(u8, Vec<Frame>)> {
    let tag = id3v2_of(&std::fs::read(path).unwrap())?;
    let (version, flags) = (tag[3], tag[5]);
    assert!(version == 3 || version == 4, "ID3v2.{version}");
    let mut content = tag[10..10 + from_syncsafe(&tag[6..10])].to_vec();
    if version == 3 && flags & 0x80 != 0 {
        content = resynchronise(&content);
    }
    if flags & 0x40 != 0 {
        let skip = if version == 3 {
            4 + u32::from_be_bytes(content[..4].try_into().unwrap()) as usize
        } else {
            from_syncsafe(&content[..4])
        };
        content.drain(..skip);
    }
    Some((version, frames_in(version, flags, &content, "the tag")))
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

/// A text in `encoding` up to its terminator, and what follows the terminator.
fn split_text(encoding: u8, text: &[u8]) -> (String, &[u8]) {
    let wide = encoding == 1 || encoding == 2;
    let end = if wide {
        text.as_chunks::<2>()
            .0
            .iter()
            .position(|unit| *unit == [0, 0])
            .map(|units| units * 2)
    } else {
        text.iter().position(|byte| *byte == 0)
    };
    let (body, rest) = match end {
        Some(end) => (&text[..end], &text[end + if wide { 2 } else { 1 }..]),
        None => (text, &[][..]),
    };
    let decoded = match encoding {
        0 => latin1(body),
        3 => String::from_utf8(body.to_vec()).expect("UTF-8"),
        1 | 2 => {
            let (little, units) = match body {
                [0xFF, 0xFE, units @ ..] if encoding == 1 => (true, units),
                [0xFE, 0xFF, units @ ..] if encoding == 1 => (false, units),
                [] => (false, body),
                _ if encoding == 2 => (false, body),
                _ => panic!("UTF-16 with no byte order mark: {body:02X?}"),
            };
            let units: Vec<u16> = units
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| {
                    if little {
                        u16::from_le_bytes(*unit)
                    } else {
                        u16::from_be_bytes(*unit)
                    }
                })
                .collect();
            String::from_utf16(&units).expect("UTF-16")
        }
        other => panic!("text encoding {other}"),
    };
    (decoded, rest)
}

/// The description and the URL of a `WXXX` body. The URL is ISO-8859-1 by
/// the standard, whatever the description is in, and ends at a terminator if
/// it has one.
fn parse_link(body: &[u8]) -> (String, String) {
    let (description, rest) = split_text(body[0], &body[1..]);
    let url = rest.split(|byte| *byte == 0).next().unwrap();
    (description, latin1(url))
}

/// The URLs under each description, in order. Only that order is promised.
type Links = BTreeMap<String, Vec<String>>;

fn links_in(frames: &[Frame]) -> Links {
    let mut links = Links::new();
    for frame in frames.iter().filter(|frame| &frame.id == b"WXXX") {
        let (description, url) = parse_link(&frame.body);
        links.entry(description).or_default().push(url);
    }
    links
}

/// What a sub-frame that is not a link says: a text frame by its text, which
/// a change of the revision may put in another encoding, any other by its
/// bytes.
#[derive(Debug, Clone, PartialEq)]
enum Content {
    Text(String),
    Bytes(Vec<u8>),
}

fn content_of(frame: &Frame) -> Content {
    if frame.id[0] == b'T' && &frame.id != b"TXXX" {
        let (text, _) = split_text(frame.body[0], &frame.body[1..]);
        Content::Text(text)
    } else {
        Content::Bytes(frame.body.clone())
    }
}

/// What a chapter frame or a table of contents holds before its sub-frames.
#[derive(Debug, Clone, PartialEq)]
enum Head {
    Chapter { times: [u32; 2], offsets: [u32; 2] },
    Contents { flags: u8, entries: Vec<String> },
}

/// A chapter frame or a table of contents: its head, its links, and its other
/// sub-frames in order.
#[derive(Debug, Clone, PartialEq)]
struct Element {
    head: Head,
    links: Links,
    others: Vec<([u8; 4], Content)>,
}

/// Each `CHAP` and `CTOC` by its frame id and element id.
type Elements = BTreeMap<String, Element>;

fn element_of(version: u8, frame: &Frame) -> (String, Element) {
    let body = &frame.body;
    let end = body
        .iter()
        .position(|byte| *byte == 0)
        .expect("an unterminated element id");
    let element = latin1(&body[..end]);
    let mut pos = end + 1;
    let head = if &frame.id == b"CHAP" {
        let at =
            |i: usize| u32::from_be_bytes(body[pos + 4 * i..pos + 4 * i + 4].try_into().unwrap());
        let head = Head::Chapter {
            times: [at(0), at(1)],
            offsets: [at(2), at(3)],
        };
        pos += 16;
        head
    } else {
        let (flags, count) = (body[pos], body[pos + 1]);
        pos += 2;
        let mut entries = Vec::new();
        for _ in 0..count {
            let end = body[pos..].iter().position(|byte| *byte == 0).unwrap();
            entries.push(latin1(&body[pos..pos + end]));
            pos += end + 1;
        }
        Head::Contents { flags, entries }
    };
    let what = format!("{} {element}", latin1(&frame.id));
    let children = frames_in(version, 0, &body[pos..], &what);
    let others = children
        .iter()
        .filter(|child| &child.id != b"WXXX")
        .map(|child| (child.id, content_of(child)))
        .collect();
    let element_value = Element {
        head,
        links: links_in(&children),
        others,
    };
    (what, element_value)
}

fn elements_in(version: u8, frames: &[Frame]) -> Elements {
    let mut elements = Elements::new();
    for frame in frames {
        if &frame.id == b"CHAP" || &frame.id == b"CTOC" {
            let (key, element) = element_of(version, frame);
            assert!(
                elements.insert(key.clone(), element).is_none(),
                "two of {key}"
            );
        }
    }
    elements
}

/// What a write has to keep of a fixture: its chapters and the links of the
/// tag itself.
#[derive(Debug, Clone, PartialEq)]
struct Kept {
    elements: Elements,
    links: Links,
}

fn kept_in(version: u8, frames: &[Frame]) -> Kept {
    Kept {
        elements: elements_in(version, frames),
        links: links_in(frames),
    }
}

fn kept_at(path: &Path) -> Kept {
    let (version, frames) = tag_at(path).expect("an ID3v2 tag");
    kept_in(version, &frames)
}

/// Criteria 1 and 3, and in a 2.3 tag the two encodings 2.3 has.
fn check(path: &Path, expected: &Kept, label: &str) {
    let kept = kept_at(path);
    for (key, element) in &expected.elements {
        let Some(left) = kept.elements.get(key) else {
            panic!("{label}: {key} is gone");
        };
        assert_eq!(left.links, element.links, "{label}: the links of {key}");
        assert_eq!(left.head, element.head, "{label}: the head of {key}");
        assert_eq!(left.others, element.others, "{label}: the rest of {key}");
    }
    assert_eq!(kept.elements, expected.elements, "{label}: the chapters");
    assert_eq!(kept.links, expected.links, "{label}: the links of the tag");
    let (version, frames) = tag_at(path).unwrap();
    if version == 3 {
        for frame in frames
            .iter()
            .filter(|f| &f.id == b"CHAP" || &f.id == b"CTOC")
        {
            let (key, _) = element_of(version, frame);
            for child in chapter_children(version, frame) {
                if &child.id == b"WXXX" {
                    assert!(
                        child.body[0] <= 1,
                        "{label}: {key} holds a link in encoding {} in a 2.3 tag",
                        child.body[0]
                    );
                }
            }
        }
    }
}

/// The sub-frames of a `CHAP` or a `CTOC`.
fn chapter_children(version: u8, frame: &Frame) -> Vec<Frame> {
    let body = &frame.body;
    let mut pos = body.iter().position(|b| *b == 0).unwrap() + 1;
    if &frame.id == b"CHAP" {
        pos += 16;
    } else {
        let count = body[pos + 1];
        pos += 2;
        for _ in 0..count {
            pos += body[pos..].iter().position(|b| *b == 0).unwrap() + 1;
        }
    }
    frames_in(version, 0, &body[pos..], "a chapter")
}

/// Everything but the tag: the audio frames of an MP3 or an AAC, every chunk
/// but the ID3v2 one of an AIFF or a WAV.
fn audio_at(path: &Path) -> Vec<u8> {
    let file = std::fs::read(path).unwrap();
    if is_chunked(&file) {
        return chunks(&file)
            .into_iter()
            .filter(|(id, _)| !id.eq_ignore_ascii_case(b"ID3 "))
            .flat_map(|(id, body)| [id.to_vec(), body].concat())
            .collect();
    }
    if !file.starts_with(b"ID3") {
        return file;
    }
    let footer = if file[5] & 0x10 != 0 { 10 } else { 0 };
    file[10 + from_syncsafe(&file[6..10]) + footer..].to_vec()
}

// Operations.

fn set_title(path: &Path, title: &str) {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(TagField::Title, title.to_string());
    TagEngine::write(&file).unwrap();
}

fn title(path: &Path) -> Option<String> {
    TagEngine::read(path)
        .unwrap()
        .tags
        .get(&TagField::Title)
        .cloned()
}

fn cover(data: &[u8]) -> CoverArt {
    CoverArt {
        mime: "image/png".to_string(),
        data: [b"\x89PNG\r\n\x1a\n", data].concat(),
        kind: CoverKind::Front,
        description: String::new(),
    }
}

type Operation = (&'static str, fn(&Path));

/// Each operation that rewrites the ID3v2 tag and keeps it (#1010, criterion 3).
const OPERATIONS: [Operation; 6] = [
    ("an edit", |path| set_title(path, "New")),
    ("a new cover", |path| {
        TagEngine::write_covers(path, &[cover(b"art \xFF\x00")]).unwrap()
    }),
    ("no covers", |path| {
        TagEngine::write_covers(path, &[]).unwrap()
    }),
    ("a change to 2.3", |path| {
        TagEngine::set_id3v2_revision(path, Id3v2Revision::V3).unwrap();
    }),
    ("a change to 2.4", |path| {
        TagEngine::set_id3v2_revision(path, Id3v2Revision::V4).unwrap();
    }),
    ("the conversion to Unicode", |path| {
        assert!(TagEngine::id3v2_text_to_unicode(path).unwrap());
    }),
];

/// "Кино" in cp1251 under a Latin-1 label, which the conversion to Unicode
/// rewrites.
const KINO: [u8; 5] = [0, 0xCA, 0xE8, 0xED, 0xEE];

/// [`tag_frames`] with a title in the code page, for the conversion to have
/// something to do. With a code page set, a Latin-1 description outside ASCII
/// is a question the issue does not settle, so the Latin-1 links here are
/// described in ASCII.
fn frames_for_every_operation(version: u8, text: Text) -> Vec<Frame> {
    let own = if text == Text::Latin1 {
        "Label"
    } else {
        text.own_description()
    };
    let mut frames = tag_frames(version, text, own);
    frames[0] = frame(b"TIT2", KINO);
    frames
}

// Criteria 1 and 2: an edit, in each file type.

/// Both revisions in the file and as the setting, with and without
/// unsynchronisation, each encoding of the description, over three saves.
fn an_edit_keeps_every_chapter_link_in(container: Container) {
    let _preferences = Preferences::take();
    for version in [3, 4] {
        for layout in [Layout::Plain, Layout::Unsynchronised] {
            for write_v23 in [false, true] {
                for text in encodings(version) {
                    let label = format!(
                        "{container:?}, 2.{version}, {layout:?}, writing 2.3: {write_v23}, \
                         {text:?}"
                    );
                    set_write_id3v23(false);
                    let frames = tag_frames(version, *text, text.own_description());
                    let path = TempFile::new(
                        "edit",
                        container,
                        &container.with_tag(&tag(version, layout, &frames)),
                    );
                    assert_eq!(
                        TagEngine::read(&path).unwrap().format,
                        container.format(),
                        "{label}: the fixture is off"
                    );
                    let expected = kept_in(version, &frames);
                    check(&path, &expected, &format!("{label}: the fixture"));
                    let audio = audio_at(&path);

                    set_write_id3v23(write_v23);
                    for round in 1..=3 {
                        let new_title = format!("Title {round}");
                        set_title(&path, &new_title);
                        check(&path, &expected, &format!("{label}: save {round}"));
                        assert_eq!(title(&path), Some(new_title), "{label}");
                        assert!(audio_at(&path) == audio, "{label}: the audio changed");
                    }
                }
            }
        }
    }
}

#[test]
fn an_edit_keeps_every_chapter_link_of_an_mp3() {
    an_edit_keeps_every_chapter_link_in(Container::Mp3);
}

#[test]
fn an_edit_keeps_every_chapter_link_of_an_aac() {
    an_edit_keeps_every_chapter_link_in(Container::Aac);
}

#[test]
fn an_edit_keeps_every_chapter_link_of_an_aiff() {
    an_edit_keeps_every_chapter_link_in(Container::Aiff);
}

#[test]
fn an_edit_keeps_every_chapter_link_of_a_wav() {
    an_edit_keeps_every_chapter_link_in(Container::Wav);
}

/// The two cases the issue names, one by one, in the smallest tag that shows
/// each: a link described in UTF-16 keeps its URL, and so does one described
/// in UTF-8 that goes into a 2.3 tag.
#[test]
fn a_chapter_link_described_in_unicode_keeps_its_url() {
    let _preferences = Preferences::take();
    for (version, text, write_v23) in [
        (3, Text::Utf16Le, true),
        (3, Text::Utf16Be, true),
        (4, Text::Utf16Le, false),
        (4, Text::Utf16Be, false),
        (4, Text::Utf16NoBom, false),
        (4, Text::Utf8, true),
        (4, Text::Utf8, false),
    ] {
        for kind in ["CHAP", "CTOC"] {
            let label = format!("{kind} in 2.{version}, {text:?}, writing 2.3: {write_v23}");
            let children = [link(text, "Магазин", &url("1"))];
            let element = if kind == "CHAP" {
                chap(
                    version,
                    "ch1",
                    [0, 1_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
                    &children,
                )
            } else {
                ctoc(version, "toc", 0x03, &[], &children)
            };
            let frames = [latin1_text(b"TIT2", "Old"), element];
            let path = TempFile::new(
                "unicode-url",
                Container::Mp3,
                &Container::Mp3.with_tag(&tag(version, Layout::Plain, &frames)),
            );
            set_write_id3v23(write_v23);
            set_title(&path, "New");
            let kept = kept_at(&path);
            let links: Vec<&Links> = kept.elements.values().map(|e| &e.links).collect();
            assert_eq!(
                links,
                [&Links::from([("Магазин".to_string(), vec![url("1")])])],
                "{label}"
            );
        }
    }
}

/// The other case the issue names, alone: two links under one description in
/// one chapter, and in one table of contents.
#[test]
fn two_chapter_links_under_one_description_both_stay() {
    let _preferences = Preferences::take();
    for version in [3, 4] {
        for kind in ["CHAP", "CTOC"] {
            let label = format!("{kind} in 2.{version}");
            let children = [
                link(Text::Latin1, "Shop", &url("1")),
                link(Text::Latin1, "Shop", &url("2")),
            ];
            let element = if kind == "CHAP" {
                chap(
                    version,
                    "ch1",
                    [0, 1_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
                    &children,
                )
            } else {
                ctoc(version, "toc", 0x03, &[], &children)
            };
            let frames = [latin1_text(b"TIT2", "Old"), element];
            let path = TempFile::new(
                "two-links",
                Container::Mp3,
                &Container::Mp3.with_tag(&tag(version, Layout::Plain, &frames)),
            );
            set_write_id3v23(version == 3);
            set_title(&path, "New");
            let kept = kept_at(&path);
            let links: Vec<&Links> = kept.elements.values().map(|e| &e.links).collect();
            assert_eq!(
                links,
                [&Links::from([(
                    "Shop".to_string(),
                    vec![url("1"), url("2")]
                )])],
                "{label}"
            );
        }
    }
}

// Criterion 2: the other operations of #1010.

/// Each operation that rewrites the tag and keeps it, on each file type, from
/// each revision and each setting, and twice over: a second run adds no copy.
#[test]
fn every_operation_keeps_every_chapter_link() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        for (version, layout) in [
            (3, Layout::Plain),
            (3, Layout::Unsynchronised),
            (4, Layout::Plain),
            (4, Layout::Unsynchronised),
        ] {
            for write_v23 in [false, true] {
                for text in encodings(version) {
                    for (name, operation) in OPERATIONS {
                        let label = format!(
                            "{container:?}, 2.{version}, {layout:?}, writing 2.3: \
                             {write_v23}, {text:?}, {name}"
                        );
                        set_write_id3v23(false);
                        set_legacy_code_page("windows-1251");
                        let frames = frames_for_every_operation(version, *text);
                        let path = TempFile::new(
                            "operation",
                            container,
                            &container.with_tag(&tag(version, layout, &frames)),
                        );
                        let expected = kept_in(version, &frames);
                        let audio = audio_at(&path);
                        set_write_id3v23(write_v23);
                        operation(&path);
                        check(&path, &expected, &label);
                        assert!(audio_at(&path) == audio, "{label}: the audio changed");
                        if name != "the conversion to Unicode" {
                            operation(&path);
                            check(&path, &expected, &format!("{label}, again"));
                        }
                    }
                }
            }
        }
    }
}

/// #1019 criterion 3 and #1010 criterion 4: a change of the revision there and
/// back, and back again, keeps each link and its URL, and in 2.3 the links use
/// an encoding 2.3 has.
#[test]
fn revision_changes_there_and_back_keep_every_chapter_link() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        for version in [3, 4] {
            for text in encodings(version) {
                let label = format!("{container:?}, 2.{version}, {text:?}");
                let frames = tag_frames(version, *text, text.own_description());
                let path = TempFile::new(
                    "revision",
                    container,
                    &container.with_tag(&tag(version, Layout::Plain, &frames)),
                );
                let expected = kept_in(version, &frames);
                for revision in [
                    Id3v2Revision::V3,
                    Id3v2Revision::V4,
                    Id3v2Revision::V3,
                    Id3v2Revision::V4,
                ] {
                    TagEngine::set_id3v2_revision(&path, revision).unwrap();
                    assert_eq!(
                        TagEngine::id3v2_revision(&path).unwrap(),
                        Some(revision),
                        "{label}"
                    );
                    check(&path, &expected, &format!("{label}, {revision:?}"));
                }
            }
        }
    }
}

/// #1010 criterion 4 over operations of every kind one after another.
#[test]
fn chapter_links_do_not_multiply_over_operations_of_every_kind() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        set_write_id3v23(false);
        set_legacy_code_page("windows-1251");
        let frames = frames_for_every_operation(3, Text::Utf16Le);
        let path = TempFile::new(
            "every-operation",
            container,
            &container.with_tag(&tag(3, Layout::Plain, &frames)),
        );
        let expected = kept_in(3, &frames);
        for round in 0..3 {
            set_write_id3v23(round % 2 == 0);
            for (name, operation) in OPERATIONS {
                if name == "the conversion to Unicode" && round > 0 {
                    // Nothing is left to convert after the first round.
                    continue;
                }
                operation(&path);
                check(
                    &path,
                    &expected,
                    &format!("{container:?}, round {round}, {name}"),
                );
            }
            set_title(&path, &format!("Title {round}"));
            check(
                &path,
                &expected,
                &format!("{container:?}, round {round}, an edit"),
            );
        }
    }
}

/// #698: with a code page chosen, an ordinary save leaves the chapter links as
/// they are, a Latin-1 description outside ASCII included.
#[test]
fn an_edit_with_a_code_page_leaves_chapter_links_as_they_are() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    for container in CONTAINERS {
        for version in [3, 4] {
            for text in [Text::Latin1, Text::Utf16Le] {
                let frames = tag_frames(version, text, text.own_description());
                let path = TempFile::new(
                    "code-page",
                    container,
                    &container.with_tag(&tag(version, Layout::Plain, &frames)),
                );
                let expected = kept_in(version, &frames);
                set_write_id3v23(version == 3);
                set_title(&path, "New");
                set_title(&path, "Newer");
                check(
                    &path,
                    &expected,
                    &format!("{container:?}, 2.{version}, {text:?}"),
                );
            }
        }
    }
}

// Criterion 3: the rest of the chapter frames.

/// Each chapter frame and table of contents is still there under its element
/// id, with its times, offsets, flags and entries, and with its title,
/// subtitle, picture and private frame in the same order. Nothing is added.
#[test]
fn the_rest_of_each_chapter_frame_does_not_change() {
    let _preferences = Preferences::take();
    let cases = [
        (3, Layout::Plain),
        (3, Layout::Unsynchronised),
        (4, Layout::Plain),
        (4, Layout::Unsynchronised),
    ];
    for container in CONTAINERS {
        for (version, layout) in cases {
            for (text, write_v23) in encodings(version)
                .iter()
                .flat_map(|text| [(*text, false), (*text, true)])
            {
                for (name, operation) in OPERATIONS {
                    let label = format!(
                        "{container:?}, 2.{version}, {layout:?}, {text:?}, \
                         writing 2.3: {write_v23}, {name}"
                    );
                    set_write_id3v23(false);
                    set_legacy_code_page("windows-1251");
                    let frames = frames_for_every_operation(version, text);
                    let path = TempFile::new(
                        "rest",
                        container,
                        &container.with_tag(&tag(version, layout, &frames)),
                    );
                    let expected = kept_in(version, &frames).elements;
                    set_write_id3v23(write_v23);
                    operation(&path);
                    let left = kept_at(&path).elements;
                    assert_eq!(
                        left.keys().collect::<Vec<_>>(),
                        ["CHAP ch1", "CHAP ch2", "CTOC toc"],
                        "{label}"
                    );
                    for (key, element) in &expected {
                        let after = &left[key];
                        assert_eq!(after.head, element.head, "{label}: {key}");
                        assert_eq!(after.others, element.others, "{label}: {key}");
                        assert!(
                            after.links.keys().eq(element.links.keys()),
                            "{label}: the link descriptions of {key}: {:?}",
                            after.links
                        );
                    }
                    // The fixture's own facts, so that a reader that sees
                    // nothing cannot pass.
                    assert_eq!(
                        left["CHAP ch2"].head,
                        Head::Chapter {
                            times: [60_000, 120_000],
                            offsets: [1_000, 2_000],
                        },
                        "{label}"
                    );
                    assert_eq!(
                        left["CTOC toc"].head,
                        Head::Contents {
                            flags: 0x03,
                            entries: vec!["ch1".to_string(), "ch2".to_string()],
                        },
                        "{label}"
                    );
                    assert_eq!(
                        left["CHAP ch1"]
                            .others
                            .iter()
                            .map(|(id, _)| latin1(id))
                            .collect::<Vec<_>>(),
                        ["TIT2", "APIC", "PRIV"],
                        "{label}"
                    );
                }
            }
        }
    }
}

/// What already worked, and has to go on working: chapters with one Latin-1
/// link per description keep them, and the rest, through every operation.
#[test]
fn chapters_with_a_link_per_description_stay() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        for version in [3, 4] {
            let label = format!("{container:?}, 2.{version}");
            set_legacy_code_page("windows-1251");
            let first = chap(
                version,
                "ch1",
                [0, 1_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
                &[
                    latin1_text(b"TIT2", "Chapter one"),
                    link(Text::Latin1, "Shop", &url("ch1/shop")),
                    link(Text::Latin1, "", &url("ch1/empty")),
                ],
            );
            let second = chap(
                version,
                "ch2",
                [1_000, 2_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
                &[latin1_text(b"TIT2", "Chapter two")],
            );
            let frames = [frame(b"TIT2", KINO), first, second];
            let path = TempFile::new(
                "single",
                container,
                &container.with_tag(&tag(version, Layout::Plain, &frames)),
            );
            let expected = kept_in(version, &frames);
            set_write_id3v23(version == 3);
            for (name, operation) in OPERATIONS {
                operation(&path);
                check(&path, &expected, &format!("{label}, {name}"));
            }
        }
    }
}

// #1010 criterion 6: a removed tag.

/// The chapter links go with the tag, and the next writes, which make a new
/// tag, bring none of them back.
#[test]
fn chapter_links_removed_with_their_tag_do_not_come_back() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        let frames = tag_frames(4, Text::Utf16Le, "Магазин");
        let path = TempFile::new(
            "remove",
            container,
            &container.with_tag(&tag(4, Layout::Plain, &frames)),
        );
        let audio = audio_at(&path);
        // A write before the removal, so that anything kept from it would show.
        set_title(&path, "Before");
        TagEngine::remove_block(&path, TagBlockKind::Id3v2).unwrap();
        let gone = std::fs::read(&*path).unwrap();
        assert_eq!(id3v2_of(&gone), None, "{container:?}");
        assert!(
            !gone
                .windows(19)
                .any(|window| window == b"https://example.com"),
            "{container:?}: a link is left in the file"
        );

        set_title(&path, "After");
        assert_eq!(
            kept_at(&path),
            Kept {
                elements: Elements::new(),
                links: Links::new(),
            },
            "{container:?}, an edit"
        );
        TagEngine::write_covers(&path, &[cover(b"new")]).unwrap();
        assert_eq!(
            kept_at(&path),
            Kept {
                elements: Elements::new(),
                links: Links::new(),
            },
            "{container:?}, a cover"
        );
        assert_eq!(title(&path).as_deref(), Some("After"), "{container:?}");
        assert!(audio_at(&path) == audio, "{container:?}: the audio changed");
    }
}

/// Writing one file after another: each keeps its own chapter links and gets
/// none of the other's, also where the element ids are the same.
#[test]
fn the_chapter_links_of_one_file_do_not_reach_another() {
    let _preferences = Preferences::take();
    let with_links = |name: &str, urls: [&str; 2]| {
        let children = [
            link(Text::Utf16Le, "Shop", &url(urls[0])),
            link(Text::Utf16Le, "Shop", &url(urls[1])),
        ];
        let frames = vec![
            latin1_text(b"TIT2", "Old"),
            chap(4, "ch1", [0, 1_000, 0xFFFF_FFFF, 0xFFFF_FFFF], &children),
        ];
        let path = TempFile::new(
            name,
            Container::Mp3,
            &Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
        );
        (path, frames)
    };
    let (a, first) = with_links("first", ["first/1", "first/2"]);
    let (b, second) = with_links("second", ["second/1", "second/2"]);
    let bare = vec![
        latin1_text(b"TIT2", "Old"),
        chap(
            4,
            "ch1",
            [0, 1_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
            &[latin1_text(b"TIT2", "Bare")],
        ),
    ];
    let c = TempFile::new(
        "bare",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(4, Layout::Plain, &bare)),
    );
    for path in [&a, &b, &c, &a, &c, &b] {
        set_title(path, "New");
    }
    assert_eq!(kept_at(&a), kept_in(4, &first));
    assert_eq!(kept_at(&b), kept_in(4, &second));
    assert_eq!(kept_at(&c), kept_in(4, &bare));
}

/// The reader of these tests sees the fixture as it was built, so that a check
/// against it means what it says.
#[test]
fn the_reader_sees_the_fixture_as_built() {
    for version in [3, 4] {
        for text in encodings(version) {
            let own = text.own_description();
            let frames = tag_frames(version, *text, own);
            let kept = kept_in(version, &frames);
            let urls = |paths: &[&str]| paths.iter().map(|p| url(p)).collect::<Vec<_>>();
            assert_eq!(
                kept.elements["CHAP ch1"].links,
                Links::from([
                    (String::new(), urls(&["ch1/empty/1", "ch1/empty/2"])),
                    (
                        "Shop".to_string(),
                        urls(&["ch1/shop/1", "ch1/shop/2", "ch1/shop/3"])
                    ),
                    (own.to_string(), urls(&["ch1/own/1", "ch1/own/2"])),
                ]),
                "2.{version}, {text:?}"
            );
            assert_eq!(
                kept.elements["CTOC toc"].links["Shop"],
                urls(&["toc/shop/1", "toc/shop/2"])
            );
            assert_eq!(
                kept.elements["CHAP ch2"].links["Shop"],
                urls(&["ch2/shop/1", "ch2/shop/2"])
            );
            assert_eq!(kept.links["Shop"], urls(&["top/shop/1", "top/shop/2"]));
        }
    }
}
