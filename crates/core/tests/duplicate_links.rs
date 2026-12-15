//! #1010: a tag holding several `WXXX` frames (user-defined links) under one
//! description kept only the last of them after a save.
//!
//! The tag library stores one `WXXX` per description, so nothing here reads a
//! tag through it: the fixtures are built from bytes, and the frames a write
//! leaves are walked from bytes too, by the rules of the ID3v2.3 and ID3v2.4
//! standards. The write revision and the code page are process-wide, so the
//! tests take turns.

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
            "tagrex-duplicate-links-{}-{name}.{}",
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
            Self::Wav => wav(&[(b"id3 ", tag)]),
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

/// A WAV (8 kHz mono 8-bit) with `extra` chunks after its audio.
fn wav(extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0u8];
    let samples: Vec<u8> = (0..800u32).map(|i| i as u8).collect();
    let mut body = b"WAVE".to_vec();
    body.extend(chunk(b"fmt ", &format, true));
    body.extend(chunk(b"data", &samples, true));
    for (id, content) in extra {
        body.extend(chunk(id, content, true));
    }
    chunk(b"RIFF", &body, true)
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
    /// The unsynchronisation flag set on the tag, and in 2.4 on each frame too,
    /// with a data length indicator.
    Unsynchronised,
    /// 2.4 only: frames unsynchronised one by one, the tag not flagged.
    UnsynchronisedFrames,
    /// An extended header in front of the frames.
    ExtendedHeader,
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

fn frame_bytes(version: u8, frame: &Frame, flags: [u8; 2], body: &[u8]) -> Vec<u8> {
    let mut out = frame.id.to_vec();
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
    let per_frame = version == 4
        && matches!(
            layout,
            Layout::Unsynchronised | Layout::UnsynchronisedFrames
        );
    let mut content = Vec::new();
    for frame in frames {
        if per_frame {
            let mut body = syncsafe(frame.body.len()).to_vec();
            body.extend(unsynchronise(&frame.body));
            content.extend(frame_bytes(version, frame, [0, 0x03], &body));
        } else {
            content.extend(frame_bytes(version, frame, [0, 0], &frame.body));
        }
    }
    let mut flags = 0;
    match layout {
        Layout::Unsynchronised => {
            flags = 0x80;
            if version == 3 {
                content = unsynchronise(&content);
            }
        }
        Layout::ExtendedHeader => {
            flags = 0x40;
            let header: &[u8] = if version == 3 {
                &[0, 0, 0, 6, 0, 0, 0, 0, 0, 0]
            } else {
                &[0, 0, 0, 6, 1, 0]
            };
            content.splice(0..0, header.iter().copied());
        }
        Layout::Plain | Layout::UnsynchronisedFrames => {}
    }
    content.extend([0; 32]);
    raw_tag(version, flags, &content)
}

fn raw_tag(version: u8, flags: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![b'I', b'D', b'3', version, 0, flags];
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend_from_slice(content);
    out
}

/// A text in one of the four ID3v2 encodings. The two UTF-16 ones that need a
/// byte order mark get it.
#[derive(Debug, Clone, Copy)]
enum Text {
    Latin1,
    Utf16Le,
    Utf16Be,
    /// Encoding 2, ID3v2.4 only.
    Utf16NoBom,
    /// Encoding 3, ID3v2.4 only.
    Utf8,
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
}

fn link_as(text: Text, description: &str, url: &str) -> Frame {
    let mut body = vec![text.encoding()];
    body.extend(text.terminated(description));
    body.extend_from_slice(url.as_bytes());
    frame(b"WXXX", body)
}

/// A link with its description in Latin-1 if it fits, in UTF-16 if not.
fn link(description: &str, url: &str) -> Frame {
    let fits = description.chars().all(|c| u32::from(c) < 0x100);
    link_as(
        if fits { Text::Latin1 } else { Text::Utf16Le },
        description,
        url,
    )
}

fn latin1_text(id: &[u8; 4], text: &str) -> Frame {
    frame(id, [&[0], text.as_bytes()].concat())
}

/// Links of every kind the issue names: three and two under one description,
/// two with an empty description, and one alone.
fn several_links() -> Vec<Frame> {
    vec![
        link("", "https://example.com/empty/1"),
        link("Shop", "https://example.com/shop/1"),
        link("Магазин", "https://example.com/ru/1"),
        link("Alone", "https://example.com/alone"),
        link("", "https://example.com/empty/2"),
        link("Shop", "https://example.com/shop/2"),
        link("Shop", "https://example.com/shop/3"),
        link("Магазин", "https://example.com/ru/2"),
    ]
}

/// Frames that are not links: ones the app shows, ones it does not, and one
/// the tag library leaves out of a 2.3 write (#667).
fn other_frames() -> Vec<Frame> {
    vec![
        latin1_text(b"TIT2", "Old title"),
        latin1_text(b"TPE1", "Artist"),
        latin1_text(b"TSOP", "Artist, The"),
        frame(b"TXXX", b"\0Shop\0a text, not a link"),
        frame(b"COMM", b"\0engA note\0Described comment"),
        frame(b"WOAF", b"https://example.com/file"),
        frame(b"PRIV", b"owner\0\x01\x02\xFF\xFE\0\xFF"),
        frame(
            b"GEOB",
            b"\0application/octet-stream\0\0Markers\0\x05\xFF\xE1\x07",
        ),
        frame(b"POPM", b"dj@example.com\0\xC4\0\0\0\x09"),
    ]
}

/// The links scattered among the other frames, one after each.
fn mixed(others: &[Frame], links: &[Frame]) -> Vec<Frame> {
    let mut out = Vec::new();
    for i in 0..others.len().max(links.len()) {
        out.extend(others.get(i).cloned());
        out.extend(links.get(i).cloned());
    }
    out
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
/// to it.
fn frame_body(
    version: u8,
    tag_flags: u8,
    format: u8,
    stored: &[u8],
) -> Result<Vec<u8>, &'static str> {
    let (packed, grouped) = if version == 3 {
        (0xC0, 0x20)
    } else {
        (0x0C, 0x40)
    };
    if format & packed != 0 {
        return Err("it is flagged as compressed or encrypted");
    }
    let mut body = stored;
    if format & grouped != 0 {
        body = body.get(1..).ok_or("its group byte is missing")?;
    }
    if version == 3 {
        return Ok(body.to_vec());
    }
    let mut length = None;
    if format & 0x01 != 0 {
        let (stated, rest) = body
            .split_at_checked(4)
            .ok_or("its data length indicator is missing")?;
        if stated.iter().any(|byte| *byte >= 0x80) {
            return Err("its data length indicator is not syncsafe");
        }
        length = Some(from_syncsafe(stated));
        body = rest;
    }
    let body = if format & 0x02 != 0 || tag_flags & 0x80 != 0 {
        resynchronise(body)
    } else {
        body.to_vec()
    };
    if length.is_some_and(|length| length != body.len()) {
        return Err("its data length indicator is off");
    }
    Ok(body)
}

/// The frames of `file`'s ID3v2 tag in file order, each body as it was before
/// unsynchronisation. Strict: whatever is not a frame has to be zero padding.
fn frames_of(file: &[u8]) -> Vec<Frame> {
    walk_frames(file, true)
}

/// [`frames_of`], a failure over the flags of a link only when `strict`.
fn walk_frames(file: &[u8], strict: bool) -> Vec<Frame> {
    let Some(tag) = id3v2_of(file) else {
        return Vec::new();
    };
    let (version, flags) = (tag[3], tag[5]);
    assert!(version == 3 || version == 4, "ID3v2.{version}");
    let mut content = tag[10..10 + from_syncsafe(&tag[6..10])].to_vec();
    if version == 3 && flags & 0x80 != 0 {
        content = resynchronise(&content);
    }
    let mut pos = 0;
    if flags & 0x40 != 0 {
        pos = if version == 3 {
            4 + u32::from_be_bytes(content[..4].try_into().unwrap()) as usize
        } else {
            from_syncsafe(&content[..4])
        };
    }
    let mut frames = Vec::new();
    while pos < content.len() && content[pos] != 0 {
        let id: [u8; 4] = content[pos..pos + 4].try_into().unwrap();
        assert!(
            id.iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
            "no frame id at {pos}: {id:02X?}"
        );
        let size = &content[pos + 4..pos + 8];
        let size = if version == 4 {
            from_syncsafe(size)
        } else {
            u32::from_be_bytes(size.try_into().unwrap()) as usize
        };
        let stored = &content[pos + 10..pos + 10 + size];
        let body = match frame_body(version, flags, content[pos + 9], stored) {
            Ok(body) => body,
            // Only the links are this issue's: another frame that says one
            // thing in its flags and holds another is kept as it is stored.
            Err(why) if &id == b"WXXX" && strict => panic!("a link nobody can read: {why}"),
            Err(_) => stored.to_vec(),
        };
        frames.push(Frame { id, body });
        pos += 10 + size;
    }
    assert!(
        content[pos.min(content.len())..].iter().all(|b| *b == 0),
        "the tag goes on after its last frame"
    );
    frames
}

/// The description and the URL of a `WXXX` body.
fn parse_link(body: &[u8]) -> (String, String) {
    let encoding = body[0];
    let text = &body[1..];
    let wide = encoding == 1 || encoding == 2;
    let end = if wide {
        text.as_chunks::<2>()
            .0
            .iter()
            .position(|unit| *unit == [0, 0])
            .map(|units| units * 2)
    } else {
        text.iter().position(|byte| *byte == 0)
    }
    .expect("an unterminated description");
    let (description, rest) = text.split_at(end);
    let description = match encoding {
        0 => description.iter().copied().map(char::from).collect(),
        3 => String::from_utf8(description.to_vec()).unwrap(),
        1 | 2 => {
            let (little, units) = match description {
                [0xFF, 0xFE, units @ ..] if encoding == 1 => (true, units),
                [0xFE, 0xFF, units @ ..] if encoding == 1 => (false, units),
                [] => (false, description),
                _ if encoding == 2 => (false, description),
                _ => panic!("UTF-16 with no byte order mark: {description:02X?}"),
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
            String::from_utf16(&units).unwrap()
        }
        other => panic!("text encoding {other}"),
    };
    // Whatever follows a terminator in the URL is to be ignored.
    let url = rest[if wide { 2 } else { 1 }..]
        .split(|byte| *byte == 0)
        .next()
        .unwrap()
        .iter()
        .copied()
        .map(char::from)
        .collect();
    (description, url)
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

fn links_at(path: &Path) -> Links {
    links_in(&frames_of(&std::fs::read(path).unwrap()))
}

fn links(expected: &[(&str, &[&str])]) -> Links {
    expected
        .iter()
        .map(|(description, urls)| {
            let urls = urls.iter().map(|url| url.to_string()).collect();
            (description.to_string(), urls)
        })
        .collect()
}

fn others_at(path: &Path) -> Vec<Frame> {
    walk_frames(&std::fs::read(path).unwrap(), false)
        .into_iter()
        .filter(|frame| &frame.id != b"WXXX")
        .collect()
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

fn set_field(path: &Path, field: TagField, value: &str) {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(field, value.to_string());
    TagEngine::write(&file).unwrap();
}

fn set_title(path: &Path, title: &str) {
    set_field(path, TagField::Title, title);
}

fn value(path: &Path, field: &TagField) -> Option<String> {
    TagEngine::read(path).unwrap().tags.get(field).cloned()
}

fn cover(data: &[u8]) -> CoverArt {
    CoverArt {
        mime: "image/png".to_string(),
        data: [b"\x89PNG\r\n\x1a\n", data].concat(),
        kind: CoverKind::Front,
        description: String::new(),
    }
}

/// Criteria 1, 2, 4 and 7 for one file type: both revisions in the file, both
/// as the setting, with and without unsynchronisation, over three saves.
fn an_edit_keeps_every_link_in(container: Container) {
    let _preferences = Preferences::take();
    for version in [3, 4] {
        for layout in [
            Layout::Plain,
            Layout::Unsynchronised,
            Layout::UnsynchronisedFrames,
            Layout::ExtendedHeader,
        ] {
            if version == 3 && layout == Layout::UnsynchronisedFrames {
                continue;
            }
            for write_v23 in [false, true] {
                let label =
                    format!("{container:?}, 2.{version}, {layout:?}, writing 2.3: {write_v23}");
                let frames = mixed(&other_frames(), &several_links());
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
                let expected = links_in(&frames);
                assert_eq!(links_at(&path), expected, "{label}: the fixture is off");
                let audio = audio_at(&path);

                set_write_id3v23(write_v23);
                for round in 1..=3 {
                    let title = format!("Title {round}");
                    set_title(&path, &title);
                    assert_eq!(links_at(&path), expected, "{label}: save {round}");
                    assert_eq!(value(&path, &TagField::Title), Some(title), "{label}");
                    assert!(audio_at(&path) == audio, "{label}: the audio changed");
                    let revision = if write_v23 {
                        Id3v2Revision::V3
                    } else {
                        Id3v2Revision::V4
                    };
                    assert_eq!(
                        TagEngine::id3v2_revision(&path).unwrap(),
                        Some(revision),
                        "{label}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_edit_keeps_every_link_of_an_mp3() {
    an_edit_keeps_every_link_in(Container::Mp3);
}

#[test]
fn an_edit_keeps_every_link_of_an_aac() {
    an_edit_keeps_every_link_in(Container::Aac);
}

#[test]
fn an_edit_keeps_every_link_of_an_aiff() {
    an_edit_keeps_every_link_in(Container::Aiff);
}

#[test]
fn an_edit_keeps_every_link_of_a_wav() {
    an_edit_keeps_every_link_in(Container::Wav);
}

/// The URL of a link is Latin-1 whatever its description is in, so says the
/// standard: "The URL is always encoded with ISO-8859-1". A link described in
/// UTF-16 went out with its URL in UTF-16 too, and longer with each save.
#[test]
fn a_link_described_in_utf16_keeps_its_url() {
    let _preferences = Preferences::take();
    for (version, encoding) in [
        (3, Text::Utf16Le),
        (3, Text::Utf16Be),
        (4, Text::Utf16Le),
        (4, Text::Utf16NoBom),
        (4, Text::Utf8),
    ] {
        let frames = [
            latin1_text(b"TIT2", "Old"),
            link_as(encoding, "Магазин", "https://example.com/1"),
        ];
        let path = TempFile::new(
            "utf16",
            Container::Mp3,
            &Container::Mp3.with_tag(&tag(version, Layout::Plain, &frames)),
        );
        for round in 1..=3 {
            set_title(&path, &format!("Title {round}"));
            assert_eq!(
                links_at(&path),
                links_in(&frames),
                "2.{version}, {encoding:?}, save {round}"
            );
        }
    }
}

/// A `0xFF` before a zero is what unsynchronisation has to stretch, and "ÿ"
/// ends in one in Latin-1. No operation may write such a link in a way that a
/// reader following the flags of the tag makes something else of.
#[test]
fn links_whose_bytes_unsynchronisation_stretches_stay() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("ÿ", "https://example.com/1"),
        link("ÿ", "https://example.com/2"),
    ];
    for version in [3, 4] {
        let build = || {
            TempFile::new(
                "stretched",
                Container::Mp3,
                &Container::Mp3.with_tag(&tag(version, Layout::Unsynchronised, &frames)),
            )
        };
        let expected = links_in(&frames);

        let path = build();
        assert_eq!(links_at(&path), expected, "the fixture is off");
        set_title(&path, "New");
        assert_eq!(links_at(&path), expected, "2.{version}, an edit");

        let path = build();
        TagEngine::set_id3v2_revision(&path, Id3v2Revision::V3).unwrap();
        TagEngine::set_id3v2_revision(&path, Id3v2Revision::V4).unwrap();
        assert_eq!(links_at(&path), expected, "2.{version}, a revision change");

        let path = build();
        TagEngine::write_covers(&path, &[cover(b"art")]).unwrap();
        assert_eq!(links_at(&path), expected, "2.{version}, a cover");
        set_title(&path, "New");
        assert_eq!(links_at(&path), expected, "2.{version}, an edit after it");
    }
}

/// A description is its text, not its bytes: links under one description in
/// different encodings share it, and all stay, in order, over several saves.
#[test]
fn links_under_one_description_in_several_encodings_all_stay() {
    let _preferences = Preferences::take();
    for (version, encodings) in [
        (3, vec![Text::Latin1, Text::Utf16Le, Text::Utf16Be]),
        (
            4,
            vec![
                Text::Utf8,
                Text::Latin1,
                Text::Utf16NoBom,
                Text::Utf16Le,
                Text::Utf16Be,
            ],
        ),
    ] {
        for write_v23 in [false, true] {
            let mut frames = vec![latin1_text(b"TIT2", "Old")];
            for (i, encoding) in encodings.iter().enumerate() {
                frames.push(link_as(
                    *encoding,
                    "Shop",
                    &format!("https://example.com/{i}"),
                ));
            }
            let expected = links_in(&frames);
            assert_eq!(expected["Shop"].len(), encodings.len());
            let path = TempFile::new(
                "encodings",
                Container::Mp3,
                &Container::Mp3.with_tag(&tag(version, Layout::Plain, &frames)),
            );
            set_write_id3v23(write_v23);
            for round in 1..=3 {
                set_title(&path, &format!("Title {round}"));
                assert_eq!(
                    links_at(&path),
                    expected,
                    "2.{version}, writing 2.3: {write_v23}, save {round}"
                );
            }
        }
    }
}

/// ID3v2.3 has two text encodings, Latin-1 and UTF-16 with a byte order mark.
/// A link that comes from a 2.4 tag in one of the other two must not go into a
/// 2.3 tag as it is, where no reader could make out its description.
#[test]
fn links_written_to_a_v23_tag_use_an_encoding_it_has() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link_as(Text::Utf8, "Магазин", "https://example.com/1"),
        link_as(Text::Utf8, "Магазин", "https://example.com/2"),
        link_as(Text::Utf16NoBom, "Лейбл", "https://example.com/3"),
        link_as(Text::Utf16NoBom, "Лейбл", "https://example.com/4"),
    ];
    for by_revision_change in [false, true] {
        let path = TempFile::new(
            "v23-encodings",
            Container::Mp3,
            &Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
        );
        if by_revision_change {
            assert!(TagEngine::set_id3v2_revision(&path, Id3v2Revision::V3).unwrap());
        } else {
            set_write_id3v23(true);
            set_title(&path, "New");
        }
        set_write_id3v23(false);

        assert_eq!(links_at(&path), links_in(&frames));
        for frame in frames_of(&std::fs::read(&*path).unwrap()) {
            if &frame.id == b"WXXX" {
                assert!(frame.body[0] <= 1, "encoding {} in 2.3", frame.body[0]);
            }
        }
    }
}

/// Descriptions that differ only in case are different descriptions.
#[test]
fn links_whose_descriptions_differ_in_case_stay_apart() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", "https://example.com/a1"),
        link("SHOP", "https://example.com/b1"),
        link("Shop", "https://example.com/a2"),
        link("SHOP", "https://example.com/b2"),
    ];
    let path = TempFile::new(
        "case",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
    );
    set_title(&path, "New");
    assert_eq!(
        links_at(&path),
        links(&[
            (
                "SHOP",
                &["https://example.com/b1", "https://example.com/b2"]
            ),
            (
                "Shop",
                &["https://example.com/a1", "https://example.com/a2"]
            ),
        ])
    );
}

/// Above 127 bytes a 2.4 frame states its size another way than a 2.3 one, and
/// above 16 KB the tag needs a third size byte.
#[test]
fn long_links_stay_whole() {
    let _preferences = Preferences::take();
    let long = |n: usize, mark: char| {
        let mut url = String::from("https://example.com/");
        url.extend(std::iter::repeat_n(mark, n));
        url
    };
    let name = "Очень длинное описание ссылки ".repeat(10);
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", &long(300, 'a')),
        link("Shop", &long(20_000, 'b')),
        link("Shop", "https://example.com/c"),
        link(&name, &long(130, 'd')),
        link(&name, &long(130, 'e')),
    ];
    for container in [Container::Mp3, Container::Aiff] {
        for (version, write_v23) in [(3, false), (3, true), (4, false), (4, true)] {
            let path = TempFile::new(
                "long",
                container,
                &container.with_tag(&tag(version, Layout::Plain, &frames)),
            );
            set_write_id3v23(write_v23);
            set_title(&path, "New");
            assert!(
                links_at(&path) == links_in(&frames),
                "{container:?}, 2.{version}, writing 2.3: {write_v23}"
            );
        }
    }
}

/// A terminator after the URL is no part of it. Such a link is neither lost nor
/// taken for another one and added again with each save.
#[test]
fn a_link_with_a_terminated_url_is_not_added_again() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", "https://example.com/1\0"),
        link("Shop", "https://example.com/2\0"),
        link("Shop", "https://example.com/3"),
    ];
    let path = TempFile::new(
        "terminated",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(3, Layout::Plain, &frames)),
    );
    for round in 1..=3 {
        set_title(&path, &format!("Title {round}"));
        assert_eq!(links_at(&path), links_in(&frames), "save {round}");
    }
}

/// Frames that repeat the description and the URL: one copy is enough and more
/// are allowed, but their number does not grow from save to save.
#[test]
fn a_link_stated_twice_stays_and_does_not_multiply() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", "https://example.com/1"),
        link("Shop", "https://example.com/1"),
        link("Shop", "https://example.com/2"),
    ];
    let path = TempFile::new(
        "repeated",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
    );
    set_title(&path, "Title 1");
    let first = links_at(&path);
    for url in ["https://example.com/1", "https://example.com/2"] {
        assert!(first["Shop"].contains(&url.to_string()), "{first:?}");
    }
    assert!(first["Shop"].len() <= 3, "{first:?}");
    for round in 2..=4 {
        set_title(&path, &format!("Title {round}"));
        assert_eq!(links_at(&path), first, "save {round}");
    }
}

/// A user text frame can carry the same description as the links. Editing it
/// or clearing it is an edit of that text alone.
#[test]
fn a_custom_field_of_the_same_name_is_edited_apart_from_the_links() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        frame(b"TXXX", b"\0Shop\0old text"),
        link("Shop", "https://example.com/1"),
        link("Shop", "https://example.com/2"),
    ];
    let field = TagField::Custom("Shop".to_string());
    let path = TempFile::new(
        "custom",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
    );
    assert_eq!(value(&path, &field).as_deref(), Some("old text"));

    set_field(&path, field.clone(), "new text");
    assert_eq!(value(&path, &field).as_deref(), Some("new text"));
    assert_eq!(links_at(&path), links_in(&frames), "after the edit");

    let mut file = TagEngine::read(&path).unwrap();
    file.tags.remove(&field);
    TagEngine::write(&file).unwrap();
    assert_eq!(value(&path, &field), None);
    assert_eq!(links_at(&path), links_in(&frames), "after the clear");
}

/// A chapter can hold a link of its own. It is the chapter's, not the tag's:
/// the chapter stays as it is and the tag gains nothing.
#[test]
fn a_link_inside_a_chapter_stays_inside_it() {
    let _preferences = Preferences::take();
    for version in [3, 4] {
        let mut chapter = b"c1\0".to_vec();
        chapter.extend([0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for inner in [
            latin1_text(b"TIT2", "Chapter"),
            link("Shop", "https://example.com/chapter"),
        ] {
            chapter.extend(frame_bytes(version, &inner, [0, 0], &inner.body));
        }
        let frames = [
            latin1_text(b"TIT2", "Old"),
            link("Shop", "https://example.com/1"),
            frame(b"CHAP", &chapter),
            link("Shop", "https://example.com/2"),
        ];
        let path = TempFile::new(
            "chapter",
            Container::Mp3,
            &Container::Mp3.with_tag(&tag(version, Layout::Plain, &frames)),
        );
        set_write_id3v23(version == 3);
        set_title(&path, "New");
        set_title(&path, "Newer");
        assert_eq!(links_at(&path), links_in(&frames), "2.{version}");
        let chapters: Vec<Frame> = others_at(&path)
            .into_iter()
            .filter(|frame| &frame.id == b"CHAP")
            .collect();
        assert_eq!(chapters, [frame(b"CHAP", &chapter)], "2.{version}");
    }
}

/// A frame can belong to a group, stated in one more byte before its body.
#[test]
fn links_with_a_group_byte_stay() {
    let _preferences = Preferences::take();
    for (version, flag) in [(3, 0x20), (4, 0x40)] {
        for write_v23 in [false, true] {
            let frames = [
                link("Shop", "https://example.com/1"),
                link("Shop", "https://example.com/2"),
            ];
            let title = latin1_text(b"TIT2", "Old");
            let mut content = frame_bytes(version, &title, [0, 0], &title.body);
            for link in &frames {
                let grouped = [&[0x80], &link.body[..]].concat();
                content.extend(frame_bytes(version, link, [0, flag], &grouped));
            }
            content.extend([0; 16]);
            let path = TempFile::new(
                "grouped",
                Container::Mp3,
                &Container::Mp3.with_tag(&raw_tag(version, 0, &content)),
            );
            assert_eq!(links_at(&path), links_in(&frames), "the fixture is off");
            set_write_id3v23(write_v23);
            set_title(&path, "New");
            assert_eq!(
                links_at(&path),
                links_in(&frames),
                "2.{version}, writing 2.3: {write_v23}"
            );
        }
    }
}

/// A damaged link between good ones does not cost the good ones.
#[test]
fn a_damaged_link_does_not_cost_the_others() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", "https://example.com/1"),
        // Text encoding 9 does not exist.
        frame(b"WXXX", b"\x09Shop\0https://example.com/broken"),
        link("Shop", "https://example.com/2"),
        link("Shop", "https://example.com/3"),
    ];
    let path = TempFile::new(
        "damaged",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(3, Layout::Plain, &frames)),
    );
    set_title(&path, "New");
    let urls: Vec<String> = frames_of(&std::fs::read(&*path).unwrap())
        .iter()
        .filter(|frame| &frame.id == b"WXXX" && frame.body[0] <= 3)
        .map(|frame| parse_link(&frame.body).1)
        .collect();
    assert_eq!(
        urls,
        [
            "https://example.com/1",
            "https://example.com/2",
            "https://example.com/3"
        ]
    );
}

/// "Each `WXXX` frame that was in the file": one with no URL is a frame too.
#[test]
fn a_link_with_an_empty_url_stays() {
    let _preferences = Preferences::take();
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", ""),
        link("Shop", "https://example.com/1"),
        link("Alone", ""),
    ];
    let path = TempFile::new(
        "empty-url",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
    );
    set_title(&path, "New");
    assert_eq!(links_at(&path), links_in(&frames));
}

/// Criterion 3: adding, replacing and removing the cover keeps the links, and
/// the cover itself arrives.
#[test]
fn a_cover_change_keeps_every_link() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        for (version, layout) in [
            (3, Layout::Plain),
            (3, Layout::Unsynchronised),
            (4, Layout::Plain),
        ] {
            for write_v23 in [false, true] {
                let label =
                    format!("{container:?}, 2.{version}, {layout:?}, writing 2.3: {write_v23}");
                let frames = mixed(&other_frames(), &several_links());
                let path = TempFile::new(
                    "cover",
                    container,
                    &container.with_tag(&tag(version, layout, &frames)),
                );
                let audio = audio_at(&path);
                set_write_id3v23(write_v23);
                for covers in [
                    vec![cover(b"one \xFF\xFE")],
                    vec![cover(b"two"), cover(b"three")],
                    vec![],
                ] {
                    TagEngine::write_covers(&path, &covers).unwrap();
                    assert_eq!(
                        links_at(&path),
                        links_in(&frames),
                        "{label}, {} covers",
                        covers.len()
                    );
                    assert!(
                        TagEngine::read_covers(&path).unwrap() == covers,
                        "{label}: the covers are not the ones written"
                    );
                    assert!(audio_at(&path) == audio, "{label}: the audio changed");
                }
            }
        }
    }
}

/// Criterion 3: a change of the revision, there and back, whatever revision the
/// app is set to write.
#[test]
fn a_revision_change_keeps_every_link() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        for layout in [Layout::Plain, Layout::Unsynchronised] {
            for write_v23 in [false, true] {
                let label = format!("{container:?}, {layout:?}, writing 2.3: {write_v23}");
                let frames = mixed(&other_frames(), &several_links());
                let path = TempFile::new(
                    "revision",
                    container,
                    &container.with_tag(&tag(3, layout, &frames)),
                );
                let audio = audio_at(&path);
                set_write_id3v23(write_v23);
                for revision in [Id3v2Revision::V4, Id3v2Revision::V3, Id3v2Revision::V4] {
                    TagEngine::set_id3v2_revision(&path, revision).unwrap();
                    assert_eq!(
                        TagEngine::id3v2_revision(&path).unwrap(),
                        Some(revision),
                        "{label}"
                    );
                    assert_eq!(links_at(&path), links_in(&frames), "{label}, {revision:?}");
                    assert!(audio_at(&path) == audio, "{label}: the audio changed");
                }
            }
        }
    }
}

/// Criteria 2 and 3 for a 2.4 tag whose frames are unsynchronised, each stating
/// so in flags of its own. The flags of a link have to go with what is written:
/// a plain body under them is a link no reader can make out.
#[test]
fn the_links_of_unsynchronised_v24_frames_stay_through_every_operation() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    type Operation = (&'static str, fn(&Path));
    let operations: [Operation; 5] = [
        ("a new cover", |path| {
            TagEngine::write_covers(path, &[cover(b"art")]).unwrap()
        }),
        ("no covers", |path| {
            TagEngine::write_covers(path, &[]).unwrap()
        }),
        ("2.3", |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V3).unwrap();
        }),
        ("2.4", |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V4).unwrap();
        }),
        ("the conversion to Unicode", |path| {
            assert!(TagEngine::id3v2_text_to_unicode(path).unwrap());
        }),
    ];
    let mut frames = several_links();
    frames.insert(0, frame(b"TIT2", [0, 0xCA, 0xE8, 0xED, 0xEE]));
    for container in CONTAINERS {
        for layout in [Layout::Unsynchronised, Layout::UnsynchronisedFrames] {
            for write_v23 in [false, true] {
                for (name, operation) in operations {
                    let path = TempFile::new(
                        "v24-frames",
                        container,
                        &container.with_tag(&tag(4, layout, &frames)),
                    );
                    set_write_id3v23(write_v23);
                    operation(&path);
                    assert_eq!(
                        links_at(&path),
                        links_in(&frames),
                        "{container:?}, {layout:?}, writing 2.3: {write_v23}, {name}"
                    );
                }
            }
        }
    }
}

/// "Кино" in cp1251, as a Latin-1 reader sees it.
const KINO_LATIN1: &str = "Êèíî";

/// Criterion 3: the conversion of the text to Unicode.
#[test]
fn a_conversion_to_unicode_keeps_every_link() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    for container in CONTAINERS {
        for (version, layout) in [
            (3, Layout::Plain),
            (3, Layout::Unsynchronised),
            (4, Layout::Plain),
        ] {
            let label = format!("{container:?}, 2.{version}, {layout:?}");
            let mut frames = mixed(&other_frames(), &several_links());
            frames[0] = frame(b"TIT2", [0, 0xCA, 0xE8, 0xED, 0xEE]);
            let path = TempFile::new(
                "unicode",
                container,
                &container.with_tag(&tag(version, layout, &frames)),
            );
            let audio = audio_at(&path);
            assert!(TagEngine::has_legacy_id3v2_text(&path).unwrap(), "{label}");
            assert!(TagEngine::id3v2_text_to_unicode(&path).unwrap(), "{label}");
            assert_eq!(
                value(&path, &TagField::Title).as_deref(),
                Some("Кино"),
                "{label}"
            );
            assert_eq!(links_at(&path), links_in(&frames), "{label}");
            assert!(audio_at(&path) == audio, "{label}: the audio changed");
        }
    }
}

/// The conversion and links that share a description in the code page. Neither
/// the issue nor the documents say whether that description comes out in Unicode
/// or as it was, so both are taken: the links still share it and are all there.
#[test]
fn a_conversion_to_unicode_keeps_links_described_in_the_code_page_together() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    let frames = [
        frame(b"TIT2", [0, 0xCA, 0xE8, 0xED, 0xEE]),
        link(KINO_LATIN1, "https://example.com/1"),
        link(KINO_LATIN1, "https://example.com/2"),
    ];
    let path = TempFile::new(
        "unicode-description",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(3, Layout::Plain, &frames)),
    );
    assert!(TagEngine::id3v2_text_to_unicode(&path).unwrap());
    let left = links_at(&path);
    let urls: &[&str] = &["https://example.com/1", "https://example.com/2"];
    assert!(
        left == links(&[("Кино", urls)]) || left == links(&[(KINO_LATIN1, urls)]),
        "{left:?}"
    );
}

/// #698: an ordinary save leaves text nobody edited in the bytes it had, the
/// shared descriptions included.
#[test]
fn an_edit_with_a_code_page_leaves_shared_descriptions_as_they_are() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link(KINO_LATIN1, "https://example.com/1"),
        link(KINO_LATIN1, "https://example.com/2"),
    ];
    let path = TempFile::new(
        "code-page-edit",
        Container::Mp3,
        &Container::Mp3.with_tag(&tag(3, Layout::Plain, &frames)),
    );
    set_title(&path, "New");
    set_title(&path, "Newer");
    assert_eq!(links_at(&path), links_in(&frames));
}

/// Criterion 4, over operations of every kind one after another.
#[test]
fn links_do_not_multiply_over_operations_of_every_kind() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    for container in CONTAINERS {
        let frames = [
            latin1_text(b"TIT2", "Old"),
            link("", "https://example.com/1"),
            link("", "https://example.com/2"),
            link("Магазин", "https://example.com/3"),
            link("Магазин", "https://example.com/4"),
            link("Магазин", "https://example.com/5"),
        ];
        let path = TempFile::new(
            "every-operation",
            container,
            &container.with_tag(&tag(3, Layout::Plain, &frames)),
        );
        let check = |step: &str| {
            assert_eq!(links_at(&path), links_in(&frames), "{container:?}, {step}");
        };
        for round in 0..2 {
            set_write_id3v23(round == 0);
            set_title(&path, &format!("Title {round}"));
            check("an edit");
            TagEngine::write_covers(&path, &[cover(&[round])]).unwrap();
            check("a cover");
            TagEngine::set_id3v2_revision(&path, Id3v2Revision::V4).unwrap();
            check("2.4");
            TagEngine::set_id3v2_revision(&path, Id3v2Revision::V3).unwrap();
            check("2.3");
            TagEngine::id3v2_text_to_unicode(&path).unwrap();
            check("the conversion to Unicode");
        }
    }
}

/// Clearing every field the app shows clears no link: the app shows none.
#[test]
fn clearing_every_field_keeps_every_link() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        let frames = mixed(&other_frames(), &several_links());
        let path = TempFile::new(
            "clear",
            container,
            &container.with_tag(&tag(4, Layout::Plain, &frames)),
        );
        let mut file = TagEngine::read(&path).unwrap();
        file.tags.clear();
        TagEngine::write(&file).unwrap();
        assert_eq!(value(&path, &TagField::Title), None, "{container:?}");
        assert_eq!(links_at(&path), links_in(&frames), "{container:?}");
    }
}

/// Criterion 6: the links go with the tag, and the next writes, which make a
/// new tag, bring none of them back.
#[test]
fn links_removed_with_their_tag_do_not_come_back() {
    let _preferences = Preferences::take();
    for container in CONTAINERS {
        let frames = mixed(&other_frames(), &several_links());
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
        assert_eq!(links_at(&path), Links::new(), "{container:?}, an edit");
        TagEngine::write_covers(&path, &[cover(b"new")]).unwrap();
        assert_eq!(links_at(&path), Links::new(), "{container:?}, a cover");
        assert_eq!(value(&path, &TagField::Title).as_deref(), Some("After"));
        assert!(audio_at(&path) == audio, "{container:?}: the audio changed");
    }
}

/// Criterion 7: the rest of the tag is what it is for the same file with one
/// link per description, the last, which is what a save made of it before.
#[test]
fn the_other_frames_are_the_same_as_without_the_shared_descriptions() {
    let _preferences = Preferences::take();
    type Operation = (&'static str, fn(&Path));
    let operations: [Operation; 5] = [
        ("an edit", |path| set_title(path, "New")),
        ("a cover", |path| {
            TagEngine::write_covers(path, &[cover(b"art")]).unwrap()
        }),
        ("2.3", |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V3).unwrap();
        }),
        ("2.4", |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V4).unwrap();
        }),
        ("the conversion to Unicode", |path| {
            assert!(TagEngine::id3v2_text_to_unicode(path).unwrap());
        }),
    ];
    let mut last_of_each = BTreeMap::new();
    for link in several_links() {
        last_of_each.insert(parse_link(&link.body).0, link);
    }
    let last_of_each: Vec<Frame> = last_of_each.into_values().collect();

    set_legacy_code_page("windows-1251");
    for container in CONTAINERS {
        for version in [3, 4] {
            for layout in [Layout::Plain, Layout::Unsynchronised] {
                for write_v23 in [false, true] {
                    for (name, operation) in operations {
                        let label = format!(
                            "{container:?}, 2.{version}, {layout:?}, writing 2.3: {write_v23}, \
                             {name}"
                        );
                        let mut others = other_frames();
                        others.push(frame(b"TALB", [0, 0xCA, 0xE8, 0xED, 0xEE]));
                        let build = |file: &str, links: &[Frame]| {
                            TempFile::new(
                                file,
                                container,
                                &container.with_tag(&tag(version, layout, &mixed(&others, links))),
                            )
                        };
                        let shared = build("shared", &several_links());
                        let twin = build("twin", &last_of_each);
                        set_write_id3v23(write_v23);
                        operation(&shared);
                        operation(&twin);
                        let kept = others_at(&shared);
                        assert_eq!(kept, others_at(&twin), "{label}");
                        // What no operation here has any business with.
                        for untouched in other_frames() {
                            if layout == Layout::Plain
                                && [b"PRIV", b"GEOB", b"POPM", b"WOAF"].contains(&&untouched.id)
                            {
                                assert!(kept.contains(&untouched), "{label}: {untouched:?}");
                            }
                        }
                        assert!(
                            kept.iter().any(|frame| &frame.id == b"TSOP"),
                            "{label}: the sort order is gone"
                        );
                    }
                }
            }
        }
    }
}

/// An MP3 with an APE block and an ID3v1 tag behind its audio, and a WAV with a
/// RIFF INFO list: the links stay, and so do the other blocks.
#[test]
fn links_stay_in_a_file_with_several_tag_blocks() {
    let _preferences = Preferences::take();
    let frames = mixed(&other_frames(), &several_links());

    let ape_part = |footer: bool, size: u32| {
        let mut part = b"APETAGEX".to_vec();
        part.extend_from_slice(&2000u32.to_le_bytes());
        part.extend_from_slice(&size.to_le_bytes());
        part.extend_from_slice(&1u32.to_le_bytes());
        let flags = if footer { 0x8000_0000 } else { 0xA000_0000u32 };
        part.extend_from_slice(&flags.to_le_bytes());
        part.extend_from_slice(&[0; 8]);
        part
    };
    let mut item = 4u32.to_le_bytes().to_vec();
    item.extend_from_slice(&0u32.to_le_bytes());
    item.extend_from_slice(b"Mood\0Calm");
    let size = item.len() as u32 + 32;
    let mut id3v1 = b"TAGOld title".to_vec();
    id3v1.resize(127, 0);
    id3v1.push(255);
    let mp3 = [
        Container::Mp3.with_tag(&tag(4, Layout::Plain, &frames)),
        ape_part(false, size),
        item,
        ape_part(true, size),
        id3v1,
    ]
    .concat();
    let path = TempFile::new("blocks", Container::Mp3, &mp3);
    set_title(&path, "New");
    set_title(&path, "Newer");
    assert_eq!(links_at(&path), links_in(&frames));
    let after = audio_at(&path);
    assert!(after.starts_with(&mpeg_audio()), "the audio changed");
    assert!(after.windows(9).any(|window| window == b"Mood\0Calm"));
    assert_eq!(&after[after.len() - 128..][..8], b"TAGNewer");

    let id3 = tag(3, Layout::Plain, &frames);
    let info = [
        &b"INFO"[..],
        &chunk(b"INAM", b"Old title\0", true),
        &chunk(b"ICOP", b"(c) Label\0", true),
    ]
    .concat();
    let path = TempFile::new(
        "blocks",
        Container::Wav,
        &wav(&[(b"LIST", &info), (b"ID3 ", &id3)]),
    );
    set_title(&path, "New");
    set_title(&path, "Newer");
    assert_eq!(links_at(&path), links_in(&frames));
    let after = audio_at(&path);
    assert!(after.windows(9).any(|window| window == b"(c) Label"));
}

/// Writing one file after another: each keeps its own links and gets none of
/// the other's.
#[test]
fn the_links_of_one_file_do_not_reach_another() {
    let _preferences = Preferences::take();
    let first = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", "https://example.com/first/1"),
        link("Shop", "https://example.com/first/2"),
    ];
    let second = [
        latin1_text(b"TIT2", "Old"),
        link("Shop", "https://example.com/second/1"),
        link("Shop", "https://example.com/second/2"),
    ];
    let build = |name: &str, frames: &[Frame]| {
        TempFile::new(
            name,
            Container::Mp3,
            &Container::Mp3.with_tag(&tag(4, Layout::Plain, frames)),
        )
    };
    let (a, b) = (build("first", &first), build("second", &second));
    let c = build("none", &first[..1]);
    for path in [&a, &b, &c, &a, &c, &b] {
        set_title(path, "New");
    }
    assert_eq!(links_at(&a), links_in(&first));
    assert_eq!(links_at(&b), links_in(&second));
    assert_eq!(links_at(&c), Links::new());
}

/// What already worked: Latin-1 links with a description each, over every
/// operation.
#[test]
fn links_with_a_description_each_stay() {
    let _preferences = Preferences::take();
    set_legacy_code_page("windows-1251");
    let frames = [
        latin1_text(b"TIT2", "Old"),
        link("", "https://example.com/empty"),
        link("Shop", "https://example.com/shop"),
        link("Label", "https://example.com/label"),
    ];
    for container in CONTAINERS {
        for version in [3, 4] {
            let path = TempFile::new(
                "single",
                container,
                &container.with_tag(&tag(version, Layout::Plain, &frames)),
            );
            let check = |step: &str| {
                assert_eq!(
                    links_at(&path),
                    links_in(&frames),
                    "{container:?}, 2.{version}, {step}"
                );
            };
            set_title(&path, "New");
            check("an edit");
            TagEngine::write_covers(&path, &[cover(b"art")]).unwrap();
            check("a cover");
            TagEngine::set_id3v2_revision(&path, Id3v2Revision::V3).unwrap();
            check("2.3");
            TagEngine::set_id3v2_revision(&path, Id3v2Revision::V4).unwrap();
            check("2.4");
            TagEngine::id3v2_text_to_unicode(&path).unwrap();
            check("the conversion to Unicode");
            let mut file = TagEngine::read(&path).unwrap();
            file.tags.clear();
            TagEngine::write(&file).unwrap();
            check("a clear");
        }
    }
}
