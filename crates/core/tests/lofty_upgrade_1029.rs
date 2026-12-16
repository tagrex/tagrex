//! #1029: the upgrade of the tag library from 0.25.5 to 0.26.0 must not change
//! what TagRex shows or writes.
//!
//! The new release changes how some files are read and written: an ID3v2 tag
//! behind junk is looked for in every format, a 2.3 `TYER` holding a full date
//! is kept, a `WXXX` URL is written in ISO-8859-1, Lyrics3 blocks are read as
//! tags, AIFF `COMT` chunks are no longer converted, and an Ogg save no longer
//! adds an `ENCODER` comment. Each test here holds one acceptance criterion of
//! the issue (2 to 7, 10 to 12) and passes on 0.25.5.
//!
//! The fixtures are built from bytes by the rules of the formats (ID3v1,
//! ID3v2.3 and 2.4 with the Chapter Frame Addendum, Lyrics3 v1 and v2, AIFF,
//! RIFF/WAVE, Ogg with Vorbis and Opus, FLAC, APEv2), and what a write leaves
//! is read back from bytes by the same rules. The ID3v2 write revision is
//! process-wide, so the tests take turns.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use tagrex_core::journal::VecJournal;
use tagrex_core::model::{
    set_legacy_code_page, set_write_id3v23, AudioFormat, TagBlockKind, TagEngine, TagField,
    TrackFile,
};
use tagrex_core::plan::{BlockChange, ChangePlan, Executor, FieldChange, FileChange};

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

/// A fixture on disk, removed when the test is done with it.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, extension: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tagrex-lofty-upgrade-1029-{}-{}-{name}.{extension}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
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

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

fn custom(name: &str) -> TagField {
    TagField::Custom(name.to_string())
}

fn map(pairs: &[(TagField, &str)]) -> BTreeMap<TagField, String> {
    pairs
        .iter()
        .map(|(field, value)| (field.clone(), value.to_string()))
        .collect()
}

/// Read `path`, set `edits` on top of what it shows, and write it back, the
/// way an edit in the table does.
fn edit(path: &Path, edits: &[(TagField, &str)]) {
    let mut file = TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{}: the file does not read: {err}", path.display()));
    for (field, value) in edits {
        file.tags.insert(field.clone(), value.to_string());
    }
    TagEngine::write(&file)
        .unwrap_or_else(|err| panic!("{}: the write failed: {err}", path.display()));
}

// Audio.

/// Twenty silent MPEG-1 Layer III frames (128 kbps, 44.1 kHz).
fn mpeg_audio() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat(20)
}

fn iff_chunk(id: &[u8; 4], body: &[u8], little: bool) -> Vec<u8> {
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

/// The `SSND` body of [`aiff`]: offset, block size and 800 8-bit samples.
fn aiff_sound() -> Vec<u8> {
    (0..808u32)
        .map(|i| if i < 8 { 0 } else { (i * 7) as u8 })
        .collect()
}

/// An AIFF (8 kHz mono 8-bit) with `extra` chunks after its audio.
fn aiff(extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut comm = vec![0, 1];
    comm.extend_from_slice(&800u32.to_be_bytes());
    comm.extend_from_slice(&[0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
    let mut body = b"AIFF".to_vec();
    body.extend(iff_chunk(b"COMM", &comm, false));
    body.extend(iff_chunk(b"SSND", &aiff_sound(), false));
    for (id, content) in extra {
        body.extend(iff_chunk(id, content, false));
    }
    iff_chunk(b"FORM", &body, false)
}

/// The `data` body of [`wav`]: 800 8-bit samples.
fn wav_samples() -> Vec<u8> {
    (0..800u32).map(|i| (i * 3) as u8).collect()
}

/// A WAV (8 kHz mono 8-bit) with `extra` chunks after its audio.
fn wav(extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0u8];
    let mut body = b"WAVE".to_vec();
    body.extend(iff_chunk(b"fmt ", &format, true));
    body.extend(iff_chunk(b"data", &wav_samples(), true));
    for (id, content) in extra {
        body.extend(iff_chunk(id, content, true));
    }
    iff_chunk(b"RIFF", &body, true)
}

/// The chunks of an AIFF or a WAV, in file order.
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
        let end = (pos + 8 + size).min(file.len());
        out.push((
            file[pos..pos + 4].try_into().unwrap(),
            file[pos + 8..end].to_vec(),
        ));
        pos += 8 + size + size % 2;
    }
    out
}

fn chunk_bodies(file: &[u8], id: &[u8; 4]) -> Vec<Vec<u8>> {
    chunks(file)
        .into_iter()
        .filter(|(own, _)| own == id)
        .map(|(_, body)| body)
        .collect()
}

// ID3v2, by the ID3v2.3 and ID3v2.4 standards and the Chapter Frame Addendum.

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

fn from_syncsafe(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .fold(0, |size, byte| size << 7 | usize::from(*byte & 0x7F))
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

/// A text frame body in ISO-8859-1.
fn latin1(text: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend(
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 text")),
    );
    out
}

/// UTF-16 with a little-endian byte order mark, unterminated.
fn utf16(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// A text frame body in UTF-16 with a byte order mark (encoding 1).
fn utf16_text(text: &str) -> Vec<u8> {
    [vec![1], utf16(text)].concat()
}

/// A `WXXX` body: the description in ISO-8859-1 when it fits, in UTF-16 when
/// not, and the URL in ISO-8859-1 as the standard has it.
fn link_body(description: &str, url: &str) -> Vec<u8> {
    let mut out;
    if description.chars().all(|c| u32::from(c) < 0x100) {
        out = latin1(description);
        out.push(0);
    } else {
        out = utf16_text(description);
        out.extend([0, 0]);
    }
    out.extend_from_slice(url.as_bytes());
    out
}

#[derive(Debug, Clone, PartialEq)]
struct Frame {
    id: String,
    body: Vec<u8>,
}

fn resynchronise(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut after_ff = false;
    for byte in data {
        if !(after_ff && *byte == 0) {
            out.push(*byte);
        }
        after_ff = *byte == 0xFF;
    }
    out
}

/// The frames in `content` of a tag of the minor `version`, each body as it
/// was before unsynchronisation, grouping and the data length indicator.
fn parse_frames(version: u8, tag_unsync: bool, content: &[u8]) -> Vec<Frame> {
    let mut frames = Vec::new();
    let mut pos = 0;
    while pos + 10 <= content.len() && content[pos] != 0 {
        let id = String::from_utf8_lossy(&content[pos..pos + 4]).to_string();
        let size = if version == 4 {
            from_syncsafe(&content[pos + 4..pos + 8])
        } else {
            u32::from_be_bytes(content[pos + 4..pos + 8].try_into().unwrap()) as usize
        };
        let format = content[pos + 9];
        let end = pos + 10 + size;
        assert!(end <= content.len(), "frame {id} runs past its tag");
        let mut body = &content[pos + 10..end];
        let (packed, grouped) = if version == 3 {
            (0xC0, 0x20)
        } else {
            (0x0C, 0x40)
        };
        assert_eq!(format & packed, 0, "frame {id} is compressed or encrypted");
        if format & grouped != 0 {
            body = &body[1..];
        }
        let mut body = body.to_vec();
        if version == 4 {
            if format & 0x01 != 0 {
                body.drain(..4);
            }
            if format & 0x02 != 0 || tag_unsync {
                body = resynchronise(&body);
            }
        }
        frames.push(Frame { id, body });
        pos = end;
    }
    frames
}

/// The ID3v2 tag of `file`: at its start, or in the `ID3 `/`id3 ` chunk of an
/// AIFF or a WAV.
fn id3_tag_of(file: &[u8]) -> Option<Vec<u8>> {
    if file.starts_with(b"FORM") || file.starts_with(b"RIFF") {
        let mut tags: Vec<Vec<u8>> = chunks(file)
            .into_iter()
            .filter(|(id, _)| id.eq_ignore_ascii_case(b"ID3 "))
            .map(|(_, body)| body)
            .collect();
        assert!(tags.len() <= 1, "{} ID3v2 chunks", tags.len());
        return tags.pop();
    }
    if !file.starts_with(b"ID3") {
        return None;
    }
    let size = from_syncsafe(&file[6..10]);
    Some(file[..10 + size].to_vec())
}

/// The version and the frames of `file`'s ID3v2 tag.
fn frames_of(file: &[u8]) -> (u8, Vec<Frame>) {
    let tag = id3_tag_of(file).expect("an ID3v2 tag");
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
    let tag_unsync = version == 4 && flags & 0x80 != 0;
    (version, parse_frames(version, tag_unsync, &content))
}

/// Text up to a terminator of `encoding`, and the bytes after it.
fn split_terminated(encoding: u8, bytes: &[u8]) -> (Vec<u8>, &[u8]) {
    if encoding == 1 || encoding == 2 {
        let mut at = 0;
        while at + 1 < bytes.len() {
            if bytes[at] == 0 && bytes[at + 1] == 0 {
                return (bytes[..at].to_vec(), &bytes[at + 2..]);
            }
            at += 2;
        }
        (bytes.to_vec(), &[])
    } else {
        match bytes.iter().position(|b| *b == 0) {
            Some(at) => (bytes[..at].to_vec(), &bytes[at + 1..]),
            None => (bytes.to_vec(), &[]),
        }
    }
}

fn decode(encoding: u8, bytes: &[u8]) -> String {
    match encoding {
        0 => bytes.iter().map(|b| char::from(*b)).collect(),
        1 | 2 => {
            let (little, rest) = match bytes {
                [0xFF, 0xFE, rest @ ..] => (true, rest),
                [0xFE, 0xFF, rest @ ..] => (false, rest),
                rest => (false, rest),
            };
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    if little {
                        u16::from_le_bytes(*pair)
                    } else {
                        u16::from_be_bytes(*pair)
                    }
                })
                .collect();
            String::from_utf16(&units).expect("UTF-16")
        }
        3 => String::from_utf8(bytes.to_vec()).expect("UTF-8"),
        other => panic!("text encoding {other}"),
    }
}

/// A `WXXX` body as its description and URL. The URL has to be ISO-8859-1,
/// which for these ASCII URLs means its plain bytes.
fn read_link(body: &[u8]) -> (String, String) {
    let encoding = body[0];
    let (description, url) = split_terminated(encoding, &body[1..]);
    let url: Vec<u8> = url
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .collect::<Vec<u8>>();
    let url = String::from_utf8(url).unwrap_or_else(|_| {
        panic!("a link URL is not ISO-8859-1 ASCII: {body:02X?}");
    });
    (decode(encoding, &description), url)
}

fn links(frames: &[Frame]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = frames
        .iter()
        .filter(|frame| frame.id == "WXXX")
        .map(|frame| read_link(&frame.body))
        .collect();
    out.sort();
    out
}

/// A `CHAP` or `CTOC` body split into the part before its sub-frames and the
/// sub-frames.
fn chapter_parts(version: u8, frame: &Frame) -> (Vec<u8>, Vec<Frame>) {
    let id_end = frame.body.iter().position(|b| *b == 0).unwrap() + 1;
    let head_end = if frame.id == "CHAP" {
        id_end + 16
    } else {
        let count = usize::from(frame.body[id_end + 1]);
        let mut at = id_end + 2;
        for _ in 0..count {
            at += frame.body[at..].iter().position(|b| *b == 0).unwrap() + 1;
        }
        at
    };
    let head = frame.body[..head_end].to_vec();
    (head, parse_frames(version, false, &frame.body[head_end..]))
}

fn link(description: &str, url: &str) -> (String, String) {
    (description.to_string(), url.to_string())
}

fn sorted(mut list: Vec<(String, String)>) -> Vec<(String, String)> {
    list.sort();
    list
}

// ID3v1 and Lyrics3v2.

fn padded(text: &str, len: usize) -> Vec<u8> {
    let mut out = text.as_bytes().to_vec();
    out.resize(len, 0);
    out
}

/// An ID3v1.1 tag.
fn id3v1(
    title: &str,
    artist: &str,
    album: &str,
    year: &str,
    comment: &str,
    track: u8,
    genre: u8,
) -> Vec<u8> {
    [
        b"TAG".to_vec(),
        padded(title, 30),
        padded(artist, 30),
        padded(album, 30),
        padded(year, 4),
        padded(comment, 28),
        vec![0, track, genre],
    ]
    .concat()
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

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

// Ogg, Vorbis comments and FLAC.

fn ogg_crc(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for byte in data {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// One Ogg page holding one whole packet, with its checksum.
fn ogg_page(header_type: u8, granule: i64, sequence: u32, packet: &[u8]) -> Vec<u8> {
    let mut lacing = vec![255u8; packet.len() / 255];
    lacing.push((packet.len() % 255) as u8);
    let mut page = b"OggS".to_vec();
    page.push(0);
    page.push(header_type);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&0x1029_u32.to_le_bytes());
    page.extend_from_slice(&sequence.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.push(lacing.len() as u8);
    page.extend_from_slice(&lacing);
    page.extend_from_slice(packet);
    let crc = ogg_crc(&page);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

/// The packets of an Ogg stream, in order.
fn ogg_packets(file: &[u8]) -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    let mut current = Vec::new();
    let mut pos = 0;
    while pos + 27 <= file.len() {
        assert_eq!(&file[pos..pos + 4], b"OggS", "not a page at {pos}");
        let segments = usize::from(file[pos + 26]);
        let lacing = &file[pos + 27..pos + 27 + segments];
        let mut at = pos + 27 + segments;
        for size in lacing {
            let size = usize::from(*size);
            current.extend_from_slice(&file[at..at + size]);
            at += size;
            if size < 255 {
                packets.push(std::mem::take(&mut current));
            }
        }
        pos = at;
    }
    packets
}

/// The last granule position of an Ogg stream: how far its audio runs.
fn ogg_last_granule(file: &[u8]) -> i64 {
    let at = file
        .windows(4)
        .rposition(|window| window == b"OggS")
        .unwrap();
    i64::from_le_bytes(file[at + 6..at + 14].try_into().unwrap())
}

/// A Vorbis comment list: vendor, then `NAME=value` items.
fn comment_list(vendor: &str, comments: &[&str]) -> Vec<u8> {
    let mut out = (vendor.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(vendor.as_bytes());
    out.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for comment in comments {
        out.extend_from_slice(&(comment.len() as u32).to_le_bytes());
        out.extend_from_slice(comment.as_bytes());
    }
    out
}

/// A Vorbis comment list as its vendor and items, `NAME=value` each.
fn read_comment_list(bytes: &[u8]) -> (String, Vec<String>) {
    let mut at = 0;
    let mut take = |len: usize| {
        let out = &bytes[at..at + len];
        at += len;
        out
    };
    let len = u32::from_le_bytes(take(4).try_into().unwrap()) as usize;
    let vendor = String::from_utf8(take(len).to_vec()).unwrap();
    let n = u32::from_le_bytes(take(4).try_into().unwrap());
    let mut items = Vec::new();
    for _ in 0..n {
        let len = u32::from_le_bytes(take(4).try_into().unwrap()) as usize;
        items.push(String::from_utf8(take(len).to_vec()).unwrap());
    }
    (vendor, items)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Vorbis {
    Ogg,
    Opus,
    Flac,
}

impl Vorbis {
    fn extension(self) -> &'static str {
        match self {
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Flac => "flac",
        }
    }

    fn format(self) -> AudioFormat {
        match self {
            Self::Ogg => AudioFormat::OggVorbis,
            Self::Opus => AudioFormat::Opus,
            Self::Flac => AudioFormat::Flac,
        }
    }

    /// A file of this kind whose comment block holds `vendor` and `comments`.
    fn file(self, vendor: &str, comments: &[&str]) -> Vec<u8> {
        let list = comment_list(vendor, comments);
        match self {
            Self::Ogg => {
                let mut ident = b"\x01vorbis".to_vec();
                ident.extend_from_slice(&0u32.to_le_bytes()); // version
                ident.push(1); // channels
                ident.extend_from_slice(&44_100u32.to_le_bytes());
                ident.extend_from_slice(&0i32.to_le_bytes()); // bitrate maximum
                ident.extend_from_slice(&64_000i32.to_le_bytes()); // nominal
                ident.extend_from_slice(&0i32.to_le_bytes()); // minimum
                ident.push(0xB8); // block sizes 256 and 2048
                ident.push(1); // framing
                let comment = [b"\x03vorbis".to_vec(), list, vec![1]].concat();
                let mut setup = b"\x05vorbis".to_vec();
                setup.extend([0x42; 40]);
                [
                    ogg_page(2, 0, 0, &ident),
                    ogg_page(0, 0, 1, &comment),
                    ogg_page(0, 0, 2, &setup),
                    ogg_page(0, 2_048, 3, &[0x00; 30]),
                    ogg_page(4, 4_410, 4, &[0x00; 30]),
                ]
                .concat()
            }
            Self::Opus => {
                let mut head = b"OpusHead".to_vec();
                head.push(1); // version
                head.push(1); // channels
                head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
                head.extend_from_slice(&48_000u32.to_le_bytes());
                head.extend_from_slice(&0i16.to_le_bytes()); // output gain
                head.push(0); // channel mapping family
                let tags = [b"OpusTags".to_vec(), list].concat();
                [
                    ogg_page(2, 0, 0, &head),
                    ogg_page(0, 0, 1, &tags),
                    ogg_page(0, 960, 2, &[0xF8, 0xFF, 0xFE]),
                    ogg_page(4, 4_800 + 312, 3, &[0xF8, 0xFF, 0xFE]),
                ]
                .concat()
            }
            Self::Flac => {
                let mut out = b"fLaC".to_vec();
                // STREAMINFO: 4096-sample blocks, 44.1 kHz, stereo, 16 bits,
                // 4096 samples.
                out.extend_from_slice(&[0x00, 0x00, 0x00, 0x22]);
                out.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0]);
                out.extend_from_slice(&[0x0A, 0xC4, 0x42, 0xF0, 0x00, 0x00, 0x10, 0x00]);
                out.extend_from_slice(&[0; 16]); // MD5
                out.push(0x04); // VORBIS_COMMENT, not last
                out.extend_from_slice(&(list.len() as u32).to_be_bytes()[1..]);
                out.extend_from_slice(&list);
                out.extend_from_slice(&[0x81, 0x00, 0x00, 0x10]); // PADDING, last
                out.extend_from_slice(&[0; 16]);
                out.extend_from_slice(&flac_audio());
                out
            }
        }
    }

    /// The vendor and the comments of a file of this kind.
    fn comments(self, file: &[u8]) -> (String, Vec<String>) {
        match self {
            Self::Ogg => {
                let packet = &ogg_packets(file)[1];
                assert!(packet.starts_with(b"\x03vorbis"));
                read_comment_list(&packet[7..])
            }
            Self::Opus => {
                let packet = &ogg_packets(file)[1];
                assert!(packet.starts_with(b"OpusTags"));
                read_comment_list(&packet[8..])
            }
            Self::Flac => {
                let mut at = 4;
                let mut found = Vec::new();
                loop {
                    let header = file[at];
                    let len =
                        u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]) as usize;
                    if header & 0x7F == 4 {
                        found.push(read_comment_list(&file[at + 4..at + 4 + len]));
                    }
                    at += 4 + len;
                    if header & 0x80 != 0 {
                        break;
                    }
                }
                assert_eq!(found.len(), 1, "{} comment blocks", found.len());
                found.pop().unwrap()
            }
        }
    }

    /// What the file holds after its tags: the audio.
    fn audio(self, file: &[u8]) -> Vec<u8> {
        match self {
            Self::Ogg | Self::Opus => {
                let packets = ogg_packets(file);
                let skip = if self == Self::Ogg { 3 } else { 2 };
                packets[skip..].concat()
            }
            Self::Flac => file[file.len() - flac_audio().len()..].to_vec(),
        }
    }
}

/// One FLAC frame of 4096 samples of stereo silence, with its checksums.
fn flac_audio() -> Vec<u8> {
    vec![
        0xFF, 0xF8, 0xC9, 0x18, 0x00, 0xC2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xB8, 0xEE,
    ]
}

/// An APEv2 tag with a header and a footer.
fn ape_tag(items: &[(&str, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (key, value) in items {
        body.extend_from_slice(&(value.len() as u32).to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(key.as_bytes());
        body.push(0);
        body.extend_from_slice(value.as_bytes());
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

// Criterion 2: every file that opened still opens, with the same fields, the
// same values and the same format.

/// The #770 fixture: junk, then an ID3v2 tag whose stated size runs past the
/// end of the file. Criterion 2 of the issue names it: it opens. A write to it
/// either succeeds and the file opens again with the new values, or fails and
/// leaves the file byte for byte (decided on 2026-12-16). Either way it opens
/// after the write, in the same format.
#[test]
fn c2_the_junk_before_id3v2_fixture_opens_and_a_write_lands_or_leaves_it_as_it_was() {
    let _turn = Preferences::take();
    let original = fixture("junk-before-id3v2.mpc");
    let path = TempFile::new("junk-before-id3v2", "mpc", &original);

    let before = TagEngine::read(&path).expect("the #770 fixture opens");
    assert_eq!(before.format, AudioFormat::Musepack);

    let mut tags = before.tags.clone();
    tags.insert(TagField::Artist, "New Artist".to_string());
    tags.insert(TagField::Title, "New Title".to_string());
    tags.insert(TagField::TrackNumber, "7".to_string());
    let written = TagEngine::write(&TrackFile {
        path: path.to_path_buf(),
        format: before.format,
        tags,
    });
    let bytes = path.bytes();

    let after = TagEngine::read(&path).unwrap_or_else(|err| {
        panic!("the file does not open after a write that returned {written:?}: {err}")
    });
    assert_eq!(
        after.format,
        AudioFormat::Musepack,
        "the format after a write that returned {written:?}"
    );

    if let Err(err) = written {
        assert!(bytes == original, "a failed write ({err}) changed the file");
        assert_eq!(after.tags, before.tags, "a failed write changed the fields");
        return;
    }
    assert_eq!(
        after.tags.get(&TagField::Artist).map(String::as_str),
        Some("New Artist")
    );
    assert_eq!(
        after.tags.get(&TagField::Title).map(String::as_str),
        Some("New Title")
    );
    assert_eq!(
        after.tags.get(&TagField::TrackNumber).map(String::as_str),
        Some("7")
    );
    for (field, value) in &before.tags {
        if !matches!(
            field,
            TagField::Artist | TagField::Title | TagField::TrackNumber
        ) {
            assert_eq!(
                after.tags.get(field),
                Some(value),
                "{field:?} changed on a write that did not edit it"
            );
        }
    }
    // #770: nothing of the original bytes is lost by a write that succeeds.
    assert_eq!(
        &bytes[..original.len()],
        &original[..],
        "the write changed the original bytes"
    );
}

/// The fixtures with junk, buried tags or damaged containers that earlier
/// issues found and that open: each still opens, in the format their tests
/// state (#720, #722, #723, #726, #762, #770, #947, #948, #951, #953, #955,
/// #957, #768).
#[test]
fn c2_the_damaged_fixtures_still_open_in_the_same_format() {
    let _turn = Preferences::take();
    // `None` where no source states the format: the file must still open.
    let cases: [(&str, Option<AudioFormat>); 18] = [
        // #720: "Each reads, as MP3 by way of the tag further in".
        ("buried-id3v2.mp3", Some(AudioFormat::Mp3)),
        ("buried-id3v2.wav", Some(AudioFormat::Mp3)),
        ("buried-id3v2.aac", Some(AudioFormat::Mp3)),
        // #957: "reads as an MP3 found past junk at its start".
        ("mp3-past-junk-named-aiff.aiff", Some(AudioFormat::Mp3)),
        // #770: "It reads by its extension, as Musepack".
        ("junk-before-id3v2.mpc", Some(AudioFormat::Musepack)),
        // #723, #947, #762: Speex files.
        ("misnamed-speex.mp3", Some(AudioFormat::Speex)),
        ("id3-bytes-in-speex-pages.spx", Some(AudioFormat::Speex)),
        ("id3-chapters-in-speex-pages.spx", Some(AudioFormat::Speex)),
        ("damaged-page-gap.spx", Some(AudioFormat::Speex)),
        // #726: an MP3 with a compressed frame.
        ("compressed-frame.mp3", Some(AudioFormat::Mp3)),
        // #955: a WavPack file behind an ID3v2 header.
        (
            "id3v2-extended-header-flag-before-wavpack.wv",
            Some(AudioFormat::WavPack),
        ),
        // #951, #948: MP3 files with APE blocks.
        (
            "ape-block-behind-a-tag-that-turns-it-aac.mp3",
            Some(AudioFormat::Mp3),
        ),
        ("ape-marker-at-id3v1-offset.mp3", Some(AudioFormat::Mp3)),
        // #722: a WAV and an AIFF. #891: "a WAV named `.mp3`", which no
        // source says what it reads as.
        ("unlanded-write.wav", Some(AudioFormat::Wav)),
        ("unlanded-write.aiff", Some(AudioFormat::Aiff)),
        ("unlanded-write-wav.mp3", None),
        // #726: the fuzzer's input, which reads; no source states its format.
        ("compressed-grouped-frame.aac", None),
        // #768: a sound file without a tag.
        ("multi-block.wv", Some(AudioFormat::WavPack)),
    ];
    let mut wrong = Vec::new();
    for (name, format) in cases {
        let extension = name.rsplit('.').next().unwrap();
        let path = TempFile::new(name, extension, &fixture(name));
        match TagEngine::read(&path) {
            Ok(file) if format.is_none_or(|format| file.format == format) => {}
            Ok(file) => wrong.push(format!("{name}: opens as {:?}", file.format)),
            Err(err) => wrong.push(format!("{name}: does not open: {err}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The buried tag of `buried-id3v2.mp3` (#720), read by the ID3v2.4 standard:
/// a `COMM` with language `XXX`, no description and the text `seed comment`,
/// and a `TALB` of `Seed` padded with zeros.
#[test]
fn c2_a_buried_tag_shows_the_same_values() {
    let _turn = Preferences::take();
    let path = TempFile::new("buried", "mp3", &fixture("buried-id3v2.mp3"));
    let file = TagEngine::read(&path).expect("the file opens");
    assert_eq!(file.format, AudioFormat::Mp3);
    assert_eq!(
        file.tags.get(&TagField::Comment).map(String::as_str),
        Some("seed comment")
    );
    assert_eq!(
        file.tags
            .get(&TagField::Album)
            .map(|album| album.trim_end_matches(['\0', ';', ' ']).to_string())
            .as_deref(),
        Some("Seed")
    );
}

/// A file to read: its name, its extension, its bytes, the format it is and
/// the fields its tag holds.
type Case = (
    &'static str,
    &'static str,
    Vec<u8>,
    AudioFormat,
    BTreeMap<TagField, String>,
);

/// A file of each format the change reaches, in its normal shape: each opens
/// in its format and shows exactly the fields its tag holds.
#[test]
fn c2_each_format_shows_the_fields_its_tag_holds() {
    let _turn = Preferences::take();
    let audio = mpeg_audio();

    let v24 = id3_tag(
        4,
        &[
            id3_frame(4, b"TIT2", &utf16_text("Кино")),
            id3_frame(
                4,
                b"TPE1",
                &[latin1("Artist A"), b"\0Artist B".to_vec()].concat(),
            ),
            id3_frame(4, b"TALB", &latin1("Album")),
            id3_frame(4, b"TPE2", &latin1("Album Artist")),
            id3_frame(4, b"TRCK", &latin1("3/12")),
            id3_frame(4, b"TPOS", &latin1("1/2")),
            id3_frame(4, b"TDRC", &latin1("2021-09-08")),
            id3_frame(4, b"TCON", &latin1("House")),
            id3_frame(4, b"COMM", b"\0eng\0A comment"),
            id3_frame(4, b"TCOM", &latin1("Composer")),
            id3_frame(4, b"TPUB", &latin1("Label")),
            id3_frame(4, b"TBPM", &latin1("128")),
            id3_frame(4, b"TSRC", &latin1("GBAYE0601498")),
            id3_frame(4, b"TKEY", &latin1("Am")),
        ],
    );
    let v24_expected = map(&[
        (TagField::Title, "Кино"),
        (TagField::Artist, "Artist A; Artist B"),
        (TagField::Album, "Album"),
        (TagField::AlbumArtist, "Album Artist"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::DiscNumber, "1"),
        (TagField::DiscTotal, "2"),
        (TagField::Year, "2021-09-08"),
        (TagField::Genre, "House"),
        (TagField::Comment, "A comment"),
        (TagField::Composer, "Composer"),
        (TagField::Publisher, "Label"),
        (TagField::Bpm, "128"),
        (TagField::Isrc, "GBAYE0601498"),
        (TagField::InitialKey, "Am"),
    ]);
    let v23 = id3_tag(
        3,
        &[
            id3_frame(3, b"TIT2", &utf16_text("Кино")),
            id3_frame(3, b"TPE1", &latin1("Artist")),
            id3_frame(3, b"TALB", &latin1("Album")),
            id3_frame(3, b"TRCK", &latin1("3/12")),
            id3_frame(3, b"TYER", &latin1("2021")),
            id3_frame(3, b"TCON", &latin1("House")),
            id3_frame(3, b"COMM", b"\0eng\0A comment"),
        ],
    );
    let v23_expected = map(&[
        (TagField::Title, "Кино"),
        (TagField::Artist, "Artist"),
        (TagField::Album, "Album"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::Year, "2021"),
        (TagField::Genre, "House"),
        (TagField::Comment, "A comment"),
    ]);
    // ID3v1.1: genre 17 is Rock in the standard's list.
    let v1 = id3v1("Title", "Artist", "Album", "2020", "Note", 5, 17);
    let v1_expected = map(&[
        (TagField::Title, "Title"),
        (TagField::Artist, "Artist"),
        (TagField::Album, "Album"),
        (TagField::Year, "2020"),
        (TagField::Comment, "Note"),
        (TagField::TrackNumber, "5"),
        (TagField::Genre, "Rock"),
    ]);
    let vorbis_comments = [
        "TITLE=Кино",
        "ARTIST=Artist A",
        "ARTIST=Artist B",
        "ALBUM=Album",
        "ALBUMARTIST=Album Artist",
        "TRACKNUMBER=3",
        "TRACKTOTAL=12",
        "DISCNUMBER=1",
        "DISCTOTAL=2",
        "DATE=2021-09-08",
        "GENRE=House",
        "COMMENT=A comment",
        "COMPOSER=Composer",
        "BPM=128",
        "ISRC=GBAYE0601498",
    ];
    let vorbis_expected = map(&[
        (TagField::Title, "Кино"),
        (TagField::Artist, "Artist A; Artist B"),
        (TagField::Album, "Album"),
        (TagField::AlbumArtist, "Album Artist"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::DiscNumber, "1"),
        (TagField::DiscTotal, "2"),
        (TagField::Year, "2021-09-08"),
        (TagField::Genre, "House"),
        (TagField::Comment, "A comment"),
        (TagField::Composer, "Composer"),
        (TagField::Bpm, "128"),
        (TagField::Isrc, "GBAYE0601498"),
    ]);
    let ape = ape_tag(&[
        ("Title", "Кино"),
        ("Artist", "Artist"),
        ("Album", "Album"),
        ("Track", "3/12"),
        ("Year", "2021"),
        ("Genre", "House"),
    ]);
    let ape_expected = map(&[
        (TagField::Title, "Кино"),
        (TagField::Artist, "Artist"),
        (TagField::Album, "Album"),
        (TagField::TrackNumber, "3"),
        (TagField::TrackTotal, "12"),
        (TagField::Year, "2021"),
        (TagField::Genre, "House"),
    ]);

    let cases: Vec<Case> = vec![
        (
            "mp3 2.4",
            "mp3",
            [v24.clone(), audio.clone()].concat(),
            AudioFormat::Mp3,
            v24_expected.clone(),
        ),
        (
            "mp3 2.3",
            "mp3",
            [v23.clone(), audio.clone()].concat(),
            AudioFormat::Mp3,
            v23_expected.clone(),
        ),
        (
            "mp3 1.1",
            "mp3",
            [audio.clone(), v1.clone()].concat(),
            AudioFormat::Mp3,
            v1_expected,
        ),
        (
            "aiff 2.4",
            "aiff",
            aiff(&[(b"ID3 ", &v24)]),
            AudioFormat::Aiff,
            v24_expected.clone(),
        ),
        (
            "wav 2.3",
            "wav",
            wav(&[(b"id3 ", &v23)]),
            AudioFormat::Wav,
            v23_expected,
        ),
        (
            "flac",
            "flac",
            Vorbis::Flac.file("reference libFLAC 1.4.3 20230623", &vorbis_comments),
            AudioFormat::Flac,
            vorbis_expected.clone(),
        ),
        (
            "ogg",
            "ogg",
            Vorbis::Ogg.file("Xiph.Org libVorbis I 20200704", &vorbis_comments),
            AudioFormat::OggVorbis,
            vorbis_expected.clone(),
        ),
        (
            "opus",
            "opus",
            Vorbis::Opus.file("libopus 1.5.2", &vorbis_comments),
            AudioFormat::Opus,
            vorbis_expected,
        ),
        (
            "wavpack",
            "wv",
            [fixture("multi-block.wv"), ape].concat(),
            AudioFormat::WavPack,
            ape_expected,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, extension, bytes, format, expected) in cases {
        let path = TempFile::new(&name.replace(' ', "-"), extension, &bytes);
        match TagEngine::read(&path) {
            Ok(file) => {
                if file.format != format {
                    wrong.push(format!("{name}: opens as {:?}", file.format));
                }
                if file.tags != expected {
                    wrong.push(format!(
                        "{name}: shows {:#?}, its tag holds {expected:#?}",
                        file.tags
                    ));
                }
            }
            Err(err) => wrong.push(format!("{name}: does not open: {err}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Criterion 3: a 2.3 TYER holding a full date.

/// A 2.3 `TYER` of `2021-09-08` shows as that date, and a write of another
/// field keeps it once: no second year frame, no lost year. In an MP3, an AIFF
/// and a WAV, with the default write revision and with 2.3 set.
#[test]
fn c3_a_v23_tyer_holding_a_full_date_shows_and_is_written_once() {
    let _turn = Preferences::take();
    let tag = id3_tag(
        3,
        &[
            id3_frame(3, b"TIT2", &latin1("Title")),
            id3_frame(3, b"TPE1", &latin1("Artist")),
            id3_frame(3, b"TYER", &latin1("2021-09-08")),
        ],
    );
    let containers: [(&str, Vec<u8>); 3] = [
        ("mp3", [tag.clone(), mpeg_audio()].concat()),
        ("aiff", aiff(&[(b"ID3 ", &tag)])),
        ("wav", wav(&[(b"id3 ", &tag)])),
    ];
    for v23_setting in [false, true] {
        set_write_id3v23(v23_setting);
        for (extension, bytes) in &containers {
            let at = format!(".{extension}, 2.3 setting {v23_setting}");
            let path = TempFile::new("tyer", extension, bytes);
            let year = || {
                TagEngine::read(&path)
                    .unwrap()
                    .tags
                    .get(&TagField::Year)
                    .cloned()
            };
            assert_eq!(year().as_deref(), Some("2021-09-08"), "{at}: on read");

            for (round, title) in ["Edited", "Edited again"].into_iter().enumerate() {
                edit(&path, &[(TagField::Title, title)]);
                assert_eq!(
                    year().as_deref(),
                    Some("2021-09-08"),
                    "{at}: after write {round}"
                );
                let (_, frames) = frames_of(&path.bytes());
                let years: Vec<&Frame> = frames
                    .iter()
                    .filter(|frame| frame.id == "TYER" || frame.id == "TDRC")
                    .collect();
                assert_eq!(
                    years.len(),
                    1,
                    "{at}: write {round} left {} year frames: {years:?}",
                    years.len()
                );
            }
        }
    }
}

// Criterion 4: every WXXX link, in the tag and in its chapter frames, comes
// through a write with its description and URL.

/// The frames of the link fixture: links at the top level (two under one
/// description, #1010; a UTF-16 description, #1019; an empty description),
/// and a `CHAP` and a `CTOC` holding links of the same kinds (#1021).
fn link_frames(version: u8) -> Vec<Vec<u8>> {
    let sub = |id: &[u8; 4], body: Vec<u8>| id3_frame(version, id, &body);
    let mut chap = b"ch0\0".to_vec();
    for value in [0u32, 5_000, u32::MAX, u32::MAX] {
        chap.extend_from_slice(&value.to_be_bytes());
    }
    chap.extend(sub(b"TIT2", latin1("Intro")));
    chap.extend(sub(b"WXXX", link_body("Shop", "https://example.com/ch0/1")));
    chap.extend(sub(b"WXXX", link_body("Shop", "https://example.com/ch0/2")));
    chap.extend(sub(
        b"WXXX",
        link_body("Ссылка", "https://example.com/ch0/ru"),
    ));
    let mut ctoc = b"toc\0".to_vec();
    ctoc.push(0x03); // top level, ordered
    ctoc.push(1);
    ctoc.extend_from_slice(b"ch0\0");
    ctoc.extend(sub(b"TIT2", latin1("Contents")));
    ctoc.extend(sub(
        b"WXXX",
        link_body("Index", "https://example.com/toc/1"),
    ));
    ctoc.extend(sub(
        b"WXXX",
        link_body("Index", "https://example.com/toc/2"),
    ));
    ctoc.extend(sub(
        b"WXXX",
        link_body("Оглавление", "https://example.com/toc/ru"),
    ));
    vec![
        id3_frame(version, b"TIT2", &latin1("Title")),
        id3_frame(
            version,
            b"WXXX",
            &link_body("", "https://example.com/empty"),
        ),
        id3_frame(
            version,
            b"WXXX",
            &link_body("Shop", "https://example.com/shop/1"),
        ),
        id3_frame(
            version,
            b"WXXX",
            &link_body("Shop", "https://example.com/shop/2"),
        ),
        id3_frame(
            version,
            b"WXXX",
            &link_body("Shop", "https://example.com/shop/3"),
        ),
        id3_frame(
            version,
            b"WXXX",
            &link_body("Магазин", "https://example.com/ru/1"),
        ),
        id3_frame(
            version,
            b"WXXX",
            &link_body("Магазин", "https://example.com/ru/2"),
        ),
        id3_frame(version, b"CHAP", &chap),
        id3_frame(version, b"CTOC", &ctoc),
    ]
}

#[test]
fn c4_every_link_of_the_tag_and_its_chapters_comes_through_a_write() {
    let _turn = Preferences::take();
    let top = sorted(vec![
        link("", "https://example.com/empty"),
        link("Shop", "https://example.com/shop/1"),
        link("Shop", "https://example.com/shop/2"),
        link("Shop", "https://example.com/shop/3"),
        link("Магазин", "https://example.com/ru/1"),
        link("Магазин", "https://example.com/ru/2"),
    ]);
    let in_chap = sorted(vec![
        link("Shop", "https://example.com/ch0/1"),
        link("Shop", "https://example.com/ch0/2"),
        link("Ссылка", "https://example.com/ch0/ru"),
    ]);
    let in_ctoc = sorted(vec![
        link("Index", "https://example.com/toc/1"),
        link("Index", "https://example.com/toc/2"),
        link("Оглавление", "https://example.com/toc/ru"),
    ]);
    let mut chap_head = b"ch0\0".to_vec();
    for value in [0u32, 5_000, u32::MAX, u32::MAX] {
        chap_head.extend_from_slice(&value.to_be_bytes());
    }
    let ctoc_head = b"toc\0\x03\x01ch0\0".to_vec();

    for v23_setting in [false, true] {
        set_write_id3v23(v23_setting);
        for version in [3u8, 4] {
            let tag = id3_tag(version, &link_frames(version));
            let containers: [(&str, Vec<u8>); 3] = [
                ("mp3", [tag.clone(), mpeg_audio()].concat()),
                ("aiff", aiff(&[(b"ID3 ", &tag)])),
                ("wav", wav(&[(b"id3 ", &tag)])),
            ];
            for (extension, bytes) in containers {
                let at = format!(".{extension}, ID3v2.{version}, 2.3 setting {v23_setting}");
                // The fixture itself, read by the same walker.
                let (_, frames) = frames_of(&bytes);
                assert_eq!(links(&frames), top, "{at}: the fixture is off");

                let path = TempFile::new("links", extension, &bytes);
                edit(&path, &[(TagField::Title, "Edited")]);
                let (written_version, frames) = frames_of(&path.bytes());
                assert_eq!(links(&frames), top, "{at}: the tag's links");

                let chaps: Vec<&Frame> = frames.iter().filter(|f| f.id == "CHAP").collect();
                assert_eq!(chaps.len(), 1, "{at}: CHAP frames");
                let (head, subs) = chapter_parts(written_version, chaps[0]);
                assert_eq!(head, chap_head, "{at}: the CHAP frame's header");
                assert_eq!(links(&subs), in_chap, "{at}: the CHAP frame's links");
                let titles: Vec<&Frame> = subs.iter().filter(|f| f.id == "TIT2").collect();
                assert_eq!(titles.len(), 1, "{at}: the CHAP frame's title");

                let ctocs: Vec<&Frame> = frames.iter().filter(|f| f.id == "CTOC").collect();
                assert_eq!(ctocs.len(), 1, "{at}: CTOC frames");
                let (head, subs) = chapter_parts(written_version, ctocs[0]);
                assert_eq!(head, ctoc_head, "{at}: the CTOC frame's header");
                assert_eq!(links(&subs), in_ctoc, "{at}: the CTOC frame's links");

                let reread = TagEngine::read(&path).expect("the written file reads");
                assert_eq!(
                    reread.tags.get(&TagField::Title).map(String::as_str),
                    Some("Edited"),
                    "{at}"
                );
            }
        }
    }
}

// Criterion 5: an AIFF COMT chunk.

/// A `COMT` chunk with one comment: a timestamp, no marker, the text.
fn comt(text: &str) -> Vec<u8> {
    let mut out = 1u16.to_be_bytes().to_vec();
    out.extend_from_slice(&0x1029_0000u32.to_be_bytes());
    out.extend_from_slice(&0i16.to_be_bytes());
    out.extend_from_slice(&(text.len() as u16).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    if text.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// An AIFF whose only tag is its text chunks, a `COMT` among them: the comment
/// shows as the file's comment, and a tag write keeps the chunk, the audio and
/// the comment shown.
#[test]
fn c5_an_aiff_comt_comment_shows_and_a_write_keeps_the_chunk() {
    let _turn = Preferences::take();
    let note = comt("A COMT note");
    let bytes = aiff(&[
        (b"NAME", b"Old title"),
        (b"AUTH", b"Artist"),
        (b"COMT", &note),
    ]);
    let path = TempFile::new("comt", "aiff", &bytes);

    let file = TagEngine::read(&path).expect("the AIFF opens");
    assert_eq!(file.format, AudioFormat::Aiff);
    assert_eq!(
        file.tags,
        map(&[
            (TagField::Title, "Old title"),
            (TagField::Artist, "Artist"),
            (TagField::Comment, "A COMT note"),
        ])
    );

    edit(&path, &[(TagField::Title, "New title")]);
    let after = path.bytes();
    assert_eq!(
        chunk_bodies(&after, b"COMT"),
        vec![note.clone()],
        "the COMT chunk changed"
    );
    assert_eq!(chunk_bodies(&after, b"SSND"), vec![aiff_sound()]);
    let reread = TagEngine::read(&path).expect("the written AIFF opens");
    assert_eq!(
        reread.tags.get(&TagField::Comment).map(String::as_str),
        Some("A COMT note")
    );
    assert_eq!(
        reread.tags.get(&TagField::Title).map(String::as_str),
        Some("New title")
    );
}

/// An AIFF with an ID3v2 chunk and a `COMT` chunk: a write of other fields
/// keeps the `COMT` chunk byte for byte.
#[test]
fn c5_a_write_to_an_aiff_with_id3v2_keeps_its_comt_chunk() {
    let _turn = Preferences::take();
    let note = comt("Cue notes");
    let tag = id3_tag(4, &[id3_frame(4, b"TIT2", &latin1("Title"))]);
    let bytes = aiff(&[(b"COMT", &note), (b"ID3 ", &tag)]);
    let path = TempFile::new("comt-id3", "aiff", &bytes);

    edit(
        &path,
        &[
            (TagField::Title, "New title"),
            (TagField::Artist, "New artist"),
        ],
    );
    let after = path.bytes();
    assert_eq!(chunk_bodies(&after, b"COMT"), vec![note]);
    assert_eq!(chunk_bodies(&after, b"SSND"), vec![aiff_sound()]);
    let reread = TagEngine::read(&path).expect("the written AIFF opens");
    assert_eq!(
        reread.tags.get(&TagField::Title).map(String::as_str),
        Some("New title")
    );
    assert_eq!(
        reread.tags.get(&TagField::Artist).map(String::as_str),
        Some("New artist")
    );
}

/// An AIFF whose comment comes from its `COMT` chunk: an edit of that comment
/// shows the new comment, alone, and keeps the audio.
#[test]
fn c5_an_edited_comt_comment_shows_the_new_value() {
    let _turn = Preferences::take();
    let bytes = aiff(&[(b"NAME", b"Old title"), (b"COMT", &comt("A COMT note"))]);
    let path = TempFile::new("comt-edit", "aiff", &bytes);

    edit(&path, &[(TagField::Comment, "Edited comment")]);
    let after = path.bytes();
    assert_eq!(chunk_bodies(&after, b"SSND"), vec![aiff_sound()]);
    let reread = TagEngine::read(&path).expect("the written AIFF opens");
    assert_eq!(
        reread.tags,
        map(&[
            (TagField::Title, "Old title"),
            (TagField::Comment, "Edited comment"),
        ])
    );
}

// Criterion 6: a Lyrics3v2 block between the audio and an ID3v1 tag.

fn lyrics_block() -> Vec<u8> {
    lyrics3v2(&[
        ("IND", "10"),
        ("LYR", "La la la\r\nLa la"),
        ("ETT", "Lyrics Title"),
        ("EAR", "Lyrics Artist"),
        ("EAL", "Lyrics Album"),
    ])
}

/// After a write, the file still ends with the audio, then the Lyrics3 block
/// as it was, then an ID3v1 tag.
fn assert_lyrics_and_audio_kept(after: &[u8], audio: &[u8], lyrics: &[u8], at: &str) {
    assert!(after.len() >= 128 + lyrics.len() + audio.len(), "{at}");
    let v1 = after.len() - 128;
    assert_eq!(&after[v1..v1 + 3], b"TAG", "{at}: no ID3v1 tag at the end");
    let lyrics_at = v1 - lyrics.len();
    assert_eq!(
        &after[lyrics_at..v1],
        lyrics,
        "{at}: the Lyrics3 block is not right before the ID3v1 tag"
    );
    assert_eq!(
        count(after, b"LYRICSBEGIN"),
        1,
        "{at}: the Lyrics3 block is not there once"
    );
    assert_eq!(
        &after[lyrics_at - audio.len()..lyrics_at],
        audio,
        "{at}: the audio before the Lyrics3 block changed"
    );
}

/// An MP3 with an ID3v2 tag, audio, a Lyrics3v2 block and an ID3v1 tag: it
/// shows the fields of its ID3 tags, none of the Lyrics3 ones, and a tag
/// write keeps the Lyrics3 block and the audio byte for byte.
#[test]
fn c6_an_mp3_with_lyrics3v2_and_id3v2_shows_the_same_fields_and_keeps_the_block() {
    let _turn = Preferences::take();
    let audio = mpeg_audio();
    let lyrics = lyrics_block();
    let v2 = id3_tag(
        3,
        &[
            id3_frame(3, b"TIT2", &latin1("Title")),
            id3_frame(3, b"TPE1", &latin1("Artist")),
            id3_frame(3, b"TALB", &latin1("Album")),
            id3_frame(3, b"TYER", &latin1("2020")),
            id3_frame(3, b"TRCK", &latin1("5")),
            id3_frame(3, b"TCON", &latin1("Rock")),
            id3_frame(3, b"COMM", b"\0eng\0Note"),
        ],
    );
    let v1 = id3v1("Title", "Artist", "Album", "2020", "Note", 5, 17);
    let bytes = [v2, audio.clone(), lyrics.clone(), v1].concat();
    let path = TempFile::new("lyrics3-id3v2", "mp3", &bytes);

    let file = TagEngine::read(&path).expect("the MP3 opens");
    assert_eq!(file.format, AudioFormat::Mp3);
    assert_eq!(
        file.tags,
        map(&[
            (TagField::Title, "Title"),
            (TagField::Artist, "Artist"),
            (TagField::Album, "Album"),
            (TagField::Year, "2020"),
            (TagField::TrackNumber, "5"),
            (TagField::Genre, "Rock"),
            (TagField::Comment, "Note"),
        ])
    );

    edit(&path, &[(TagField::Title, "New title")]);
    assert_lyrics_and_audio_kept(&path.bytes(), &audio, &lyrics, "ID3v2 + ID3v1");
    let reread = TagEngine::read(&path).expect("the written MP3 opens");
    assert_eq!(
        reread.tags.get(&TagField::Title).map(String::as_str),
        Some("New title")
    );
    assert_eq!(
        reread.tags.get(&TagField::Artist).map(String::as_str),
        Some("Artist")
    );
}

/// An MP3 with only a Lyrics3v2 block and an ID3v1 tag after its audio: it
/// shows the ID3v1 fields, none of the Lyrics3 ones, and a tag write keeps the
/// Lyrics3 block and the audio byte for byte.
#[test]
fn c6_an_mp3_with_lyrics3v2_and_only_id3v1_shows_the_same_fields_and_keeps_the_block() {
    let _turn = Preferences::take();
    let audio = mpeg_audio();
    let lyrics = lyrics_block();
    let v1 = id3v1("Title", "Artist", "Album", "2020", "Note", 5, 17);
    let bytes = [audio.clone(), lyrics.clone(), v1].concat();
    let path = TempFile::new("lyrics3-id3v1", "mp3", &bytes);

    let file = TagEngine::read(&path).expect("the MP3 opens");
    assert_eq!(file.format, AudioFormat::Mp3);
    assert_eq!(
        file.tags,
        map(&[
            (TagField::Title, "Title"),
            (TagField::Artist, "Artist"),
            (TagField::Album, "Album"),
            (TagField::Year, "2020"),
            (TagField::Comment, "Note"),
            (TagField::TrackNumber, "5"),
            (TagField::Genre, "Rock"),
        ])
    );

    edit(&path, &[(TagField::Title, "New title")]);
    assert_lyrics_and_audio_kept(&path.bytes(), &audio, &lyrics, "ID3v1 only");
    let reread = TagEngine::read(&path).expect("the written MP3 opens");
    assert_eq!(
        reread.tags.get(&TagField::Title).map(String::as_str),
        Some("New title")
    );
    assert_eq!(
        reread.tags.get(&TagField::Album).map(String::as_str),
        Some("Album")
    );
}

// Criterion 7: Ogg Vorbis, Opus and FLAC keep the vendor string and an
// existing ENCODER comment, and get no ENCODER comment added.

const KINDS: [Vorbis; 3] = [Vorbis::Ogg, Vorbis::Opus, Vorbis::Flac];

/// The comments of a Vorbis comment list whose name is `name`, ignoring case
/// as the Vorbis comment specification has it, as `(name, value)`.
fn comments_named<'a>(comments: &'a [String], name: &str) -> Vec<(&'a str, &'a str)> {
    comments
        .iter()
        .filter_map(|comment| comment.split_once('='))
        .filter(|(own, _)| own.eq_ignore_ascii_case(name))
        .collect()
}

/// A write keeps the vendor string and the `ENCODER` comment the file has, as
/// one comment with its value, and the audio. The name of a Vorbis comment is
/// case-insensitive, and encoders write it either way: ffmpeg writes
/// `encoder=Lavc...` in lowercase.
#[test]
fn c7_a_write_keeps_the_vendor_and_an_existing_encoder_comment() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for name in ["ENCODER", "encoder"] {
        for kind in KINDS {
            // Each case runs to its end, so one failure does not hide another.
            let case = std::panic::catch_unwind(|| c7_keeps_the_encoder_comment(kind, name));
            if let Err(panic) = case {
                let why = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                failed.push(format!("{}, {name}: {why}", kind.extension()));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

fn c7_keeps_the_encoder_comment(kind: Vorbis, name: &str) {
    let at = format!("{}, comment named {name}", kind.extension());
    let vendor = "Some Vendor 1.2.3";
    let value = "Lavc61.19.100 libvorbis";
    let encoder = format!("{name}={value}");
    let bytes = kind.file(
        vendor,
        &["TITLE=Old", &encoder, "ARTIST=Artist A", "ARTIST=Artist B"],
    );
    let path = TempFile::new(&format!("encoder-{name}"), kind.extension(), &bytes);
    let file = TagEngine::read(&path).unwrap_or_else(|err| panic!("{at}: {err}"));
    assert_eq!(file.format, kind.format(), "{at}");
    assert_eq!(
        file.tags,
        map(&[
            (TagField::Title, "Old"),
            (TagField::Artist, "Artist A; Artist B")
        ]),
        "{at}: the ENCODER comment is provenance, not a field (#197)"
    );

    edit(&path, &[(TagField::Title, "New")]);
    let after = path.bytes();
    let (written_vendor, comments) = kind.comments(&after);
    assert_eq!(written_vendor, vendor, "{at}: the vendor string");
    let encoders: Vec<&str> = comments_named(&comments, "ENCODER")
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    assert_eq!(
        encoders,
        vec![value],
        "{at}: the ENCODER comments: {comments:?}"
    );
    assert_eq!(kind.audio(&after), kind.audio(&bytes), "{at}: the audio");
    if kind != Vorbis::Flac {
        assert_eq!(ogg_last_granule(&after), ogg_last_granule(&bytes), "{at}");
    }
    let reread = TagEngine::read(&path).unwrap_or_else(|err| panic!("{at}: {err}"));
    assert_eq!(
        reread.tags,
        map(&[
            (TagField::Title, "New"),
            (TagField::Artist, "Artist A; Artist B")
        ]),
        "{at}"
    );
}

/// A write to a file without an `ENCODER` comment adds none, and keeps the
/// vendor string.
#[test]
fn c7_a_write_adds_no_encoder_comment() {
    let _turn = Preferences::take();
    for kind in KINDS {
        let at = kind.extension();
        let vendor = "Some Vendor 1.2.3";
        let bytes = kind.file(vendor, &["TITLE=Old", "ARTIST=Artist"]);
        let path = TempFile::new("no-encoder", at, &bytes);

        edit(
            &path,
            &[(TagField::Title, "New"), (TagField::Album, "New Album")],
        );
        let after = path.bytes();
        let (written_vendor, comments) = kind.comments(&after);
        assert_eq!(written_vendor, vendor, "{at}: the vendor string");
        assert!(
            !comments
                .iter()
                .any(|c| c.to_ascii_uppercase().starts_with("ENCODER=")),
            "{at}: the write added an ENCODER comment: {comments:?}"
        );
        assert_eq!(kind.audio(&after), kind.audio(&bytes), "{at}: the audio");
        let reread = TagEngine::read(&path).unwrap_or_else(|err| panic!("{at}: {err}"));
        assert_eq!(
            reread.tags,
            map(&[
                (TagField::Title, "New"),
                (TagField::Artist, "Artist"),
                (TagField::Album, "New Album"),
            ]),
            "{at}"
        );
        assert!(
            !reread.tags.contains_key(&custom("ENCODER")),
            "{at}: an ENCODER field appeared"
        );
    }
}

// Criterion 6, extended: a file whose only tags are a Lyrics3 block and an
// empty ID3v1 tag.

/// An ID3v1 tag with every field empty and no genre (255).
fn empty_id3v1() -> Vec<u8> {
    id3v1("", "", "", "", "", 0, 255)
}

/// An MP3 with audio, a Lyrics3v2 block and an empty ID3v1 tag: the fields of
/// the Lyrics3 block do not show, and a write does not copy them into another
/// tag. The block and the audio stay byte for byte.
#[test]
fn c6_the_fields_of_a_lyrics3_block_beside_an_empty_id3v1_do_not_show_or_spread() {
    let _turn = Preferences::take();
    let audio = mpeg_audio();
    let lyrics = lyrics_block();
    let bytes = [audio.clone(), lyrics.clone(), empty_id3v1()].concat();
    let path = TempFile::new("lyrics3-empty-id3v1", "mp3", &bytes);

    let file = TagEngine::read(&path).expect("the MP3 opens");
    assert_eq!(file.format, AudioFormat::Mp3);
    assert_eq!(
        file.tags,
        BTreeMap::new(),
        "fields of the Lyrics3 block show"
    );

    edit(&path, &[(TagField::Genre, "House")]);
    let after = path.bytes();
    let reread = TagEngine::read(&path).expect("the written MP3 opens");
    assert_eq!(reread.tags, map(&[(TagField::Genre, "House")]));
    // Each value of the Lyrics3 block is in the file once: in the block.
    for value in ["La la la", "Lyrics Title", "Lyrics Artist", "Lyrics Album"] {
        assert_eq!(
            count(&after, value.as_bytes()),
            1,
            "{value:?} was copied into another tag"
        );
    }
    let at = after
        .windows(lyrics.len())
        .position(|window| window == lyrics.as_slice())
        .expect("the Lyrics3 block is kept byte for byte");
    assert_eq!(
        &after[at - audio.len()..at],
        &audio[..],
        "the audio before the Lyrics3 block changed"
    );
}

// Criterion 10: a Lyrics3 block stays when the ID3v1 tag after it goes, and
// the undo gives the file back byte for byte.

/// A Lyrics3 v1 block: `LYRICSBEGIN`, the lyrics, `LYRICSEND`.
fn lyrics3v1(text: &str) -> Vec<u8> {
    [b"LYRICSBEGIN".as_slice(), text.as_bytes(), b"LYRICSEND"].concat()
}

/// The ID3v2.3 tag of the criterion 10 files: the same values as [`full_id3v1`].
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
            id3_frame(3, b"COMM", b"\0eng\0Note"),
        ],
    )
}

fn full_id3v1() -> Vec<u8> {
    id3v1("Title", "Artist", "Album", "2020", "Note", 5, 17)
}

/// The Lyrics3 blocks criterion 10 names, by version.
fn lyrics_versions() -> [(&'static str, Vec<u8>); 2] {
    [
        ("Lyrics3v1", lyrics3v1("La la la\r\nLa la")),
        ("Lyrics3v2", lyrics_block()),
    ]
}

/// The allowed roots of the executor: the scratch files are in the temp
/// directory.
fn roots() -> Vec<PathBuf> {
    vec![std::env::temp_dir()]
}

/// After the ID3v1 tag went: the audio, then the Lyrics3 block as it was, and
/// nothing of the ID3v1 tag after it.
fn assert_lyrics_kept_without_id3v1(after: &[u8], audio: &[u8], lyrics: &[u8], at: &str) {
    assert!(
        after.ends_with(lyrics),
        "{at}: the file does not end with the Lyrics3 block"
    );
    assert_eq!(count(after, b"LYRICSBEGIN"), 1, "{at}");
    let lyrics_at = after.len() - lyrics.len();
    assert_eq!(
        &after[lyrics_at - audio.len()..lyrics_at],
        audio,
        "{at}: the audio before the Lyrics3 block changed"
    );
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

/// The remove-tag action on the ID3v1 tag, by the engine's block calls: the
/// snapshot, the removal, the restore. The removal takes the 128 bytes of the
/// ID3v1 tag and nothing else; the restore gives the file back byte for byte.
#[test]
fn c10_removing_the_id3v1_tag_keeps_the_lyrics3_block_and_restore_puts_the_file_back() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    let audio = mpeg_audio();
    for (version, lyrics) in lyrics_versions() {
        for with_id3v2 in [true, false] {
            run_case(&mut failed, || {
                let at = format!("{version}, ID3v2 {with_id3v2}");
                let head = if with_id3v2 { full_id3v2() } else { Vec::new() };
                let bytes = [head, audio.clone(), lyrics.clone(), full_id3v1()].concat();
                let path = TempFile::new("remove-id3v1", "mp3", &bytes);

                let snapshot = TagEngine::read_block(&path, TagBlockKind::Id3v1)
                    .unwrap_or_else(|err| panic!("{at}: {err}"))
                    .unwrap_or_else(|| panic!("{at}: no ID3v1 block"));
                TagEngine::remove_block(&path, TagBlockKind::Id3v1)
                    .unwrap_or_else(|err| panic!("{at}: the removal failed: {err}"));
                let removed = path.bytes();
                assert_lyrics_kept_without_id3v1(&removed, &audio, &lyrics, &at);
                assert!(
                    removed == bytes[..bytes.len() - 128],
                    "{at}: the removal changed more than the ID3v1 tag"
                );
                assert_eq!(
                    TagEngine::read_block(&path, TagBlockKind::Id3v1)
                        .unwrap_or_else(|err| panic!("{at}: {err}")),
                    None,
                    "{at}: an ID3v1 block is still read"
                );

                TagEngine::restore_block(&path, TagBlockKind::Id3v1, &snapshot)
                    .unwrap_or_else(|err| panic!("{at}: the restore failed: {err}"));
                assert!(
                    path.bytes() == bytes,
                    "{at}: the restore did not give the file back byte for byte"
                );
            });
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// The same removal as the user does it: a plan with the block removal,
/// applied and undone through the executor and its journal.
#[test]
fn c10_the_undo_of_an_id3v1_removal_gives_the_file_back_byte_for_byte() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    let audio = mpeg_audio();
    for (version, lyrics) in lyrics_versions() {
        run_case(&mut failed, || {
            let at = version.to_string();
            let bytes = [full_id3v2(), audio.clone(), lyrics.clone(), full_id3v1()].concat();
            let path = TempFile::new("undo-remove-id3v1", "mp3", &bytes);

            let removed = TagEngine::read_block(&path, TagBlockKind::Id3v1)
                .unwrap_or_else(|err| panic!("{at}: {err}"))
                .unwrap_or_else(|| panic!("{at}: no ID3v1 block"));
            let plan = ChangePlan {
                description: "Remove ID3v1 tag".to_string(),
                changes: vec![FileChange {
                    path: path.to_path_buf(),
                    block_changes: vec![BlockChange::removal(TagBlockKind::Id3v1, removed)],
                    ..FileChange::default()
                }],
                ..ChangePlan::default()
            };
            let mut journal = VecJournal::new();
            let batch = Executor::apply(&plan, &mut journal, &roots())
                .unwrap_or_else(|err| panic!("{at}: the removal failed: {err:?}"));
            assert_lyrics_kept_without_id3v1(&path.bytes(), &audio, &lyrics, &at);

            Executor::undo(&mut journal, batch.id, &roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
            assert!(
                path.bytes() == bytes,
                "{at}: the undo did not give the file back byte for byte"
            );
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// The fields ID3v1 holds, with the values of [`full_id3v1`] and
/// [`full_id3v2`].
fn id3v1_fields() -> [(TagField, &'static str); 7] {
    [
        (TagField::Title, "Title"),
        (TagField::Artist, "Artist"),
        (TagField::Album, "Album"),
        (TagField::Year, "2020"),
        (TagField::Comment, "Note"),
        (TagField::TrackNumber, "5"),
        (TagField::Genre, "Rock"),
    ]
}

/// Apply a plan that clears every field ID3v1 holds on a file with an ID3v2
/// tag, audio, `lyrics` and an ID3v1 tag, check that no field shows, undo it
/// and check that the fields show again. Returns the bytes of the file after
/// the write and after the undo.
fn clear_every_id3v1_field_and_undo(lyrics: &[u8], at: &str) -> (Vec<u8>, Vec<u8>) {
    let bytes = [full_id3v2(), mpeg_audio(), lyrics.to_vec(), full_id3v1()].concat();
    let path = TempFile::new("clear-id3v1", "mp3", &bytes);
    let fields = id3v1_fields();
    assert_eq!(
        TagEngine::read(&path)
            .unwrap_or_else(|err| panic!("{at}: {err}"))
            .tags,
        map(&fields),
        "{at}: the fixture is off"
    );
    let plan = ChangePlan {
        description: "Clear tags".to_string(),
        changes: vec![FileChange {
            path: path.to_path_buf(),
            tag_changes: fields
                .iter()
                .map(|(field, value)| FieldChange {
                    field: field.clone(),
                    old: Some(value.to_string()),
                    new: None,
                })
                .collect(),
            ..FileChange::default()
        }],
        ..ChangePlan::default()
    };
    let mut journal = VecJournal::new();
    let batch = Executor::apply(&plan, &mut journal, &roots())
        .unwrap_or_else(|err| panic!("{at}: the write failed: {err:?}"));
    let cleared = path.bytes();
    assert_eq!(
        TagEngine::read(&path)
            .unwrap_or_else(|err| panic!("{at}: {err}"))
            .tags,
        BTreeMap::new(),
        "{at}: fields show after they were cleared"
    );
    Executor::undo(&mut journal, batch.id, &roots())
        .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
    assert_eq!(
        TagEngine::read(&path)
            .unwrap_or_else(|err| panic!("{at}: {err}"))
            .tags,
        map(&fields),
        "{at}: the undo did not bring the fields back"
    );
    (cleared, path.bytes())
}

/// The audio, then `lyrics` byte for byte, somewhere in `file`.
fn assert_lyrics_after_the_audio(file: &[u8], audio: &[u8], lyrics: &[u8], at: &str) {
    assert_eq!(
        count(file, lyrics),
        1,
        "{at}: the Lyrics3 block is not kept byte for byte"
    );
    let lyrics_at = file
        .windows(lyrics.len())
        .position(|window| window == lyrics)
        .unwrap();
    assert_eq!(
        &file[lyrics_at - audio.len()..lyrics_at],
        audio,
        "{at}: the audio before the Lyrics3 block changed"
    );
}

/// A write that clears every field the ID3v1 tag holds, on a file with an
/// ID3v2 tag, audio, a Lyrics3 block and an ID3v1 tag: the Lyrics3 block and
/// the audio stay, and after the undo the fields show again, with the block
/// and the audio still in place. Criterion 10 does not ask this undo to bring
/// the ID3v1 tag back: that it does not is older than the upgrade and has its
/// own issue.
#[test]
fn c10_a_write_that_clears_every_id3v1_field_keeps_the_lyrics3_block() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    let audio = mpeg_audio();
    for (version, lyrics) in lyrics_versions() {
        run_case(&mut failed, || {
            let (cleared, undone) = clear_every_id3v1_field_and_undo(&lyrics, version);
            assert_lyrics_after_the_audio(
                &cleared,
                &audio,
                &lyrics,
                &format!("{version}, cleared"),
            );
            assert_lyrics_after_the_audio(&undone, &audio, &lyrics, &format!("{version}, undone"));
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

// Criterion 11: an MP3 with a damaged Lyrics3 block.

/// The damaged Lyrics3 blocks criterion 11 names.
fn damaged_lyrics() -> Vec<(&'static str, Vec<u8>)> {
    // A v2 block with `fields` after `LYRICSBEGIN` and a size that states them.
    let v2 = |fields: &[u8]| {
        let content = [b"LYRICSBEGIN".as_slice(), fields].concat();
        let size = format!("{:06}", content.len());
        [content, size.into_bytes(), b"LYRICS200".to_vec()].concat()
    };
    vec![
        ("no LYRICSBEGIN", {
            let fields = b"LYR00011hello world".to_vec();
            let size = format!("{:06}", fields.len() + 11);
            [fields, size.into_bytes(), b"LYRICS200".to_vec()].concat()
        }),
        (
            "a field size that is not a number",
            v2(b"IND0000210LYR00x10hello world"),
        ),
        (
            "a field size past the block",
            v2(b"IND0000210LYR99999hello world"),
        ),
        ("a v1 block of 6000 bytes", lyrics3v1(&"la ".repeat(2000))),
    ]
}

/// Each damaged block between the audio and an ID3v1 tag with a title and an
/// artist, with and without an ID3v2 tag in front: the file opens with the
/// fields of its ID3 tags (0.25.5 reads no Lyrics3 block of an MP3). A write
/// either succeeds and the file opens with the new value, its audio kept, or
/// fails and leaves the file byte for byte.
#[test]
fn c11_an_mp3_with_a_damaged_lyrics3_block_opens_and_a_write_lands_or_leaves_it() {
    let _turn = Preferences::take();
    let audio = mpeg_audio();
    let v1 = id3v1("Title", "Artist", "", "", "", 0, 255);
    let v2 = id3_tag(
        3,
        &[
            id3_frame(3, b"TIT2", &latin1("Title")),
            id3_frame(3, b"TPE1", &latin1("Artist")),
        ],
    );
    let expected = map(&[(TagField::Title, "Title"), (TagField::Artist, "Artist")]);
    let mut wrong = Vec::new();
    for (damage, block) in damaged_lyrics() {
        for with_id3v2 in [false, true] {
            let at = format!("{damage}, ID3v2 {with_id3v2}");
            let head = if with_id3v2 { v2.clone() } else { Vec::new() };
            let bytes = [head, audio.clone(), block.clone(), v1.clone()].concat();
            let path = TempFile::new("damaged-lyrics3", "mp3", &bytes);

            let file = match TagEngine::read(&path) {
                Ok(file) => file,
                Err(err) => {
                    wrong.push(format!("{at}: does not open: {err}"));
                    continue;
                }
            };
            if file.format != AudioFormat::Mp3 || file.tags != expected {
                wrong.push(format!(
                    "{at}: opens as {:?} with {:?}",
                    file.format, file.tags
                ));
                continue;
            }

            let mut tags = file.tags.clone();
            tags.insert(TagField::Artist, "New Artist".to_string());
            let written = TagEngine::write(&TrackFile {
                path: path.to_path_buf(),
                format: file.format,
                tags,
            });
            let after = path.bytes();
            let reread = TagEngine::read(&path);
            match (&written, reread) {
                (_, Err(err)) => wrong.push(format!(
                    "{at}: does not open after a write that returned {written:?}: {err}"
                )),
                (Err(err), Ok(_)) => {
                    if after != bytes {
                        wrong.push(format!("{at}: a failed write ({err}) changed the file"));
                    }
                }
                (Ok(()), Ok(reread)) => {
                    let new = map(&[(TagField::Title, "Title"), (TagField::Artist, "New Artist")]);
                    if reread.format != AudioFormat::Mp3 || reread.tags != new {
                        wrong.push(format!(
                            "{at}: after the write opens as {:?} with {:?}",
                            reread.format, reread.tags
                        ));
                    }
                    if count(&after, &audio) != 1 {
                        wrong.push(format!("{at}: the write changed the audio"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Criterion 11 with #686: each damaged block between the audio and an ID3v1
/// tag with an artist, behind an ID3v2.3 tag whose `TIT2` is UTF-16 with no
/// byte order mark, which the backend cannot decode. #686 reads such text in
/// the order its zero bytes point to, and Cyrillic text has none, so it is
/// written little-endian here. The file opens with the title `Тест`, and every
/// value it shows comes from its ID3 tags. A write either succeeds, and
/// the file opens with the new value, the title, the damaged block and the
/// audio unchanged, or fails and leaves the file byte for byte.
#[test]
fn c11_a_damaged_lyrics3_block_beside_an_undecodable_id3v2_frame_opens_and_a_write_lands_or_leaves_it(
) {
    let _turn = Preferences::take();
    let audio = mpeg_audio();
    let v1 = id3v1("", "Artist", "", "", "", 0, 255);
    let mut title = vec![1];
    title.extend("Тест".encode_utf16().flat_map(u16::to_le_bytes));
    let v2 = id3_tag(3, &[id3_frame(3, b"TIT2", &title)]);
    let allowed = map(&[(TagField::Title, "Тест"), (TagField::Artist, "Artist")]);
    let mut wrong = Vec::new();
    for (damage, block) in damaged_lyrics() {
        let at = damage;
        let bytes = [v2.clone(), audio.clone(), block.clone(), v1.clone()].concat();
        let path = TempFile::new("damaged-lyrics3-686", "mp3", &bytes);

        let file = match TagEngine::read(&path) {
            Ok(file) => file,
            Err(err) => {
                wrong.push(format!("{at}: does not open: {err}"));
                continue;
            }
        };
        let foreign: Vec<_> = file
            .tags
            .iter()
            .filter(|(field, value)| allowed.get(*field) != Some(*value))
            .collect();
        if file.format != AudioFormat::Mp3
            || file.tags.get(&TagField::Title).map(String::as_str) != Some("Тест")
            || !foreign.is_empty()
        {
            wrong.push(format!(
                "{at}: opens as {:?} with {:?}",
                file.format, file.tags
            ));
            continue;
        }

        let mut tags = file.tags.clone();
        tags.insert(TagField::Artist, "New Artist".to_string());
        let written = TagEngine::write(&TrackFile {
            path: path.to_path_buf(),
            format: file.format,
            tags,
        });
        let after = path.bytes();
        match (&written, TagEngine::read(&path)) {
            (_, Err(err)) => wrong.push(format!(
                "{at}: does not open after a write that returned {written:?}: {err}"
            )),
            (Err(err), Ok(_)) => {
                if after != bytes {
                    wrong.push(format!("{at}: a failed write ({err}) changed the file"));
                }
            }
            (Ok(()), Ok(reread)) => {
                if reread.format != AudioFormat::Mp3
                    || reread.tags.get(&TagField::Title).map(String::as_str) != Some("Тест")
                    || reread.tags.get(&TagField::Artist).map(String::as_str) != Some("New Artist")
                {
                    wrong.push(format!(
                        "{at}: after the write opens as {:?} with {:?}",
                        reread.format, reread.tags
                    ));
                }
                match after
                    .windows(block.len())
                    .position(|window| window == block.as_slice())
                {
                    Some(block_at) if count(&after, &block) == 1 => {
                        if block_at < audio.len()
                            || after[block_at - audio.len()..block_at] != audio
                        {
                            wrong.push(format!("{at}: the write changed the audio"));
                        }
                    }
                    _ => wrong.push(format!(
                        "{at}: the write did not keep the Lyrics3 block byte for byte"
                    )),
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Criterion 12: the snapshot of an AIFF text block holds the COMT comment.

/// An AIFF whose only tag is its text chunks, a `COMT` among them: the
/// snapshot of the block holds the comment, and after the block is removed
/// and the removal undone, the comment shows again. By the engine's block
/// calls and by the executor.
#[test]
fn c12_an_aiff_text_snapshot_holds_the_comt_comment_and_undo_brings_it_back() {
    let _turn = Preferences::take();
    let bytes = aiff(&[
        (b"NAME", b"Old title"),
        (b"AUTH", b"Artist"),
        (b"COMT", &comt("A COMT note")),
    ]);
    let shown = map(&[
        (TagField::Title, "Old title"),
        (TagField::Artist, "Artist"),
        (TagField::Comment, "A COMT note"),
    ]);

    for by_executor in [false, true] {
        let at = if by_executor { "executor" } else { "engine" };
        let path = TempFile::new("aiff-text-snapshot", "aiff", &bytes);
        let snapshot = TagEngine::read_block(&path, TagBlockKind::AiffText)
            .unwrap_or_else(|err| panic!("{at}: {err}"))
            .unwrap_or_else(|| panic!("{at}: no AIFF text block"));
        assert_eq!(
            snapshot.tags.get(&TagField::Comment).map(String::as_str),
            Some("A COMT note"),
            "{at}: the snapshot of the block lacks the COMT comment: {:?}",
            snapshot.tags
        );

        if by_executor {
            let plan = ChangePlan {
                description: "Remove AIFF text".to_string(),
                changes: vec![FileChange {
                    path: path.to_path_buf(),
                    block_changes: vec![BlockChange::removal(TagBlockKind::AiffText, snapshot)],
                    ..FileChange::default()
                }],
                ..ChangePlan::default()
            };
            let mut journal = VecJournal::new();
            let batch = Executor::apply(&plan, &mut journal, &roots())
                .unwrap_or_else(|err| panic!("{at}: the removal failed: {err:?}"));
            assert!(
                chunk_bodies(&path.bytes(), b"COMT").is_empty(),
                "{at}: the removal left the COMT chunk"
            );
            Executor::undo(&mut journal, batch.id, &roots())
                .unwrap_or_else(|err| panic!("{at}: the undo failed: {err:?}"));
        } else {
            TagEngine::remove_block(&path, TagBlockKind::AiffText)
                .unwrap_or_else(|err| panic!("{at}: the removal failed: {err}"));
            assert!(
                chunk_bodies(&path.bytes(), b"COMT").is_empty(),
                "{at}: the removal left the COMT chunk"
            );
            TagEngine::restore_block(&path, TagBlockKind::AiffText, &snapshot)
                .unwrap_or_else(|err| panic!("{at}: the restore failed: {err}"));
        }

        let after = path.bytes();
        assert_eq!(chunk_bodies(&after, b"SSND"), vec![aiff_sound()], "{at}");
        let reread = TagEngine::read(&path).unwrap_or_else(|err| panic!("{at}: {err}"));
        assert_eq!(reread.tags, shown, "{at}: after the undo");
    }
}
