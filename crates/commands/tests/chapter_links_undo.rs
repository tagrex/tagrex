//! #1021 through the operations a person runs: the `WXXX` frames (user-defined
//! links) inside `CHAP` and `CTOC` frames stay over an apply, and an undo, after
//! a restart too, gives back every one of them, with the rest of each chapter.
//!
//! The tag library reads one such frame per description, inside a chapter as
//! well, so the chapters are read from the bytes here, by the rules of the
//! ID3v2.3 and ID3v2.4 standards and of the ID3v2 Chapter Frame Addendum. What a
//! write alone does to them is covered in `crates/core/tests/chapter_links.rs`.
//! The write revision and the code page are process-wide, so the tests take
//! turns.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use tagrex_commands::{App, CoverArtDto, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{Id3v2Revision, TagEngine, TagField};

static TURN: Mutex<()> = Mutex::new(());

struct Library {
    dir: PathBuf,
    app: App,
    write_v23: bool,
    _turn: MutexGuard<'static, ()>,
}

impl Library {
    fn open(name: &str) -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "tagrex-chapter-links-undo-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::open(dir.clone(), &dir.join("journal.sqlite")).unwrap();
        let library = Self {
            dir,
            app,
            write_v23: false,
            _turn: turn,
        };
        library.set_up();
        library
    }

    fn set_up(&self) {
        self.app.apply_settings(&SettingsDto {
            legacy_code_page: "windows-1251".to_string(),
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

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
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

/// The file types that carry ID3v2, as #1010 lists them.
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

fn frame_bytes(version: u8, id: &[u8; 4], body: &[u8]) -> Vec<u8> {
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

type Frame = ([u8; 4], Vec<u8>);

/// An ID3v2 tag of the given minor version, `unsynchronised` as a whole, which
/// this keeps to 2.3, where the standard does it to the whole tag.
fn tag(version: u8, unsynchronised: bool, frames: &[Frame]) -> Vec<u8> {
    assert!(version == 3 || !unsynchronised);
    let mut content = Vec::new();
    for (id, body) in frames {
        content.extend(frame_bytes(version, id, body));
    }
    if unsynchronised {
        let plain = std::mem::take(&mut content);
        for (i, byte) in plain.iter().enumerate() {
            content.push(*byte);
            let next = plain.get(i + 1).copied();
            if *byte == 0xFF && next.is_none_or(|next| next == 0 || next >= 0xE0) {
                content.push(0);
            }
        }
    }
    content.extend([0; 16]);
    let flags = if unsynchronised { 0x80 } else { 0 };
    let mut out = vec![b'I', b'D', b'3', version, 0, flags];
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend(content);
    out
}

/// The encodings of a description: 0 Latin-1, 1 UTF-16 with a byte order
/// mark (both orders), 2 UTF-16BE without one and 3 UTF-8, the last two in
/// ID3v2.4 only.
#[derive(Debug, Clone, Copy)]
enum Text {
    Latin1,
    Utf16Le,
    Utf16Be,
    Utf16NoBom,
    Utf8,
}

/// A `WXXX` body: the encoding, the description in it, the URL in Latin-1.
fn link(text: Text, description: &str, url: &str) -> Frame {
    let wide = |bom: &[u8], bytes: fn(u16) -> [u8; 2]| {
        let mut out = bom.to_vec();
        out.extend(description.encode_utf16().flat_map(bytes));
        out.extend([0, 0]);
        out
    };
    let mut body = match text {
        Text::Latin1 => {
            let mut out = vec![0];
            out.extend(
                description
                    .chars()
                    .map(|c| u8::try_from(u32::from(c)).unwrap()),
            );
            out.push(0);
            out
        }
        Text::Utf16Le => [vec![1], wide(&[0xFF, 0xFE], u16::to_le_bytes)].concat(),
        Text::Utf16Be => [vec![1], wide(&[0xFE, 0xFF], u16::to_be_bytes)].concat(),
        Text::Utf16NoBom => [vec![2], wide(&[], u16::to_be_bytes)].concat(),
        Text::Utf8 => [&[3], description.as_bytes(), &[0]].concat(),
    };
    body.extend_from_slice(format!("https://example.com/{url}").as_bytes());
    (*b"WXXX", body)
}

fn latin1_text(id: &[u8; 4], text: &str) -> Frame {
    (*id, [&[0], text.as_bytes()].concat())
}

fn chap(version: u8, element: &str, times: [u32; 4], children: &[Frame]) -> Frame {
    let mut body = [element.as_bytes(), &[0]].concat();
    for value in times {
        body.extend_from_slice(&value.to_be_bytes());
    }
    for (id, child) in children {
        body.extend(frame_bytes(version, id, child));
    }
    (*b"CHAP", body)
}

fn ctoc(version: u8, element: &str, entries: &[&str], children: &[Frame]) -> Frame {
    let mut body = [element.as_bytes(), &[0, 0x03, entries.len() as u8]].concat();
    for entry in entries {
        body.extend_from_slice(entry.as_bytes());
        body.push(0);
    }
    for (id, child) in children {
        body.extend(frame_bytes(version, id, child));
    }
    (*b"CTOC", body)
}

/// "Кино" in cp1251 under a Latin-1 label, which "Fix encoding" rewrites.
const KINO: [u8; 5] = [0, 0xCA, 0xE8, 0xED, 0xEE];

/// A title, a cover and two links of the tag, a table of contents and two
/// chapters. The chapters hold links under shared descriptions in each
/// encoding the revision has, beside a title, a picture and a private frame.
fn frames(version: u8) -> Vec<Frame> {
    let mut first = vec![
        latin1_text(b"TIT2", "Chapter one"),
        link(Text::Latin1, "Shop", "ch1/shop/1"),
        (
            *b"APIC",
            b"\0image/png\0\x00\0\x89PNG\r\n\x1a\nchapter \xFF\xFE\0\xFF".to_vec(),
        ),
        link(Text::Utf16Le, "Магазин", "ch1/ru/1"),
        link(Text::Latin1, "Shop", "ch1/shop/2"),
        link(Text::Utf16Be, "Shop", "ch1/shop/3"),
        link(Text::Latin1, "", "ch1/empty/1"),
        link(Text::Utf16Le, "Магазин", "ch1/ru/2"),
        link(Text::Latin1, "", "ch1/empty/2"),
        (*b"PRIV", b"owner\0\x01\x02\xFF\0".to_vec()),
    ];
    let mut contents = vec![
        latin1_text(b"TIT2", "Contents"),
        link(Text::Latin1, "Shop", "toc/shop/1"),
        link(Text::Utf16Be, "Shop", "toc/shop/2"),
    ];
    if version == 4 {
        first.push(link(Text::Utf8, "Лейбл", "ch1/label/1"));
        first.push(link(Text::Utf16NoBom, "Лейбл", "ch1/label/2"));
        contents.push(link(Text::Utf8, "Лейбл", "toc/label/1"));
        contents.push(link(Text::Utf8, "Лейбл", "toc/label/2"));
    }
    let second = [
        latin1_text(b"TIT2", "Chapter two"),
        link(Text::Utf16Le, "Shop", "ch2/shop/1"),
        link(Text::Utf16Le, "Shop", "ch2/shop/2"),
    ];
    vec![
        (*b"TIT2", KINO.to_vec()),
        link(Text::Latin1, "Shop", "top/shop/1"),
        (
            *b"APIC",
            b"\0image/png\0\x03\0\x89PNG\r\n\x1a\nold".to_vec(),
        ),
        ctoc(version, "toc", &["ch1", "ch2"], &contents),
        chap(
            version,
            "ch1",
            [0, 60_000, 0xFFFF_FFFF, 0xFFFF_FFFF],
            &first,
        ),
        chap(version, "ch2", [60_000, 120_000, 1_000, 2_000], &second),
        link(Text::Latin1, "Shop", "top/shop/2"),
    ]
}

/// The URLs under each description, in order.
type Links = BTreeMap<String, Vec<String>>;

fn links(expected: &[(&str, &[&str])]) -> Links {
    expected
        .iter()
        .map(|(description, urls)| {
            let urls = urls.iter().map(|url| format!("https://example.com/{url}"));
            (description.to_string(), urls.collect())
        })
        .collect()
}

/// What `frames(version)` holds, written out by hand.
fn expected(version: u8) -> Kept {
    let other = |id: &[u8; 4], content: Content| (*id, content);
    let text = |s: &str| Content::Text(s.to_string());
    let mut first = vec![
        ("", &["ch1/empty/1", "ch1/empty/2"][..]),
        ("Shop", &["ch1/shop/1", "ch1/shop/2", "ch1/shop/3"][..]),
        ("Магазин", &["ch1/ru/1", "ch1/ru/2"][..]),
    ];
    let mut contents = vec![("Shop", &["toc/shop/1", "toc/shop/2"][..])];
    if version == 4 {
        first.push(("Лейбл", &["ch1/label/1", "ch1/label/2"][..]));
        contents.push(("Лейбл", &["toc/label/1", "toc/label/2"][..]));
    }
    let elements = Elements::from([
        (
            "CHAP ch1".to_string(),
            Element {
                head: Head::Chapter {
                    times: [0, 60_000],
                    offsets: [0xFFFF_FFFF, 0xFFFF_FFFF],
                },
                links: links(&first),
                others: vec![
                    other(b"TIT2", text("Chapter one")),
                    other(
                        b"APIC",
                        Content::Bytes(
                            b"\0image/png\0\x00\0\x89PNG\r\n\x1a\nchapter \xFF\xFE\0\xFF".to_vec(),
                        ),
                    ),
                    other(b"PRIV", Content::Bytes(b"owner\0\x01\x02\xFF\0".to_vec())),
                ],
            },
        ),
        (
            "CHAP ch2".to_string(),
            Element {
                head: Head::Chapter {
                    times: [60_000, 120_000],
                    offsets: [1_000, 2_000],
                },
                links: links(&[("Shop", &["ch2/shop/1", "ch2/shop/2"])]),
                others: vec![other(b"TIT2", text("Chapter two"))],
            },
        ),
        (
            "CTOC toc".to_string(),
            Element {
                head: Head::Contents {
                    flags: 0x03,
                    entries: vec!["ch1".to_string(), "ch2".to_string()],
                },
                links: links(&contents),
                others: vec![other(b"TIT2", text("Contents"))],
            },
        ),
    ]);
    Kept {
        elements,
        links: links(&[("Shop", &["top/shop/1", "top/shop/2"])]),
    }
}

// Reading what is in a file.

/// The ID3v2 tag of `file` and, apart from it, everything else.
fn split(file: &[u8]) -> (Option<Vec<u8>>, Vec<u8>) {
    let little = file.starts_with(b"RIFF");
    if !little && !file.starts_with(b"FORM") {
        if !file.starts_with(b"ID3") {
            return (None, file.to_vec());
        }
        let size = from_syncsafe(&file[6..10]);
        let (tag, audio) = file.split_at(10 + size);
        return (Some(tag.to_vec()), audio.to_vec());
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
        let body = &file[pos + 8..pos + 8 + size];
        if file[pos..pos + 4].eq_ignore_ascii_case(b"ID3 ") {
            assert!(tag.replace(body.to_vec()).is_none(), "two ID3v2 chunks");
        } else {
            rest.extend_from_slice(&file[pos..pos + 4]);
            rest.extend_from_slice(body);
        }
        pos += 8 + size + size % 2;
    }
    (tag, rest)
}

fn audio_at(path: &Path) -> Vec<u8> {
    split(&std::fs::read(path).unwrap()).1
}

fn from_syncsafe(bytes: &[u8]) -> usize {
    bytes.iter().fold(0, |size, byte| {
        assert!(*byte < 0x80, "not a syncsafe size: {bytes:02X?}");
        size << 7 | usize::from(*byte)
    })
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

/// A frame's own body, by what its flags and the flags of the tag say was done
/// to it. A sub-frame takes no flag from the tag.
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

/// The frames in `content`, each with its own body; zero padding may follow
/// the last one.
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
        frames.push((id, frame_body(version, tag_flags, content[pos + 9], stored)));
        pos += 10 + size;
    }
    assert!(
        content[pos.min(content.len())..].iter().all(|b| *b == 0),
        "{what}: something that is not a frame after the last frame"
    );
    frames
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

/// The description and the URL of a `WXXX` body; the URL is ISO-8859-1.
fn parse_link(body: &[u8]) -> (String, String) {
    let (description, rest) = split_text(body[0], &body[1..]);
    let url = rest.split(|byte| *byte == 0).next().unwrap();
    (description, latin1(url))
}

fn links_in(frames: &[Frame]) -> Links {
    let mut links = Links::new();
    for (_, body) in frames.iter().filter(|(id, _)| id == b"WXXX") {
        let (description, url) = parse_link(body);
        links.entry(description).or_default().push(url);
    }
    links
}

/// A sub-frame that is not a link: a text frame by its text, any other by its
/// bytes.
#[derive(Debug, Clone, PartialEq)]
enum Content {
    Text(String),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
enum Head {
    Chapter { times: [u32; 2], offsets: [u32; 2] },
    Contents { flags: u8, entries: Vec<String> },
}

#[derive(Debug, Clone, PartialEq)]
struct Element {
    head: Head,
    links: Links,
    others: Vec<([u8; 4], Content)>,
}

/// Each `CHAP` and `CTOC` by its frame id and element id.
type Elements = BTreeMap<String, Element>;

#[derive(Debug, Clone, PartialEq)]
struct Kept {
    elements: Elements,
    links: Links,
}

fn element_of(version: u8, id: &[u8; 4], body: &[u8]) -> (String, Element) {
    let end = body.iter().position(|byte| *byte == 0).unwrap();
    let key = format!("{} {}", latin1(id), latin1(&body[..end]));
    let mut pos = end + 1;
    let head = if id == b"CHAP" {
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
    let children = frames_in(version, 0, &body[pos..], &key);
    let others = children
        .iter()
        .filter(|(id, _)| id != b"WXXX")
        .map(|(id, body)| {
            let content = if id[0] == b'T' && id != b"TXXX" {
                Content::Text(split_text(body[0], &body[1..]).0)
            } else {
                Content::Bytes(body.clone())
            };
            (*id, content)
        })
        .collect();
    let element = Element {
        head,
        links: links_in(&children),
        others,
    };
    (key, element)
}

/// The chapters and the links of the ID3v2 tag at `path`, none when it has no
/// such tag.
fn kept_at(path: &Path) -> Kept {
    let mut kept = Kept {
        elements: Elements::new(),
        links: Links::new(),
    };
    // An undo can leave an ID3v2 chunk with nothing in it, which is no tag.
    let tag = split(&std::fs::read(path).unwrap()).0.unwrap_or_default();
    if tag.is_empty() {
        return kept;
    }
    let (version, flags) = (tag[3], tag[5]);
    let mut content = tag[10..].to_vec();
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
    let frames = frames_in(version, flags, &content, "the tag");
    kept.links = links_in(&frames);
    for (id, body) in &frames {
        if id == b"CHAP" || id == b"CTOC" {
            let (key, element) = element_of(version, id, body);
            if version == 3 {
                for (child, body) in chapter_links(version, id, body) {
                    assert!(
                        body[0] <= 1,
                        "{key}: a {} in encoding {} in a 2.3 tag",
                        latin1(&child),
                        body[0]
                    );
                }
            }
            assert!(
                kept.elements.insert(key.clone(), element).is_none(),
                "two {key}"
            );
        }
    }
    kept
}

/// The `WXXX` sub-frames of a chapter frame.
fn chapter_links(version: u8, id: &[u8; 4], body: &[u8]) -> Vec<Frame> {
    let mut pos = body.iter().position(|b| *b == 0).unwrap() + 1;
    if id == b"CHAP" {
        pos += 16;
    } else {
        let count = body[pos + 1];
        pos += 2;
        for _ in 0..count {
            pos += body[pos..].iter().position(|b| *b == 0).unwrap() + 1;
        }
    }
    frames_in(version, 0, &body[pos..], "a chapter")
        .into_iter()
        .filter(|(id, _)| id == b"WXXX")
        .collect()
}

fn none() -> Kept {
    Kept {
        elements: Elements::new(),
        links: Links::new(),
    }
}

/// Asserts `kept_at(path)` is `expected`, a chapter at a time first, so that a
/// failure names the chapter and the part of it.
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
    assert_eq!(kept, *expected, "{label}");
}

fn title(path: &Path) -> Option<String> {
    TagEngine::read(path)
        .unwrap()
        .tags
        .get(&TagField::Title)
        .cloned()
}

// Operations.

fn retitle(app: &App, path: &Path, title: &str) -> PlanDto {
    app.preview_tag_edits(&[TagEditDto {
        path: path.to_string_lossy().into_owned(),
        field: TagField::Title.to_storage_key(),
        value: Some(title.to_string()),
    }])
    .unwrap()
}

/// What an operation leaves of the ID3v2 tag.
#[derive(Debug, Clone, Copy, PartialEq)]
enum After {
    Kept,
    Removed,
}

/// Apply what `preview` plans to one file of each type, revision and setting,
/// and undo it, half of the time in a new session. The chapter links are all
/// there when the tag is kept, gone with it when it is not, and back, with the
/// rest of each chapter, after the undo; the edit that follows neither loses
/// nor adds any.
fn apply_and_undo(
    name: &str,
    extensions: &[&str],
    after: After,
    preview: impl Fn(&App, &Path) -> PlanDto,
) {
    let mut library = Library::open(name);
    for extension in extensions {
        for (version, unsynchronised) in [(3, false), (3, true), (4, false)] {
            for write_v23 in [false, true] {
                let label = format!(
                    "{extension}, 2.{version}, unsynchronised: {unsynchronised}, \
                     writing 2.3: {write_v23}"
                );
                library.write_v23(write_v23);
                let path = library.file(
                    &format!("track.{extension}"),
                    &audio_file(extension, &tag(version, unsynchronised, &frames(version))),
                );
                let expected = expected(version);
                check(&path, &expected, &format!("{label}: the fixture is off"));
                let audio = audio_at(&path);

                let plan = preview(&library.app, &path);
                assert_eq!(plan.changes.len(), 1, "{label}: nothing planned");
                let batch = library.app.apply(&plan).unwrap();
                match after {
                    After::Kept => {
                        check(&path, &expected, &format!("{label}: applied"));
                        assert!(audio_at(&path) == audio, "{label}: the audio changed");
                    }
                    After::Removed => {
                        assert_eq!(kept_at(&path), none(), "{label}: applied");
                    }
                }

                if write_v23 {
                    library.restart();
                }
                library.app.undo(batch.id).unwrap();
                check(&path, &expected, &format!("{label}: undone"));
                assert_eq!(title(&path).as_deref(), Some("Кино"), "{label}: undone");
                assert_eq!(
                    TagEngine::id3v2_revision(&path).unwrap(),
                    Some(if version == 3 {
                        Id3v2Revision::V3
                    } else {
                        Id3v2Revision::V4
                    }),
                    "{label}: undone"
                );
                assert!(audio_at(&path) == audio, "{label}: the audio changed");

                let next = retitle(&library.app, &path, "Next");
                library.app.apply(&next).unwrap();
                check(&path, &expected, &format!("{label}: edited after the undo"));
            }
        }
    }
}

#[test]
fn undo_of_an_edit_gives_back_every_chapter_link() {
    apply_and_undo("edit", &EXTENSIONS, After::Kept, |app, path| {
        retitle(app, path, "New")
    });
}

#[test]
fn undo_of_cleared_tags_gives_back_every_chapter_link() {
    apply_and_undo("clear", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_clear_tags(&[path.to_path_buf()]).unwrap()
    });
}

#[test]
fn undo_of_a_new_cover_gives_back_every_chapter_link() {
    let cover = CoverArtDto {
        mime: "image/png".to_string(),
        // The eight bytes a PNG starts with.
        data_base64: "iVBORw0KGgo=".to_string(),
        kind: "front".to_string(),
        description: String::new(),
    };
    apply_and_undo("cover", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_cover_embed(&[path.to_path_buf()], &cover)
            .unwrap()
    });
}

#[test]
fn undo_of_a_removed_cover_gives_back_every_chapter_link() {
    apply_and_undo("no-cover", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_cover_remove(&[path.to_path_buf()]).unwrap()
    });
}

#[test]
fn undo_of_a_revision_change_gives_back_every_chapter_link() {
    apply_and_undo("revision", &EXTENSIONS, After::Kept, |app, path| {
        let to = match TagEngine::id3v2_revision(path).unwrap() {
            Some(Id3v2Revision::V3) => "id3v24",
            _ => "id3v23",
        };
        app.preview_convert_tag_block(&[path.to_path_buf()], "id3v2", "id3v2", Some(to))
            .unwrap()
    });
}

#[test]
fn undo_of_fixed_encoding_gives_back_every_chapter_link() {
    apply_and_undo("encoding", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_fix_encoding(&[path.to_path_buf()]).unwrap()
    });
}

#[test]
fn undo_of_a_removed_tag_gives_back_every_chapter_link() {
    apply_and_undo("remove", &EXTENSIONS, After::Removed, |app, path| {
        app.preview_remove_tag_block(&[path.to_path_buf()], "id3v2")
            .unwrap()
    });
}

/// A conversion into another kind of tag drops the ID3v2 one as well.
#[test]
fn undo_of_a_conversion_away_from_id3v2_gives_back_every_chapter_link() {
    apply_and_undo("convert", &["mp3"], After::Removed, |app, path| {
        app.preview_convert_tag_block(&[path.to_path_buf()], "id3v2", "ape", None)
            .unwrap()
    });
}

/// #1010 criterion 6 through the app: a tag removed in one batch, and a new one
/// made by the next. The chapter links come back when the removal is undone,
/// not before.
#[test]
fn chapter_links_of_a_removed_tag_come_back_with_its_undo_alone() {
    let mut library = Library::open("remove-then-edit");
    for extension in EXTENSIONS {
        let path = library.file(
            &format!("track.{extension}"),
            &audio_file(extension, &tag(4, false, &frames(4))),
        );
        let plan = library
            .app
            .preview_remove_tag_block(std::slice::from_ref(&path), "id3v2")
            .unwrap();
        let removal = library.app.apply(&plan).unwrap();
        let plan = retitle(&library.app, &path, "New");
        let edit = library.app.apply(&plan).unwrap();
        assert_eq!(title(&path).as_deref(), Some("New"), "{extension}");
        assert_eq!(kept_at(&path), none(), "{extension}: edited");

        library.app.undo(edit.id).unwrap();
        assert_eq!(kept_at(&path), none(), "{extension}: edit undone");
        library.app.undo(removal.id).unwrap();
        check(&path, &expected(4), &format!("{extension}: removal undone"));
    }
}

/// A batch of three files cancelled once the first is written is rolled back,
/// and "the library is left as it was" (#441) goes for the chapter links too.
#[test]
fn a_cancelled_batch_leaves_every_chapter_link() {
    let mut library = Library::open("cancel");
    for remove in [false, true] {
        for extension in EXTENSIONS {
            let label = format!("{extension}, removing: {remove}");
            let bytes = audio_file(extension, &tag(3, false, &frames(3)));
            let paths: Vec<PathBuf> = (1..=3)
                .map(|n| library.file(&format!("{n}.{extension}"), &bytes))
                .collect();
            let plan = if remove {
                library
                    .app
                    .preview_remove_tag_block(&paths, "id3v2")
                    .unwrap()
            } else {
                let edits: Vec<TagEditDto> = paths
                    .iter()
                    .map(|path| TagEditDto {
                        path: path.to_string_lossy().into_owned(),
                        field: TagField::Title.to_storage_key(),
                        value: Some("New".to_string()),
                    })
                    .collect();
                library.app.preview_tag_edits(&edits).unwrap()
            };
            assert_eq!(plan.changes.len(), 3, "{label}");

            let cancel = AtomicBool::new(false);
            let outcome = library.app.apply_with(
                &plan,
                &mut |_| {
                    let written = paths
                        .iter()
                        .any(|path| std::fs::read(path).unwrap() != bytes);
                    if written {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
                &cancel,
            );
            assert!(outcome.is_err(), "{label}: the cancel came too late");
            assert!(cancel.load(Ordering::Relaxed), "{label}: {outcome:?}");
            for path in &paths {
                check(path, &expected(3), &label);
                assert_eq!(title(path).as_deref(), Some("Кино"), "{label}");
            }
        }
    }
}
