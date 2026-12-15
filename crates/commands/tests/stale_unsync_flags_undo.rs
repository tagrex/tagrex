//! #1020 through the operations a person runs: undo of an operation on a tag
//! with unsynchronisation or data length flags, and undo of a removed tag, gives
//! back the same frames with the same data (criterion 4). What the operations
//! themselves leave is covered in `crates/core/tests/stale_unsync_flags.rs`,
//! whose fixtures and standard reader are repeated here. The write revision and
//! the code page are process-wide, so the tests take turns.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use base64::Engine as _;
use tagrex_commands::{App, CoverArtDto, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{Id3v2Revision, TagEngine, TagField};

static TURN: Mutex<()> = Mutex::new(());

struct Library {
    dir: PathBuf,
    app: App,
    write_v23: bool,
    code_page: bool,
    _turn: MutexGuard<'static, ()>,
}

impl Library {
    fn open(name: &str, code_page: bool) -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "tagrex-stale-unsync-undo-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::open(dir.clone(), &dir.join("journal.sqlite")).unwrap();
        let library = Self {
            dir,
            app,
            write_v23: false,
            code_page,
            _turn: turn,
        };
        library.set_up();
        library
    }

    fn set_up(&self) {
        self.app.apply_settings(&SettingsDto {
            legacy_code_page: if self.code_page { "windows-1251" } else { "" }.to_string(),
            id3_v23: self.write_v23,
            ..SettingsDto::default()
        });
    }

    fn write_v23(&mut self, v23: bool) {
        self.write_v23 = v23;
        self.set_up();
    }

    /// The same library in a new session, with only the journal on disk.
    fn restart(&mut self) {
        self.app = App::open(self.dir.clone(), &self.dir.join("journal.sqlite")).unwrap();
        self.set_up();
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        tagrex_core::model::set_legacy_code_page("");
        tagrex_core::model::set_write_id3v23(false);
        let _ = std::fs::remove_dir_all(&self.dir);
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Frame {
    id: String,
    body: Vec<u8>,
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
    let mut frames = Vec::new();
    while pos < content.len() && content[pos] != 0 {
        let header = content
            .get(pos..pos + 10)
            .ok_or("a frame header runs past the tag")?;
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
            .ok_or(format!("{id} runs past the tag"))?;
        if version == 3 {
            if format & 0xC0 != 0 {
                return Err(format!("{id} is compressed or encrypted"));
            }
            if format & 0x20 != 0 {
                body = &body[1..];
            }
            frames.push(Frame {
                id,
                body: body.to_vec(),
            });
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
            frames.push(Frame { id, body });
        }
        pos += 10 + size;
    }
    if content[pos.min(content.len())..].iter().any(|b| *b != 0) {
        return Err(format!("the tag goes on after its last frame, at {pos}"));
    }
    Ok(Some((version, frames)))
}

/// How Latin-1 text is read: as the standard says, or in a code page.
type Latin1 = fn(&[u8]) -> String;

fn as_latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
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

fn audio_at(path: &Path) -> Vec<u8> {
    split(&std::fs::read(path).unwrap()).unwrap().1
}

// Operations.

fn retitle(app: &App, path: &Path) -> Result<PlanDto, String> {
    app.preview_tag_edits(&[TagEditDto {
        path: path.to_string_lossy().into_owned(),
        field: TagField::Title.to_storage_key(),
        value: Some("New title".to_string()),
    }])
    .map_err(|why| why.to_string())
}

/// Apply what `preview` plans to one file of each type and layout, under both
/// write revisions, and undo it, half of the time in a new session. The undo
/// gives back a file that reads, with what a standard reader found in it before.
/// Only "Fix encoding" runs with a code page: with one, an undone edit writes
/// the old text back in Unicode (#698), which is a change of its own.
fn apply_and_undo(
    name: &str,
    code_page: bool,
    preview: impl Fn(&App, &Path) -> Result<PlanDto, String>,
) {
    let mut library = Library::open(name, code_page);
    let mut failed = Vec::new();
    for extension in EXTENSIONS {
        for (version, layout) in LAYOUTS {
            for write_v23 in [false, true] {
                let label =
                    format!("{extension}, 2.{version}, {layout:?}, writing 2.3: {write_v23}");
                library.write_v23(write_v23);
                let path = library.dir.join(format!("track.{extension}"));
                std::fs::write(
                    &path,
                    audio_file(extension, &tag(version, layout, &frames())),
                )
                .unwrap();
                let before = match contents(&path, as_latin1) {
                    Ok(said) => said,
                    Err(why) => {
                        failed.push(format!("{label}: the fixture is off: {why}"));
                        continue;
                    }
                };
                let audio = audio_at(&path);

                let outcome = preview(&library.app, &path)
                    .and_then(|plan| {
                        if plan.changes.len() != 1 {
                            return Err("nothing planned".to_string());
                        }
                        library
                            .app
                            .apply(&plan)
                            .map_err(|why| format!("apply: {why}"))
                    })
                    .and_then(|batch| {
                        if write_v23 {
                            library.restart();
                        }
                        library
                            .app
                            .undo(batch.id)
                            .map_err(|why| format!("undo: {why}"))
                    })
                    .and_then(|_| {
                        TagEngine::read(&path)
                            .map_err(|why| format!("the file does not read: {why}"))?;
                        let after = contents(&path, as_latin1)?;
                        if after != before {
                            let lost: Vec<_> =
                                before.iter().filter(|f| !after.contains(f)).collect();
                            let new: Vec<_> =
                                after.iter().filter(|f| !before.contains(f)).collect();
                            return Err(format!("lost {lost:?}, found instead {new:?}"));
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

#[test]
fn undo_of_an_edit_gives_back_the_same_frames() {
    apply_and_undo("edit", false, retitle);
}

#[test]
fn undo_of_a_new_cover_gives_back_the_same_frames() {
    let cover = CoverArtDto {
        mime: "image/jpeg".to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(jpeg_like(7)),
        kind: "front".to_string(),
        description: String::new(),
    };
    apply_and_undo("cover", false, |app, path| {
        app.preview_cover_embed(&[path.to_path_buf()], &cover)
            .map_err(|why| why.to_string())
    });
}

#[test]
fn undo_of_a_removed_cover_gives_back_the_same_frames() {
    apply_and_undo("no-cover", false, |app, path| {
        app.preview_cover_remove(&[path.to_path_buf()])
            .map_err(|why| why.to_string())
    });
}

#[test]
fn undo_of_a_revision_change_gives_back_the_same_frames() {
    apply_and_undo("revision", false, |app, path| {
        let to = match TagEngine::id3v2_revision(path).map_err(|why| why.to_string())? {
            Some(Id3v2Revision::V3) => "id3v24",
            _ => "id3v23",
        };
        app.preview_convert_tag_block(&[path.to_path_buf()], "id3v2", "id3v2", Some(to))
            .map_err(|why| why.to_string())
    });
}

#[test]
fn undo_of_fixed_encoding_gives_back_the_same_frames() {
    apply_and_undo("encoding", true, |app, path| {
        app.preview_fix_encoding(&[path.to_path_buf()])
            .map_err(|why| why.to_string())
    });
}

#[test]
fn undo_of_a_removed_tag_gives_back_the_same_frames() {
    apply_and_undo("remove", false, |app, path| {
        app.preview_remove_tag_block(&[path.to_path_buf()], "id3v2")
            .map_err(|why| why.to_string())
    });
}
