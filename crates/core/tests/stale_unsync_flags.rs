//! #1020: the tag library writes ID3v2 frames as plain data but kept the
//! unsynchronisation and data length flags the frames and the tag header had
//! in the file. A cover or a revision change then left a tag no reader could
//! make out, or one that lost the zero of each `FF 00` on the next read.
//!
//! The fixtures are built from bytes. What a write leaves is read from bytes
//! too, by the rules of the ID3v2.3 and ID3v2.4 standards: the flags decide how
//! each frame is decoded, and the frames are compared by what they say, not by
//! how they are stored. The write revision and the code page are process-wide,
//! so the tests take turns.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use tagrex_core::model::{
    set_legacy_code_page, set_write_id3v23, CoverArt, CoverKind, Id3v2Revision, TagBlockKind,
    TagEngine, TagField,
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
    fn new(name: &str, extension: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tagrex-stale-unsync-{}-{name}.{extension}",
            std::process::id()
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

const EXTENSIONS: [&str; 4] = ["mp3", "aac", "aiff", "wav"];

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

/// A short file of the type `extension` names, with `tag` as its ID3v2 tag.
fn audio_file(extension: &str, tag: &[u8]) -> Vec<u8> {
    let repeated = |header: &[u8], length: usize| {
        let mut frame = header.to_vec();
        frame.resize(length, 0);
        frame.repeat(20)
    };
    match extension {
        "mp3" => [tag, &repeated(&[0xFF, 0xFB, 0x90, 0x00], 417)].concat(),
        "aac" => {
            let header = [0xFF, 0xF1, 0x50, 0x80, 0x0C, 0x9F, 0xFC];
            [tag, &repeated(&header, 100)].concat()
        }
        "aiff" => {
            let mut comm = vec![0, 1];
            comm.extend_from_slice(&800u32.to_be_bytes());
            comm.extend_from_slice(&[0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
            let body = [
                b"AIFF".to_vec(),
                chunk(b"COMM", &comm, false),
                chunk(b"SSND", &[0; 808], false),
                chunk(b"ID3 ", tag, false),
            ];
            chunk(b"FORM", &body.concat(), false)
        }
        "wav" => {
            let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
            let body = [
                b"WAVE".to_vec(),
                chunk(b"fmt ", &format, true),
                chunk(b"data", &[128; 800], true),
                chunk(b"id3 ", tag, true),
            ];
            chunk(b"RIFF", &body.concat(), true)
        }
        other => panic!("no fixture for .{other}"),
    }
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

/// Where a tag says its data is unsynchronised, and how.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Layout {
    /// No flag anywhere: what works already.
    Plain,
    /// The flag in the tag header. In 2.3 the whole tag is unsynchronised; in
    /// 2.4 each frame body is, and the frames have no flag of their own.
    Header,
    /// 2.4: each frame flagged unsynchronised, the header not.
    Frames,
    /// 2.4: each frame flagged unsynchronised, with a data length indicator.
    FramesWithLength,
    /// 2.4: the flag in the header and on each frame.
    Both,
    /// 2.4: the flag in the header, and on each frame with a data length
    /// indicator.
    BothWithLength,
    /// 2.4: a data length indicator on each frame, no unsynchronisation.
    LengthOnly,
    /// 2.4: only the frames whose data needs it unsynchronised, with a data
    /// length indicator; the others plain.
    SomeFrames,
}

const LAYOUTS: [(u8, Layout); 10] = [
    (3, Layout::Plain),
    (3, Layout::Header),
    (4, Layout::Plain),
    (4, Layout::Header),
    (4, Layout::Frames),
    (4, Layout::FramesWithLength),
    (4, Layout::Both),
    (4, Layout::BothWithLength),
    (4, Layout::LengthOnly),
    (4, Layout::SomeFrames),
];

fn frame_bytes(version: u8, id: &[u8; 4], format: u8, body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&if version == 4 {
        syncsafe(body.len())
    } else {
        (body.len() as u32).to_be_bytes()
    });
    out.extend_from_slice(&[0, format]);
    out.extend_from_slice(body);
    out
}

/// An ID3v2 tag of the given minor version holding `frames`, laid out as
/// `layout` says, with some padding.
fn tag(version: u8, layout: Layout, frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    assert!(version == 4 || matches!(layout, Layout::Plain | Layout::Header));
    let mut content = Vec::new();
    for (id, body) in frames {
        let stretched = unsynchronise(body) != *body;
        let (format, unsync) = match layout {
            Layout::Plain => (0, false),
            Layout::Header => (0, version == 4),
            Layout::Frames | Layout::Both => (0x02, true),
            Layout::FramesWithLength | Layout::BothWithLength => (0x03, true),
            Layout::LengthOnly => (0x01, false),
            Layout::SomeFrames if stretched => (0x03, true),
            Layout::SomeFrames => (0, false),
        };
        let mut stored = Vec::new();
        if format & 0x01 != 0 {
            stored.extend(syncsafe(body.len()));
        }
        stored.extend(if unsync {
            unsynchronise(body)
        } else {
            body.clone()
        });
        content.extend(frame_bytes(version, id, format, &stored));
    }
    let header_flag = matches!(
        layout,
        Layout::Header | Layout::Both | Layout::BothWithLength
    );
    if version == 3 && header_flag {
        content = unsynchronise(&content);
    }
    content.extend([0; 32]);
    let mut out = vec![b'I', b'D', b'3', version, 0, 0];
    if header_flag {
        out[5] = 0x80;
    }
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend(content);
    out
}

/// Bytes that unsynchronisation has to stretch: `FF 00` and `FF E0`, and an
/// `FF` at the very end.
const STRETCHED: &[u8] = &[0xFF, 0x00, 0x01, 0xFF, 0xE0, 0x02, 0xFF, 0xFF, 0x00, 0xFF];

/// What a JPEG starts and ends with, with stuffed `FF 00` bytes between.
fn jpeg_like(mark: u8) -> Vec<u8> {
    let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    data.extend_from_slice(b"JFIF\0");
    data.extend([mark, 0xFF, 0x00, 0x7F, 0xFF, 0x00, 0xFF, 0xE0, mark]);
    data.extend([0xFF, 0xD9]);
    data
}

fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 text"))
        .collect()
}

fn utf16(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// "Кино" in cp1251 under a Latin-1 label, which the conversion rewrites.
const KINO: [u8; 4] = [0xCA, 0xE8, 0xED, 0xEE];

/// Text frames in Latin-1 and UTF-16, a picture, and binary frames, most of
/// them with bytes that unsynchronisation stretches.
fn frames() -> Vec<(&'static [u8; 4], Vec<u8>)> {
    vec![
        (b"TIT2", [&[0][..], &latin1("Old title ÿ")].concat()),
        (b"TPE1", [&[1][..], &utf16("Артист")].concat()),
        (b"TALB", [&[0][..], &KINO].concat()),
        (
            b"COMM",
            [&b"\0eng\0"[..], &latin1("Note ÿà and ÿ")].concat(),
        ),
        (b"TXXX", [&b"\0Key\0"[..], &latin1("ÿÿ")].concat()),
        (
            b"APIC",
            [&b"\0image/jpeg\0\x03Old\0"[..], &jpeg_like(1)].concat(),
        ),
        (b"PRIV", [&b"tagrex\0"[..], STRETCHED].concat()),
        (
            b"GEOB",
            [
                &b"\0application/octet-stream\0cues.bin\0Cues\0"[..],
                STRETCHED,
            ]
            .concat(),
        ),
        (b"POPM", b"dj@example.com\0\xFF\0\0\0\xFF".to_vec()),
        (
            b"UFID",
            [&b"https://example.com\0"[..], &[0xFF, 0xE0, 0xFF, 0x00]].concat(),
        ),
    ]
}

// Reading what is in a file, as the standards say.

/// The ID3v2 tag of `file` and, apart from it, everything else.
fn split(file: &[u8]) -> Result<(Option<Vec<u8>>, Vec<u8>), String> {
    let little = file.starts_with(b"RIFF");
    if !little && !file.starts_with(b"FORM") {
        if !file.starts_with(b"ID3") {
            return Ok((None, file.to_vec()));
        }
        let size = from_syncsafe(&file[6..10])?;
        let end = 10 + size + if file[5] & 0x10 != 0 { 10 } else { 0 };
        let (tag, audio) = file.split_at(end.min(file.len()));
        return Ok((Some(tag.to_vec()), audio.to_vec()));
    }
    let (mut tag, mut rest) = (None, Vec::new());
    let mut pos = 12;
    while pos + 8 <= file.len() {
        let size: [u8; 4] = file[pos + 4..pos + 8].try_into().unwrap();
        let size = if little {
            u32::from_le_bytes(size)
        } else {
            u32::from_be_bytes(size)
        } as usize;
        let body = file
            .get(pos + 8..pos + 8 + size)
            .ok_or("a chunk runs past the end of the file")?;
        if file[pos..pos + 4].eq_ignore_ascii_case(b"ID3 ") {
            if tag.replace(body.to_vec()).is_some() {
                return Err("two ID3v2 chunks".to_string());
            }
        } else {
            rest.extend_from_slice(&file[pos..pos + 4]);
            rest.extend_from_slice(body);
        }
        pos += 8 + size + size % 2;
    }
    Ok((tag.filter(|tag| !tag.is_empty()), rest))
}

fn from_syncsafe(bytes: &[u8]) -> Result<usize, String> {
    bytes.iter().try_fold(0, |size, byte| {
        if *byte < 0x80 {
            Ok(size << 7 | usize::from(*byte))
        } else {
            Err(format!("not a syncsafe number: {bytes:02X?}"))
        }
    })
}

/// Undo unsynchronisation, first checking that the data is what it says: no
/// `FF` before a byte of `E0` or more, which unsynchronised data cannot hold.
fn resynchronise(data: &[u8], what: &str) -> Result<Vec<u8>, String> {
    if let Some(at) = data
        .windows(2)
        .position(|pair| pair[0] == 0xFF && pair[1] >= 0xE0)
    {
        return Err(format!(
            "{what} is flagged unsynchronised but holds {:02X?} at {at}",
            &data[at..at + 2]
        ));
    }
    let mut out = Vec::new();
    let mut after_ff = false;
    for byte in data {
        if !(after_ff && *byte == 0) {
            out.push(*byte);
        }
        after_ff = *byte == 0xFF;
    }
    Ok(out)
}

/// One frame: its id, and its body as it was before the flags were applied.
/// For a chapter or a table of contents the body is what comes before its
/// sub-frames, and the sub-frames are read out the same way.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Frame {
    id: String,
    body: Vec<u8>,
    children: Vec<Frame>,
}

/// How long the part of a `CHAP` or `CTOC` body before its sub-frames is.
fn chapter_prefix(id: &str, body: &[u8]) -> Result<usize, String> {
    let element = body
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(format!("{id} has no element id"))?
        + 1;
    if id == "CHAP" {
        return Ok(element + 16);
    }
    let count = *body.get(element + 1).ok_or("CTOC has no entry count")? as usize;
    let mut pos = element + 2;
    for _ in 0..count {
        pos += body[pos..]
            .iter()
            .position(|byte| *byte == 0)
            .ok_or("CTOC has an unterminated entry")?
            + 1;
    }
    Ok(pos)
}

/// The revision and the frames of the ID3v2 tag in `file`, decoded by what the
/// flags of the tag and of each frame say. An error is what a reader that
/// follows the standard would stop at.
fn read_tag(file: &[u8]) -> Result<Option<(u8, Vec<Frame>)>, String> {
    let Some(tag) = split(file)?.0 else {
        return Ok(None);
    };
    if !tag.starts_with(b"ID3") || tag.len() < 10 {
        return Err("no ID3v2 header".to_string());
    }
    let (version, flags) = (tag[3], tag[5]);
    if version != 3 && version != 4 {
        return Err(format!("ID3v2.{version}"));
    }
    let size = from_syncsafe(&tag[6..10])?;
    let mut content = tag
        .get(10..10 + size)
        .ok_or("the tag runs past its end")?
        .to_vec();
    let tag_unsync = flags & 0x80 != 0;
    if version == 3 && tag_unsync {
        content = resynchronise(&content, "the tag")?;
    }
    let mut pos = 0;
    if flags & 0x40 != 0 {
        pos = if version == 3 {
            4 + u32::from_be_bytes(content[..4].try_into().unwrap()) as usize
        } else {
            from_syncsafe(&content[..4])?
        };
    }
    let frames = walk(version, tag_unsync, &content[pos..], "the tag")?;
    Ok(Some((version, frames)))
}

/// The frames in `content`, the frames of a tag or the sub-frames of a chapter.
/// `tag_unsync` is the flag of a 2.4 tag header, which only the frames of the
/// tag itself take: a sub-frame says for itself what was done to it.
fn walk(version: u8, tag_unsync: bool, content: &[u8], inside: &str) -> Result<Vec<Frame>, String> {
    let mut pos = 0;
    let mut frames = Vec::new();
    while pos < content.len() && content[pos] != 0 {
        let header = content
            .get(pos..pos + 10)
            .ok_or(format!("a frame header runs past {inside}"))?;
        let id = String::from_utf8_lossy(&header[..4]).into_owned();
        if !header[..4]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Err(format!("no frame id at {pos}: {:02X?}", &header[..4]));
        }
        let size = if version == 4 {
            from_syncsafe(&header[4..8])?
        } else {
            u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize
        };
        let format = header[9];
        let mut body = content
            .get(pos + 10..pos + 10 + size)
            .ok_or(format!("{id} runs past {inside}"))?;
        if version == 3 {
            if format & 0xC0 != 0 {
                return Err(format!("{id} is compressed or encrypted"));
            }
            if format & 0x20 != 0 {
                body = &body[1..];
            }
            frames.push(with_children(version, id, body.to_vec())?);
        } else {
            if format & 0x0C != 0 {
                return Err(format!("{id} is compressed or encrypted"));
            }
            if format & 0x40 != 0 {
                body = &body[1..];
            }
            let mut length = None;
            if format & 0x01 != 0 {
                let stated = body
                    .get(..4)
                    .ok_or(format!("{id} has no room for its data length"))?;
                length = Some(from_syncsafe(stated).map_err(|why| format!("{id}: {why}"))?);
                body = &body[4..];
            }
            let body = if format & 0x02 != 0 || tag_unsync {
                if body.last() == Some(&0xFF) {
                    return Err(format!("{id} is flagged unsynchronised but ends in FF"));
                }
                resynchronise(body, &id)?
            } else {
                body.to_vec()
            };
            if let Some(length) = length {
                if length != body.len() {
                    return Err(format!(
                        "{id} states a data length of {length} and holds {}",
                        body.len()
                    ));
                }
            }
            frames.push(with_children(version, id, body)?);
        }
        pos += 10 + size;
    }
    if content[pos.min(content.len())..].iter().any(|b| *b != 0) {
        return Err(format!("{inside} goes on after its last frame, at {pos}"));
    }
    Ok(frames)
}

/// A frame read out, with the sub-frames of a chapter read out too.
fn with_children(version: u8, id: String, body: Vec<u8>) -> Result<Frame, String> {
    if id != "CHAP" && id != "CTOC" {
        return Ok(Frame {
            id,
            body,
            children: Vec::new(),
        });
    }
    let prefix = chapter_prefix(&id, &body)?;
    let children = walk(version, false, &body[prefix..], &id)?;
    Ok(Frame {
        id,
        body: body[..prefix].to_vec(),
        children,
    })
}

/// How Latin-1 text is read: as the standard says, or in a code page.
type Latin1 = fn(&[u8]) -> String;

fn as_latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn as_cp1251(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1251.decode(bytes).0.into_owned()
}

/// One terminated string in `encoding`, and what follows it.
fn terminated(encoding: u8, data: &[u8], latin1: Latin1) -> Result<(String, &[u8]), String> {
    let wide = encoding == 1 || encoding == 2;
    let end = if wide {
        data.as_chunks::<2>()
            .0
            .iter()
            .position(|unit| *unit == [0, 0])
            .map(|units| units * 2)
    } else {
        data.iter().position(|byte| *byte == 0)
    };
    let (text, rest) = match end {
        Some(end) => (&data[..end], &data[end + if wide { 2 } else { 1 }..]),
        None => (data, &data[data.len()..]),
    };
    Ok((decode(encoding, text, latin1)?, rest))
}

fn decode(encoding: u8, text: &[u8], latin1: Latin1) -> Result<String, String> {
    let units = |text: &[u8], little: bool| -> Vec<u16> {
        text.as_chunks::<2>()
            .0
            .iter()
            .map(|unit| {
                if little {
                    u16::from_le_bytes(*unit)
                } else {
                    u16::from_be_bytes(*unit)
                }
            })
            .collect()
    };
    let wide = |units: Vec<u16>| String::from_utf16(&units).map_err(|why| why.to_string());
    match encoding {
        0 => Ok(latin1(text)),
        1 => match text {
            [] => Ok(String::new()),
            [0xFF, 0xFE, rest @ ..] => wide(units(rest, true)),
            [0xFE, 0xFF, rest @ ..] => wide(units(rest, false)),
            other => Err(format!("UTF-16 with no byte order mark: {other:02X?}")),
        },
        2 => wide(units(text, false)),
        3 => String::from_utf8(text.to_vec()).map_err(|why| why.to_string()),
        other => Err(format!("text encoding {other}")),
    }
}

/// What one frame says: its id, and its parts.
type Said = (String, Vec<Vec<u8>>);

/// What a frame says, independent of how it is stored: its texts decoded, its
/// binary data as it is. Two frames that say the same are equal here.
fn meaning(frame: &Frame, latin1: Latin1) -> Result<Said, String> {
    let body = &frame.body[..];
    let text = |s: String| s.into_bytes();
    let parts = match frame.id.as_str() {
        "TXXX" => {
            let (description, rest) = terminated(body[0], &body[1..], latin1)?;
            let (value, _) = terminated(body[0], rest, latin1)?;
            vec![text(description), text(value)]
        }
        id if id.starts_with('T') => {
            let (value, _) = terminated(body[0], &body[1..], latin1)?;
            vec![text(value)]
        }
        "COMM" => {
            let language = body[1..4].to_vec();
            let (description, rest) = terminated(body[0], &body[4..], latin1)?;
            let (value, _) = terminated(body[0], rest, latin1)?;
            vec![language, text(description), text(value)]
        }
        "APIC" => {
            let (mime, rest) = terminated(0, &body[1..], as_latin1)?;
            let kind = rest[0];
            let (description, data) = terminated(body[0], &rest[1..], latin1)?;
            vec![text(mime), vec![kind], text(description), data.to_vec()]
        }
        "GEOB" => {
            let (mime, rest) = terminated(0, &body[1..], as_latin1)?;
            let (file_name, rest) = terminated(body[0], rest, latin1)?;
            let (description, data) = terminated(body[0], rest, latin1)?;
            vec![
                text(mime),
                text(file_name),
                text(description),
                data.to_vec(),
            ]
        }
        "CHAP" | "CTOC" => {
            let mut said = frame
                .children
                .iter()
                .map(|child| meaning(child, latin1))
                .collect::<Result<Vec<_>, _>>()?;
            said.sort();
            let mut parts = vec![body.to_vec()];
            parts.extend(said.iter().map(|child| format!("{child:?}").into_bytes()));
            parts
        }
        _ => vec![body.to_vec()],
    };
    Ok((frame.id.clone(), parts))
}

/// Everything the tag at `path` says, sorted, so that the order of the frames
/// does not count. An error is anything a standard reader would fail on.
fn contents(path: &Path, latin1: Latin1) -> Result<Vec<Said>, String> {
    let (_, frames) = read_tag(&std::fs::read(path).unwrap())?.ok_or("no ID3v2 tag")?;
    let mut said = frames
        .iter()
        .map(|frame| meaning(frame, latin1))
        .collect::<Result<Vec<_>, _>>()?;
    said.sort();
    Ok(said)
}

fn revision_at(path: &Path) -> Result<u8, String> {
    Ok(read_tag(&std::fs::read(path).unwrap())?
        .ok_or("no ID3v2 tag")?
        .0)
}

fn audio_at(path: &Path) -> Vec<u8> {
    split(&std::fs::read(path).unwrap()).unwrap().1
}

// Operations.

fn set_title(path: &Path, title: &str) -> Result<(), String> {
    let mut file = TagEngine::read(path).map_err(|why| format!("read before the edit: {why}"))?;
    file.tags.insert(TagField::Title, title.to_string());
    TagEngine::write(&file).map_err(|why| format!("the edit: {why}"))
}

fn jpeg_cover(mark: u8) -> CoverArt {
    CoverArt {
        mime: "image/jpeg".to_string(),
        data: jpeg_like(mark),
        kind: CoverKind::Front,
        description: String::new(),
    }
}

/// What a picture frame for `cover` says.
fn picture(cover: &CoverArt) -> Said {
    (
        "APIC".to_string(),
        vec![
            cover.mime.clone().into_bytes(),
            vec![3],
            Vec::new(),
            cover.data.clone(),
        ],
    )
}

/// Criterion 1: the file reads, through the app, with the title expected.
fn reads(path: &Path, title: &str) -> Result<(), String> {
    let file = TagEngine::read(path).map_err(|why| format!("the file does not read: {why}"))?;
    let read = file.tags.get(&TagField::Title).map(String::as_str);
    if read != Some(title) {
        return Err(format!("the title reads as {read:?}"));
    }
    TagEngine::read_covers(path).map_err(|why| format!("the covers do not read: {why}"))?;
    Ok(())
}

/// Run `operation` on one file of each type and layout, under both write
/// revisions, and check it: the file reads (criterion 1), and a standard reader
/// finds what `expect` makes of what it found before (criterion 2), the audio
/// unchanged. Every case that fails is named, not only the first.
fn check_every_layout(
    name: &str,
    code_page: bool,
    operation: impl Fn(&Path) -> Result<(), String>,
    expect: impl Fn(&mut Vec<Said>),
    title: &str,
    revision: impl Fn(u8, bool) -> u8,
) {
    let _preferences = Preferences::take();
    let latin1: Latin1 = if code_page { as_cp1251 } else { as_latin1 };
    let mut failed = Vec::new();
    for extension in EXTENSIONS {
        for (version, layout) in LAYOUTS {
            for write_v23 in [false, true] {
                let label =
                    format!("{extension}, 2.{version}, {layout:?}, writing 2.3: {write_v23}");
                let path = TempFile::new(
                    name,
                    extension,
                    &audio_file(extension, &tag(version, layout, &frames())),
                );
                set_legacy_code_page(if code_page { "windows-1251" } else { "" });
                set_write_id3v23(write_v23);
                let fixture = reads(
                    &path,
                    if code_page {
                        "Old title я"
                    } else {
                        "Old title ÿ"
                    },
                )
                .and_then(|()| contents(&path, latin1));
                let mut expected = match fixture {
                    Ok(said) => said,
                    Err(why) => {
                        failed.push(format!("{label}: the fixture is off: {why}"));
                        continue;
                    }
                };
                expect(&mut expected);
                expected.sort();
                let audio = audio_at(&path);

                let outcome = operation(&path)
                    .and_then(|()| reads(&path, title))
                    .and_then(|()| {
                        let said = contents(&path, latin1)?;
                        if said != expected {
                            let lost: Vec<_> =
                                expected.iter().filter(|f| !said.contains(f)).collect();
                            let new: Vec<_> =
                                said.iter().filter(|f| !expected.contains(f)).collect();
                            return Err(format!("lost {lost:?}, found instead {new:?}"));
                        }
                        let wanted = revision(version, write_v23);
                        let got = revision_at(&path)?;
                        if got != wanted {
                            return Err(format!("ID3v2.{got}, not 2.{wanted}"));
                        }
                        if audio_at(&path) != audio {
                            return Err("the audio changed".to_string());
                        }
                        Ok(())
                    });
                if let Err(why) = outcome {
                    failed.push(format!("{label}: {why}"));
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The revision an ordinary write leaves: the one the app is set to.
fn as_set(_: u8, write_v23: bool) -> u8 {
    if write_v23 {
        3
    } else {
        4
    }
}

fn with_title(said: &mut [Said], title: &str) {
    for (id, parts) in said.iter_mut() {
        if id == "TIT2" {
            *parts = vec![title.as_bytes().to_vec()];
        }
    }
}

/// An edit of a text field: what #348 already does for the frames, here for
/// every layout, the flag in the header included.
#[test]
fn an_edit_leaves_flags_that_agree_with_the_data() {
    check_every_layout(
        "edit",
        false,
        |path| set_title(path, "New title ÿ"),
        |said| with_title(said, "New title ÿ"),
        "New title ÿ",
        as_set,
    );
}

/// A new cover, with `FF 00` and `FF E0` in it.
#[test]
fn a_new_cover_leaves_flags_that_agree_with_the_data() {
    check_every_layout(
        "new-cover",
        false,
        |path| TagEngine::write_covers(path, &[jpeg_cover(7)]).map_err(|why| why.to_string()),
        |said| {
            said.retain(|(id, _)| id != "APIC");
            said.push(picture(&jpeg_cover(7)));
        },
        "Old title ÿ",
        as_set,
    );
}

/// Two covers in place of one.
#[test]
fn replaced_covers_leave_flags_that_agree_with_the_data() {
    let covers = [jpeg_cover(8), jpeg_cover(9)];
    check_every_layout(
        "two-covers",
        false,
        |path| TagEngine::write_covers(path, &covers).map_err(|why| why.to_string()),
        |said| {
            said.retain(|(id, _)| id != "APIC");
            said.extend(covers.iter().map(picture));
        },
        "Old title ÿ",
        as_set,
    );
}

/// The cover removed: the rest of the tag still has to read.
#[test]
fn a_removed_cover_leaves_flags_that_agree_with_the_data() {
    check_every_layout(
        "no-cover",
        false,
        |path| TagEngine::write_covers(path, &[]).map_err(|why| why.to_string()),
        |said| said.retain(|(id, _)| id != "APIC"),
        "Old title ÿ",
        as_set,
    );
}

#[test]
fn a_switch_to_v24_leaves_flags_that_agree_with_the_data() {
    check_every_layout(
        "to-v24",
        false,
        |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V4)
                .map(|_| ())
                .map_err(|why| why.to_string())
        },
        |_| {},
        "Old title ÿ",
        |_, _| 4,
    );
}

#[test]
fn a_switch_to_v23_leaves_flags_that_agree_with_the_data() {
    check_every_layout(
        "to-v23",
        false,
        |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V3)
                .map(|_| ())
                .map_err(|why| why.to_string())
        },
        |_| {},
        "Old title ÿ",
        |_, _| 3,
    );
}

/// The conversion of the text to Unicode. Read in the code page, the text says
/// what it said before; read as the standard says, the album is "Кино" now.
#[test]
fn a_conversion_to_unicode_leaves_flags_that_agree_with_the_data() {
    check_every_layout(
        "unicode",
        true,
        |path| match TagEngine::id3v2_text_to_unicode(path) {
            Ok(true) => {
                let album = TagEngine::read_block(path, TagBlockKind::Id3v2)
                    .map_err(|why| why.to_string())?
                    .and_then(|block| block.tags.get(&TagField::Album).cloned());
                match album.as_deref() {
                    Some("Кино") => Ok(()),
                    other => Err(format!("the album reads as {other:?}")),
                }
            }
            Ok(false) => Err("nothing to convert".to_string()),
            Err(why) => Err(why.to_string()),
        },
        |_| {},
        "Old title я",
        |version, _| version,
    );
}

/// Criterion 5: a cover the app writes reads back byte for byte, through the app
/// and as the standard says, after every edit that follows.
#[test]
fn a_written_cover_reads_back_byte_for_byte_after_more_edits() {
    let _preferences = Preferences::take();
    let cover = jpeg_cover(5);
    let mut failed = Vec::new();
    for extension in EXTENSIONS {
        for (version, layout) in LAYOUTS {
            for write_v23 in [false, true] {
                let label =
                    format!("{extension}, 2.{version}, {layout:?}, writing 2.3: {write_v23}");
                let path = TempFile::new(
                    "cover-bytes",
                    extension,
                    &audio_file(extension, &tag(version, layout, &frames())),
                );
                set_write_id3v23(write_v23);
                type Step<'a> = (&'a str, Box<dyn Fn() -> Result<(), String> + 'a>);
                let steps: [Step; 6] = [
                    (
                        "the cover",
                        Box::new(|| {
                            TagEngine::write_covers(&path, std::slice::from_ref(&cover))
                                .map_err(|why| why.to_string())
                        }),
                    ),
                    ("an edit", Box::new(|| set_title(&path, "One"))),
                    ("another edit", Box::new(|| set_title(&path, "Two"))),
                    (
                        "2.3",
                        Box::new(|| {
                            TagEngine::set_id3v2_revision(&path, Id3v2Revision::V3)
                                .map(|_| ())
                                .map_err(|why| why.to_string())
                        }),
                    ),
                    (
                        "2.4",
                        Box::new(|| {
                            TagEngine::set_id3v2_revision(&path, Id3v2Revision::V4)
                                .map(|_| ())
                                .map_err(|why| why.to_string())
                        }),
                    ),
                    ("a last edit", Box::new(|| set_title(&path, "Three"))),
                ];
                for (step, run) in steps {
                    let outcome = run().and_then(|()| {
                        let read = TagEngine::read_covers(&path).map_err(|why| why.to_string())?;
                        if read.len() != 1 || read[0].data != cover.data {
                            return Err(format!(
                                "the app reads {:02X?}",
                                read.iter().map(|c| &c.data).collect::<Vec<_>>()
                            ));
                        }
                        let said = contents(&path, as_latin1)?;
                        let pictures: Vec<_> = said.iter().filter(|(id, _)| id == "APIC").collect();
                        if pictures != [&picture(&cover)] {
                            return Err(format!("the tag holds {pictures:02X?}"));
                        }
                        Ok(())
                    });
                    if let Err(why) = outcome {
                        failed.push(format!("{label}, after {step}: {why}"));
                        break;
                    }
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

// Chapters: the sub-frames of `CHAP` and `CTOC` frames have flags of their own.

/// Where a tag with chapters says its data is unsynchronised: the minor
/// version, the flags of each sub-frame (`0x02` unsynchronised, `0x01` with a
/// data length indicator), and whether the 2.3 tag as a whole is.
const CHAPTER_LAYOUTS: [(u8, u8, bool); 6] = [
    (3, 0, false),
    (3, 0, true),
    (4, 0, false),
    (4, 0x02, false),
    (4, 0x01, false),
    (4, 0x03, false),
];

/// A sub-frame with the flags `format` gives it, and its data laid out so.
fn sub_frame(version: u8, id: &[u8; 4], format: u8, body: &[u8]) -> Vec<u8> {
    let mut stored = Vec::new();
    if format & 0x01 != 0 {
        stored.extend(syncsafe(body.len()));
    }
    stored.extend(if format & 0x02 != 0 {
        unsynchronise(body)
    } else {
        body.to_vec()
    });
    frame_bytes(version, id, format, &stored)
}

/// The sub-frames of the chapter, and of the table of contents: a title that
/// ends in `FF`, and binary data with `FF 00` and `FF E0`.
fn chapter_sub_frames() -> [(&'static [u8; 4], Vec<u8>); 2] {
    [
        (b"TIT2", [&[0][..], &latin1("Chapter ÿ")].concat()),
        (b"PRIV", [&b"chapter\0"[..], STRETCHED].concat()),
    ]
}

fn contents_sub_frames() -> [(&'static [u8; 4], Vec<u8>); 2] {
    [
        (b"TIT2", [&[0][..], &latin1("Contents ÿà")].concat()),
        (b"PRIV", [&b"contents\0"[..], STRETCHED].concat()),
    ]
}

/// A tag with a title, an album, a cover, one chapter and a table of contents.
fn chapter_tag(version: u8, format: u8, whole_tag: bool) -> Vec<u8> {
    let subs = |frames: &[(&[u8; 4], Vec<u8>)]| -> Vec<u8> {
        frames
            .iter()
            .flat_map(|(id, body)| sub_frame(version, id, format, body))
            .collect()
    };
    let mut chapter = b"ch1\0".to_vec();
    // Start and end times, then the offsets left unset, as `FF FF FF FF`.
    chapter.extend([0, 0, 0, 0, 0, 0, 0x03, 0xE8]);
    chapter.extend([0xFF; 8]);
    chapter.extend(subs(&chapter_sub_frames()));
    // A top-level, ordered table with the one chapter in it.
    let mut contents = b"toc\0\x03\x01ch1\0".to_vec();
    contents.extend(subs(&contents_sub_frames()));
    let top: [(&[u8; 4], Vec<u8>); 5] = [
        (b"TIT2", [&[0][..], &latin1("Old title ÿ")].concat()),
        (b"TALB", [&[0][..], &KINO].concat()),
        (
            b"APIC",
            [&b"\0image/jpeg\0\x03Old\0"[..], &jpeg_like(1)].concat(),
        ),
        (b"CTOC", contents),
        (b"CHAP", chapter),
    ];
    let layout = if whole_tag {
        Layout::Header
    } else {
        Layout::Plain
    };
    tag(version, layout, &top)
}

/// What the chapter frames of the tag at `path` say, read strictly: the whole
/// tag has to read for this to answer.
fn chapters_at(path: &Path, latin1: Latin1) -> Result<Vec<Said>, String> {
    let said = contents(path, latin1)?;
    Ok(said
        .into_iter()
        .filter(|(id, _)| id == "CHAP" || id == "CTOC")
        .collect())
}

/// Run `operation`, then one more edit, on a file of each type and chapter
/// layout under both write revisions. After each: the file reads, the whole tag
/// reads as the standard says, and the chapters say what they said before.
fn check_chapters(
    name: &str,
    code_page: bool,
    operation: impl Fn(&Path) -> Result<(), String>,
    title: &str,
) {
    let _preferences = Preferences::take();
    let latin1: Latin1 = if code_page { as_cp1251 } else { as_latin1 };
    let mut failed = Vec::new();
    for extension in EXTENSIONS {
        for (version, format, whole_tag) in CHAPTER_LAYOUTS {
            for write_v23 in [false, true] {
                let label = format!(
                    "{extension}, 2.{version}, sub-frames {format:#04X}, whole tag \
                     unsynchronised: {whole_tag}, writing 2.3: {write_v23}"
                );
                let path = TempFile::new(
                    name,
                    extension,
                    &audio_file(extension, &chapter_tag(version, format, whole_tag)),
                );
                set_legacy_code_page(if code_page { "windows-1251" } else { "" });
                set_write_id3v23(write_v23);
                let original = if code_page {
                    "Old title я"
                } else {
                    "Old title ÿ"
                };
                let before = match reads(&path, original).and_then(|()| chapters_at(&path, latin1))
                {
                    Ok(said) if said.len() == 2 => said,
                    Ok(said) => {
                        failed.push(format!("{label}: the fixture is off: {said:?}"));
                        continue;
                    }
                    Err(why) => {
                        failed.push(format!("{label}: the fixture is off: {why}"));
                        continue;
                    }
                };
                let check = |step: &str, title: &str| -> Result<(), String> {
                    reads(&path, title).map_err(|why| format!("after {step}: {why}"))?;
                    let after =
                        chapters_at(&path, latin1).map_err(|why| format!("after {step}: {why}"))?;
                    if after != before {
                        return Err(format!("after {step}: the chapters read as {after:?}"));
                    }
                    Ok(())
                };
                let outcome = operation(&path)
                    .and_then(|()| check(name, title))
                    .and_then(|()| set_title(&path, "Second ÿ"))
                    .and_then(|()| check("a second edit", "Second ÿ"));
                if let Err(why) = outcome {
                    failed.push(format!("{label}: {why}"));
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

#[test]
fn an_edit_leaves_the_chapters_readable_and_whole() {
    check_chapters(
        "chapters-edit",
        false,
        |path| set_title(path, "New title ÿ"),
        "New title ÿ",
    );
}

#[test]
fn a_cover_change_leaves_the_chapters_readable_and_whole() {
    check_chapters(
        "chapters-cover",
        false,
        |path| TagEngine::write_covers(path, &[jpeg_cover(7)]).map_err(|why| why.to_string()),
        "Old title ÿ",
    );
}

#[test]
fn a_switch_to_v24_leaves_the_chapters_readable_and_whole() {
    check_chapters(
        "chapters-to-v24",
        false,
        |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V4)
                .map(|_| ())
                .map_err(|why| why.to_string())
        },
        "Old title ÿ",
    );
}

#[test]
fn a_switch_to_v23_leaves_the_chapters_readable_and_whole() {
    check_chapters(
        "chapters-to-v23",
        false,
        |path| {
            TagEngine::set_id3v2_revision(path, Id3v2Revision::V3)
                .map(|_| ())
                .map_err(|why| why.to_string())
        },
        "Old title ÿ",
    );
}

/// Read in the code page before and after, so the chapter text compares alike
/// whether the conversion rewrote it or not.
#[test]
fn a_conversion_to_unicode_leaves_the_chapters_readable_and_whole() {
    check_chapters(
        "chapters-unicode",
        true,
        |path| match TagEngine::id3v2_text_to_unicode(path) {
            Ok(true) => Ok(()),
            Ok(false) => Err("nothing to convert".to_string()),
            Err(why) => Err(why.to_string()),
        },
        "Old title я",
    );
}
