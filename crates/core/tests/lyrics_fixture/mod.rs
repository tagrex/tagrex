//! Files with lyrics for the tests of #1034, built from bytes by the rules of
//! each format, and readers that take the tags of a written file apart by the
//! same rules. The readers do not use the app or its tag library, so what they
//! find is what another tagger finds in the file.
//!
//! The standard places of the lyrics come from #1034: `USLT` in ID3v2 (MP3,
//! AAC, AIFF, WAV), `LYRICS` in Vorbis comments (FLAC, Ogg Vorbis, Opus),
//! `©lyr` in MP4, `Lyrics` in APEv2 (WavPack, Monkey's Audio, Musepack) and the
//! `LYRICS` `SimpleTag` in Matroska. The layouts come from the ID3v2.3 and
//! ID3v2.4 standards, the Vorbis comment and Ogg specifications, the FLAC
//! format, ISO/IEC 14496-12 and the iTunes metadata atoms, the APEv2
//! specification, the Monkey's Audio and Musepack SV8 headers, RIFF and IFF,
//! and RFC 9559 (Matroska) by way of `mka_fixture`.
//!
//! Shared by `crates/core/tests/lyrics_field.rs` and
//! `crates/commands/tests/lyrics_undo.rs`. Each test binary uses a different
//! part of it. The crate root of both must have `mod mka_fixture;`.
#![allow(dead_code)]

use crate::mka_fixture as mkaf;

// ---------------------------------------------------------------------------
// The formats
// ---------------------------------------------------------------------------

/// Every format #1034 names, MKA included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mp3,
    Aac,
    Aiff,
    Wav,
    Flac,
    Ogg,
    Opus,
    M4a,
    WavPack,
    Ape,
    Mpc,
    Mka,
}

/// How a format keeps its tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Id3v2,
    Vorbis,
    Mp4,
    Ape,
    Matroska,
}

pub const ALL: [Kind; 12] = [
    Kind::Mp3,
    Kind::Aac,
    Kind::Aiff,
    Kind::Wav,
    Kind::Flac,
    Kind::Ogg,
    Kind::Opus,
    Kind::M4a,
    Kind::WavPack,
    Kind::Ape,
    Kind::Mpc,
    Kind::Mka,
];

pub const ID3V2_KINDS: [Kind; 4] = [Kind::Mp3, Kind::Aac, Kind::Aiff, Kind::Wav];

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Kind::Mp3 => "mp3",
            Kind::Aac => "aac",
            Kind::Aiff => "aiff",
            Kind::Wav => "wav",
            Kind::Flac => "flac",
            Kind::Ogg => "ogg",
            Kind::Opus => "opus",
            Kind::M4a => "m4a",
            Kind::WavPack => "wv",
            Kind::Ape => "ape",
            Kind::Mpc => "mpc",
            Kind::Mka => "mka",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Kind::Mp3 | Kind::Aac | Kind::Aiff | Kind::Wav => Family::Id3v2,
            Kind::Flac | Kind::Ogg | Kind::Opus => Family::Vorbis,
            Kind::M4a => Family::Mp4,
            Kind::WavPack | Kind::Ape | Kind::Mpc => Family::Ape,
            Kind::Mka => Family::Matroska,
        }
    }
}

/// One tag item that is not the lyrics, in whatever form the family takes.
#[derive(Debug, Clone)]
pub enum Extra {
    /// A plain text item under the family's own name for it: an ID3v2 frame
    /// id (`TIT2`), a Vorbis name, an MP4 atom name, an APE key, a Matroska
    /// tag name.
    Text(&'static str, String),
    /// A user-defined text item: `TXXX` in ID3v2, a freeform
    /// `----:com.apple.iTunes:<name>` atom in MP4, the plain name elsewhere.
    User(&'static str, String),
    /// A whole ID3v2 frame: its id and its body.
    Id3Frame([u8; 4], Vec<u8>),
}

/// The title item of `family`, for an `Extra`.
pub fn title_item(family: Family, title: &str) -> Extra {
    let name = match family {
        Family::Id3v2 => "TIT2",
        Family::Vorbis => "TITLE",
        Family::Mp4 => "\u{a9}nam",
        Family::Ape => "Title",
        Family::Matroska => "TITLE",
    };
    Extra::Text(name, title.to_string())
}

/// A file of `kind` with `lyrics` in the standard place (none when `None`),
/// a title and `extra` items. In ID3v2 the lyrics are one `USLT` frame in
/// UTF-16, language `eng`, no description.
pub fn file_with_lyrics(kind: Kind, lyrics: Option<&str>, extra: &[Extra]) -> Vec<u8> {
    let mut items = vec![title_item(kind.family(), "Seed Title")];
    items.extend(extra.iter().cloned());
    match kind.family() {
        Family::Id3v2 => {
            let mut frames: Vec<Vec<u8>> = items.iter().map(|item| id3_extra(4, item)).collect();
            if let Some(text) = lyrics {
                frames.push(id3_frame(4, b"USLT", &uslt_utf16(b"eng", "", text)));
            }
            id3_file(kind, &id3_tag(4, &frames))
        }
        Family::Vorbis => {
            let mut comments: Vec<String> = items.iter().map(vorbis_extra).collect();
            if let Some(text) = lyrics {
                comments.push(format!("LYRICS={text}"));
            }
            vorbis_file(kind, &comments)
        }
        Family::Mp4 => {
            let mut atoms: Vec<Vec<u8>> = items.iter().map(mp4_extra).collect();
            if let Some(text) = lyrics {
                atoms.push(ilst_text_atom(b"\xa9lyr", text));
            }
            m4a_with(&atoms.concat())
        }
        Family::Ape => {
            let mut list: Vec<(String, Vec<u8>, u32)> = items
                .iter()
                .map(|item| match item {
                    Extra::Text(name, value) | Extra::User(name, value) => {
                        (name.to_string(), value.as_bytes().to_vec(), 0)
                    }
                    Extra::Id3Frame(..) => panic!("an ID3v2 frame in an APE tag"),
                })
                .collect();
            if let Some(text) = lyrics {
                list.push(("Lyrics".to_string(), text.as_bytes().to_vec(), 0));
            }
            ape_family_file(kind, &list)
        }
        Family::Matroska => {
            let mut simples: Vec<Vec<u8>> = items
                .iter()
                .map(|item| match item {
                    Extra::Text(name, value) | Extra::User(name, value) => {
                        mkaf::simple(name, value)
                    }
                    Extra::Id3Frame(..) => panic!("an ID3v2 frame in a Matroska tag"),
                })
                .collect();
            if let Some(text) = lyrics {
                simples.push(mkaf::simple("LYRICS", text));
            }
            mka_file(&simples)
        }
    }
}

// ---------------------------------------------------------------------------
// Containers
// ---------------------------------------------------------------------------

/// Twenty silent MPEG-1 Layer III frames (128 kbps, 44.1 kHz).
pub fn mpeg_audio() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat(20)
}

/// Twenty 100-byte ADTS frames (MPEG-4 AAC LC, 44.1 kHz, stereo).
pub fn adts_audio() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xF1, 0x50, 0x80, 0x0C, 0x9F, 0xFC];
    frame.resize(100, 0);
    frame.repeat(20)
}

pub fn iff_chunk(id: &[u8; 4], body: &[u8], little: bool) -> Vec<u8> {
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

/// A file of an ID3v2 `kind` with `tag` as its ID3v2 tag: in front of the
/// audio of an MP3 or an AAC, in an `ID3 ` chunk after the audio of an AIFF,
/// in an `id3 ` chunk after the audio of a WAV.
pub fn id3_file(kind: Kind, tag: &[u8]) -> Vec<u8> {
    match kind {
        Kind::Mp3 => [tag, &mpeg_audio()].concat(),
        Kind::Aac => [tag, &adts_audio()].concat(),
        Kind::Aiff => {
            let mut comm = vec![0, 1];
            comm.extend_from_slice(&800u32.to_be_bytes());
            comm.extend_from_slice(&[0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
            let mut ssnd = vec![0; 8];
            ssnd.extend((0..800).map(|i| (i % 251) as u8));
            let body = [
                b"AIFF".to_vec(),
                iff_chunk(b"COMM", &comm, false),
                iff_chunk(b"SSND", &ssnd, false),
                iff_chunk(b"ID3 ", tag, false),
            ];
            iff_chunk(b"FORM", &body.concat(), false)
        }
        Kind::Wav => {
            let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
            let samples: Vec<u8> = (0..800).map(|i| (i % 251) as u8).collect();
            let body = [
                b"WAVE".to_vec(),
                iff_chunk(b"fmt ", &format, true),
                iff_chunk(b"data", &samples, true),
                iff_chunk(b"id3 ", tag, true),
            ];
            iff_chunk(b"RIFF", &body.concat(), true)
        }
        other => panic!("{other:?} has no ID3v2 tag"),
    }
}

// ---------------------------------------------------------------------------
// ID3v2, by the ID3v2.3 and ID3v2.4 standards
// ---------------------------------------------------------------------------

pub fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

pub fn from_syncsafe(bytes: &[u8]) -> Result<usize, String> {
    bytes.iter().try_fold(0, |size, byte| {
        if *byte < 0x80 {
            Ok(size << 7 | usize::from(*byte))
        } else {
            Err(format!("not a syncsafe number: {bytes:02X?}"))
        }
    })
}

/// One frame of an ID3v2 tag of the minor `version`, no flags.
pub fn id3_frame(version: u8, id: &[u8; 4], body: &[u8]) -> Vec<u8> {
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
pub fn id3_tag(version: u8, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut content = frames.concat();
    content.extend([0; 64]);
    let mut out = vec![b'I', b'D', b'3', version, 0, 0];
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend(content);
    out
}

/// UTF-16 with a little-endian byte order mark, unterminated.
pub fn utf16(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// Text as ISO-8859-1 bytes. Panics on a character it has no byte for.
pub fn latin1_bytes(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 text"))
        .collect()
}

/// Cyrillic in windows-1251 (the code page table: А..я are 0xC0..0xFF, Ё is
/// 0xA8, ё is 0xB8), ASCII as itself.
pub fn cp1251(text: &str) -> Vec<u8> {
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

/// A text frame body (`T***`) in UTF-16.
pub fn text_utf16(text: &str) -> Vec<u8> {
    [vec![1], utf16(text)].concat()
}

/// A `TXXX` body in UTF-16: description, then value.
pub fn txxx_utf16(description: &str, value: &str) -> Vec<u8> {
    [vec![1], utf16(description), vec![0, 0], utf16(value)].concat()
}

/// A `USLT` body in UTF-16 (encoding 1): language, description, text.
pub fn uslt_utf16(language: &[u8; 3], description: &str, text: &str) -> Vec<u8> {
    [
        vec![1],
        language.to_vec(),
        utf16(description),
        vec![0, 0],
        utf16(text),
    ]
    .concat()
}

/// A `USLT` body in ISO-8859-1 (encoding 0) with `text` as raw bytes, which
/// is how cp1251 lyrics arrive from older rippers.
pub fn uslt_latin1_raw(language: &[u8; 3], description: &str, text: &[u8]) -> Vec<u8> {
    [
        vec![0],
        language.to_vec(),
        latin1_bytes(description),
        vec![0],
        text.to_vec(),
    ]
    .concat()
}

/// A `USLT` body in UTF-8 (encoding 3, ID3v2.4 only).
pub fn uslt_utf8(language: &[u8; 3], description: &str, text: &str) -> Vec<u8> {
    [
        vec![3],
        language.to_vec(),
        description.as_bytes().to_vec(),
        vec![0],
        text.as_bytes().to_vec(),
    ]
    .concat()
}

/// A `SYLT` body: ISO-8859-1, language `eng`, time stamps in milliseconds,
/// content type 1 (lyrics), descriptor `Sync`, and two lines at 1 s and 2 s.
pub fn sylt_body() -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(b"eng");
    out.push(2);
    out.push(1);
    out.extend_from_slice(b"Sync\0");
    for (text, at) in [("First sung line", 1000u32), ("Second sung line", 2000)] {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
        out.extend_from_slice(&at.to_be_bytes());
    }
    out
}

fn id3_extra(version: u8, item: &Extra) -> Vec<u8> {
    match item {
        Extra::Text(id, value) => {
            let id: [u8; 4] = id.as_bytes().try_into().expect("a four-letter frame id");
            id3_frame(version, &id, &text_utf16(value))
        }
        Extra::User(name, value) => id3_frame(version, b"TXXX", &txxx_utf16(name, value)),
        Extra::Id3Frame(id, body) => id3_frame(version, id, body),
    }
}

/// The ID3v2 tag of `file`, at its start or in the `ID3 `/`id3 ` chunk of an
/// AIFF or a WAV, and everything else (the audio and the other chunks).
pub fn split_id3(file: &[u8]) -> Result<(Option<Vec<u8>>, Vec<u8>), String> {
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

/// One ID3v2 frame: its id and its body as it was before the flags of the
/// tag and the frame were applied.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id3Frame {
    pub id: String,
    pub body: Vec<u8>,
}

/// The minor version and the frames of the ID3v2 tag of `file`, by the
/// standards. An error is what a reader that follows them stops at.
pub fn id3_frames(file: &[u8]) -> Result<Option<(u8, Vec<Id3Frame>)>, String> {
    let Some(tag) = split_id3(file)?.0 else {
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
        content = resynchronise(&content);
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
    while pos + 10 <= content.len() && content[pos] != 0 {
        let header = &content[pos..pos + 10];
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
            frames.push(Id3Frame {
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
            if format & 0x01 != 0 {
                body = &body[4..];
            }
            let body = if format & 0x02 != 0 || tag_unsync {
                resynchronise(body)
            } else {
                body.to_vec()
            };
            frames.push(Id3Frame { id, body });
        }
        pos += 10 + size;
    }
    Ok(Some((version, frames)))
}

/// How ISO-8859-1 bytes are read: as the standard says, or in a code page.
pub type Latin1 = fn(&[u8]) -> String;

pub fn as_latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

pub fn as_cp1251(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| match *b {
            0x00..=0x7F => char::from(*b),
            0xA8 => 'Ё',
            0xB8 => 'ё',
            0xC0..=0xFF => char::from_u32(u32::from('А') + u32::from(*b - 0xC0)).unwrap(),
            other => panic!("{other:#04X} is not in the fixture's code page table"),
        })
        .collect()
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

/// One terminated string in `encoding`, and what follows it. A string with
/// no terminator runs to the end.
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

/// The text that ends a frame: all of it, without one terminator at its end
/// (the standards allow one).
fn final_text(encoding: u8, data: &[u8], latin1: Latin1) -> Result<String, String> {
    let wide = encoding == 1 || encoding == 2;
    let data = if wide && data.ends_with(&[0, 0]) && data.len().is_multiple_of(2) {
        &data[..data.len() - 2]
    } else if !wide && data.ends_with(&[0]) {
        &data[..data.len() - 1]
    } else {
        data
    };
    decode(encoding, data, latin1)
}

/// One `USLT` frame as the standard reads it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Uslt {
    pub language: String,
    pub description: String,
    pub text: String,
}

pub fn read_uslt(body: &[u8], latin1: Latin1) -> Result<Uslt, String> {
    if body.len() < 4 {
        return Err("a USLT frame too short for its language".to_string());
    }
    let encoding = body[0];
    let language = String::from_utf8_lossy(&body[1..4]).into_owned();
    let (description, rest) = terminated(encoding, &body[4..], latin1)?;
    let text = final_text(encoding, rest, latin1)?;
    Ok(Uslt {
        language,
        description,
        text,
    })
}

/// Every `USLT` frame of the ID3v2 tag of `file`, in file order.
pub fn uslt_frames(file: &[u8], latin1: Latin1) -> Vec<Uslt> {
    id3_frames(file)
        .unwrap_or_else(|why| panic!("the ID3v2 tag does not read: {why}"))
        .map(|(_, frames)| frames)
        .unwrap_or_default()
        .iter()
        .filter(|frame| frame.id == "USLT")
        .map(|frame| read_uslt(&frame.body, latin1).unwrap())
        .collect()
}

/// The bodies of every frame of the ID3v2 tag of `file` called `id`.
pub fn frame_bodies(file: &[u8], id: &str) -> Vec<Vec<u8>> {
    id3_frames(file)
        .unwrap_or_else(|why| panic!("the ID3v2 tag does not read: {why}"))
        .map(|(_, frames)| frames)
        .unwrap_or_default()
        .into_iter()
        .filter(|frame| frame.id == id)
        .map(|frame| frame.body)
        .collect()
}

/// Every `TXXX` of the ID3v2 tag of `file` as (description, value).
pub fn txxx_frames(file: &[u8]) -> Vec<(String, String)> {
    frame_bodies(file, "TXXX")
        .iter()
        .map(|body| {
            let (description, rest) = terminated(body[0], &body[1..], as_latin1).unwrap();
            let value = final_text(body[0], rest, as_latin1).unwrap();
            (description, value)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Ogg, Vorbis comments and FLAC
// ---------------------------------------------------------------------------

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
    assert!(
        packet.len() < 255 * 255,
        "a fixture packet too big for a page"
    );
    let mut lacing = vec![255u8; packet.len() / 255];
    lacing.push((packet.len() % 255) as u8);
    let mut page = b"OggS".to_vec();
    page.push(0);
    page.push(header_type);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&0x1034_u32.to_le_bytes());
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
pub fn ogg_packets(file: &[u8]) -> Vec<Vec<u8>> {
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

/// A Vorbis comment list: vendor, then `NAME=value` items.
fn comment_list(comments: &[String]) -> Vec<u8> {
    let vendor = "tagrex lyrics fixture";
    let mut out = (vendor.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(vendor.as_bytes());
    out.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for comment in comments {
        out.extend_from_slice(&(comment.len() as u32).to_le_bytes());
        out.extend_from_slice(comment.as_bytes());
    }
    out
}

/// A Vorbis comment list as its items, `NAME=value` each.
fn read_comment_list(bytes: &[u8]) -> Vec<String> {
    let mut at = 0;
    let mut take = |len: usize| {
        let out = &bytes[at..at + len];
        at += len;
        out
    };
    let len = u32::from_le_bytes(take(4).try_into().unwrap()) as usize;
    take(len);
    let n = u32::from_le_bytes(take(4).try_into().unwrap());
    let mut items = Vec::new();
    for _ in 0..n {
        let len = u32::from_le_bytes(take(4).try_into().unwrap()) as usize;
        items.push(String::from_utf8(take(len).to_vec()).unwrap());
    }
    items
}

/// One FLAC frame of silence: 4096 samples, two CONSTANT subframes.
fn flac_audio() -> Vec<u8> {
    vec![
        0xFF, 0xF8, 0xC9, 0x18, 0x00, 0xC2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xB8, 0xEE,
    ]
}

fn vorbis_extra(item: &Extra) -> String {
    match item {
        Extra::Text(name, value) | Extra::User(name, value) => format!("{name}={value}"),
        Extra::Id3Frame(..) => panic!("an ID3v2 frame in a Vorbis comment"),
    }
}

/// A FLAC, Ogg Vorbis or Opus file whose comment block holds `comments`.
pub fn vorbis_file(kind: Kind, comments: &[String]) -> Vec<u8> {
    let list = comment_list(comments);
    match kind {
        Kind::Ogg => {
            let mut ident = b"\x01vorbis".to_vec();
            ident.extend_from_slice(&0u32.to_le_bytes());
            ident.push(1);
            ident.extend_from_slice(&44_100u32.to_le_bytes());
            ident.extend_from_slice(&0i32.to_le_bytes());
            ident.extend_from_slice(&64_000i32.to_le_bytes());
            ident.extend_from_slice(&0i32.to_le_bytes());
            ident.push(0xB8);
            ident.push(1);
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
        Kind::Opus => {
            let mut head = b"OpusHead".to_vec();
            head.push(1);
            head.push(1);
            head.extend_from_slice(&312u16.to_le_bytes());
            head.extend_from_slice(&48_000u32.to_le_bytes());
            head.extend_from_slice(&0i16.to_le_bytes());
            head.push(0);
            let tags = [b"OpusTags".to_vec(), list].concat();
            [
                ogg_page(2, 0, 0, &head),
                ogg_page(0, 0, 1, &tags),
                ogg_page(0, 960, 2, &[0xF8, 0xFF, 0xFE]),
                ogg_page(4, 4_800 + 312, 3, &[0xF8, 0xFF, 0xFE]),
            ]
            .concat()
        }
        Kind::Flac => {
            let mut out = b"fLaC".to_vec();
            out.extend_from_slice(&[0x00, 0x00, 0x00, 0x22]);
            out.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&[0x0A, 0xC4, 0x42, 0xF0, 0x00, 0x00, 0x10, 0x00]);
            out.extend_from_slice(&[0; 16]);
            out.push(0x04);
            out.extend_from_slice(&(list.len() as u32).to_be_bytes()[1..]);
            out.extend_from_slice(&list);
            out.extend_from_slice(&[0x81, 0x00, 0x00, 0x10]);
            out.extend_from_slice(&[0; 16]);
            out.extend_from_slice(&flac_audio());
            out
        }
        other => panic!("{other:?} has no Vorbis comments"),
    }
}

/// The comments of a FLAC, Ogg Vorbis or Opus file, `NAME=value` each, from
/// every comment block it has.
pub fn vorbis_comments(kind: Kind, file: &[u8]) -> Vec<String> {
    match kind {
        Kind::Ogg => {
            let packet = &ogg_packets(file)[1];
            assert!(packet.starts_with(b"\x03vorbis"), "no comment packet");
            read_comment_list(&packet[7..])
        }
        Kind::Opus => {
            let packet = &ogg_packets(file)[1];
            assert!(packet.starts_with(b"OpusTags"), "no comment packet");
            read_comment_list(&packet[8..])
        }
        Kind::Flac => {
            let mut at = 4;
            let mut found = Vec::new();
            loop {
                let header = file[at];
                let len =
                    u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]) as usize;
                if header & 0x7F == 4 {
                    found.extend(read_comment_list(&file[at + 4..at + 4 + len]));
                }
                at += 4 + len;
                if header & 0x80 != 0 {
                    break;
                }
            }
            found
        }
        other => panic!("{other:?} has no Vorbis comments"),
    }
}

// ---------------------------------------------------------------------------
// MP4, by ISO/IEC 14496-12 and the iTunes metadata atoms
// ---------------------------------------------------------------------------

/// The smallest M4A an encoder writes, with an empty `ilst` and its `moov`
/// after its `mdat`.
pub const MINIMAL_M4A: &[u8] = include_bytes!("../fixtures/minimal.m4a");

pub fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((8 + body.len()) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// An `ilst` atom with one UTF-8 `data` box (type code 1).
pub fn ilst_text_atom(kind: &[u8; 4], value: &str) -> Vec<u8> {
    let mut data = 1u32.to_be_bytes().to_vec();
    data.extend_from_slice(&[0, 0, 0, 0]);
    data.extend_from_slice(value.as_bytes());
    mp4_box(kind, &mp4_box(b"data", &data))
}

/// A freeform `----` atom: `mean`, `name` and one UTF-8 `data` box.
pub fn freeform_atom(mean: &str, name: &str, value: &str) -> Vec<u8> {
    let mut data = 1u32.to_be_bytes().to_vec();
    data.extend_from_slice(&[0, 0, 0, 0]);
    data.extend_from_slice(value.as_bytes());
    let children = [
        mp4_box(b"mean", &[&[0u8; 4][..], mean.as_bytes()].concat()),
        mp4_box(b"name", &[&[0u8; 4][..], name.as_bytes()].concat()),
        mp4_box(b"data", &data),
    ];
    mp4_box(b"----", &children.concat())
}

fn mp4_extra(item: &Extra) -> Vec<u8> {
    match item {
        Extra::Text(name, value) => {
            let mut kind = [0u8; 4];
            let bytes: Vec<u8> = name
                .chars()
                .map(|c| u8::try_from(u32::from(c)).unwrap())
                .collect();
            kind.copy_from_slice(&bytes);
            ilst_text_atom(&kind, value)
        }
        Extra::User(name, value) => freeform_atom("com.apple.iTunes", name, value),
        Extra::Id3Frame(..) => panic!("an ID3v2 frame in an MP4 tag"),
    }
}

/// Where each box on the way to `path` starts, from the top of `file`.
fn box_starts(file: &[u8], path: &[&[u8; 4]]) -> Vec<usize> {
    let mut starts = Vec::new();
    let (mut pos, mut end) = (0usize, file.len());
    for kind in path {
        loop {
            assert!(
                pos + 8 <= end,
                "no {:?} box",
                String::from_utf8_lossy(*kind)
            );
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

/// The minimal M4A with `atoms` in its `ilst`.
pub fn m4a_with(atoms: &[u8]) -> Vec<u8> {
    let mut file = MINIMAL_M4A.to_vec();
    let starts = box_starts(&file, &[b"moov", b"udta", b"meta", b"ilst"]);
    let ilst = starts[3];
    let ilst_end = ilst + u32::from_be_bytes(file[ilst..ilst + 4].try_into().unwrap()) as usize;
    file.splice(ilst_end..ilst_end, atoms.iter().copied());
    for start in starts {
        let size = u32::from_be_bytes(file[start..start + 4].try_into().unwrap());
        file[start..start + 4].copy_from_slice(&(size + atoms.len() as u32).to_be_bytes());
    }
    file
}

/// The boxes in `data`, as (type, body).
fn mp4_children(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 8 <= data.len() {
        let size32 = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let (header, size) = match size32 {
            1 => (
                16,
                u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap()) as usize,
            ),
            0 => (8, data.len() - pos),
            n => (8, n),
        };
        assert!(
            size >= header && pos + size <= data.len(),
            "a box runs past its parent"
        );
        out.push((kind, &data[pos + header..pos + size]));
        pos += size;
    }
    out
}

/// One atom of an `ilst`: its name (`©lyr`, or `----:mean:name` for a
/// freeform one) and its `data` boxes as (type code, value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IlstAtom {
    pub name: String,
    pub data: Vec<(u32, Vec<u8>)>,
    pub bytes: Vec<u8>,
}

/// Every atom of the `ilst` of an M4A, in file order.
pub fn ilst_atoms(file: &[u8]) -> Vec<IlstAtom> {
    let find = |data: &'_ [u8], kind: &[u8; 4]| -> Option<Vec<u8>> {
        mp4_children(data)
            .into_iter()
            .find(|(k, _)| k == kind)
            .map(|(_, body)| body.to_vec())
    };
    let Some(moov) = find(file, b"moov") else {
        return Vec::new();
    };
    let Some(udta) = find(&moov, b"udta") else {
        return Vec::new();
    };
    let Some(meta) = find(&udta, b"meta") else {
        return Vec::new();
    };
    let Some(ilst) = find(&meta[4..], b"ilst") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut pos = 0;
    for (kind, body) in mp4_children(&ilst) {
        let size = body.len() + 8;
        let bytes = ilst[pos..pos + size].to_vec();
        pos += size;
        let children = mp4_children(body);
        let mut name: String = kind.iter().map(|b| char::from(*b)).collect();
        if &kind == b"----" {
            let text = |kind: &[u8; 4]| {
                children
                    .iter()
                    .find(|(k, _)| k == kind)
                    .map(|(_, body)| String::from_utf8_lossy(&body[4..]).into_owned())
                    .unwrap_or_default()
            };
            name = format!("----:{}:{}", text(b"mean"), text(b"name"));
        }
        let data = children
            .iter()
            .filter(|(k, _)| k == b"data")
            .map(|(_, body)| {
                let code = u32::from_be_bytes(body[..4].try_into().unwrap()) & 0x00FF_FFFF;
                (code, body[8..].to_vec())
            })
            .collect();
        out.push(IlstAtom { name, data, bytes });
    }
    out
}

// ---------------------------------------------------------------------------
// APEv2, Monkey's Audio, Musepack and WavPack
// ---------------------------------------------------------------------------

/// A tenth of a second of silence as WavPack, the fixture of `tag_engine.rs`.
pub const MINIMAL_WAVPACK: [u8; 54] = [
    0x77, 0x76, 0x70, 0x6b, 0x2e, 0x00, 0x00, 0x00, 0x10, 0x04, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x04, 0x18, 0x80, 0x00, 0x7f, 0xe5, 0xe8, 0xf3,
    0x02, 0x00, 0x03, 0x00, 0x04, 0x00, 0x05, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x8a, 0x02,
    0x00, 0x00, 0xff, 0x03, 0x09, 0x00,
];

/// A Monkey's Audio file of version 3.99 with no tag: the descriptor (52
/// bytes), the header (24 bytes), a seek table of one entry and one frame of
/// 400 bytes. 44.1 kHz, 16 bits, stereo, one frame of 1152 blocks.
pub fn monkeys_audio() -> Vec<u8> {
    let frame: Vec<u8> = (0..400).map(|i| (i % 253) as u8).collect();
    let mut out = b"MAC ".to_vec();
    out.extend_from_slice(&3990u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&52u32.to_le_bytes()); // descriptor bytes
    out.extend_from_slice(&24u32.to_le_bytes()); // header bytes
    out.extend_from_slice(&4u32.to_le_bytes()); // seek table bytes
    out.extend_from_slice(&0u32.to_le_bytes()); // header data bytes
    out.extend_from_slice(&(frame.len() as u32).to_le_bytes()); // frame data bytes
    out.extend_from_slice(&0u32.to_le_bytes()); // frame data bytes, high
    out.extend_from_slice(&0u32.to_le_bytes()); // terminating data bytes
    out.extend_from_slice(&[0; 16]); // MD5
    assert_eq!(out.len(), 52);
    out.extend_from_slice(&2000u16.to_le_bytes()); // compression level
    out.extend_from_slice(&0u16.to_le_bytes()); // format flags
    out.extend_from_slice(&1152u32.to_le_bytes()); // blocks per frame
    out.extend_from_slice(&1152u32.to_le_bytes()); // final frame blocks
    out.extend_from_slice(&1u32.to_le_bytes()); // total frames
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(&2u16.to_le_bytes()); // channels
    out.extend_from_slice(&44_100u32.to_le_bytes()); // sample rate
    out.extend_from_slice(&(out.len() as u32 + 4).to_le_bytes()); // seek table
    out.extend_from_slice(&frame);
    out
}

/// A Musepack SV8 packet: key, size (key and size included), payload.
fn mpc_packet(key: &[u8; 2], payload: &[u8]) -> Vec<u8> {
    let size = 2 + 1 + payload.len();
    assert!(size < 0x80, "a fixture packet with a one-byte size");
    [key.to_vec(), vec![size as u8], payload.to_vec()].concat()
}

/// A Musepack SV8 stream with no tag: `MPCK`, a stream header (44.1 kHz,
/// stereo, 1152 samples), a ReplayGain packet, one audio packet and the
/// stream end.
pub fn musepack_sv8() -> Vec<u8> {
    let header = [
        0x12, 0x34, 0x56, 0x78, // CRC, not checked by readers of tags
        8,    // stream version
        0x89, 0x00, // 1152 samples
        0x00, // no beginning silence
        0x1F, // 44.1 kHz, 32 bands
        0x11, // two channels, one frame per packet
    ];
    let audio: Vec<u8> = (0..100).map(|i| (i % 249) as u8).collect();
    [
        b"MPCK".to_vec(),
        mpc_packet(b"SH", &header),
        mpc_packet(b"RG", &[1, 0, 0, 0, 0, 0, 0, 0, 0]),
        mpc_packet(b"AP", &audio),
        mpc_packet(b"SE", &[]),
    ]
    .concat()
}

/// The audio of an APE-family `kind`, with no tag.
pub fn ape_family_audio(kind: Kind) -> Vec<u8> {
    match kind {
        Kind::WavPack => MINIMAL_WAVPACK.to_vec(),
        Kind::Ape => monkeys_audio(),
        Kind::Mpc => musepack_sv8(),
        other => panic!("{other:?} has no APE tag"),
    }
}

/// An APEv2 tag with a header and a footer: (key, value, item flags).
pub fn ape_tag(items: &[(String, Vec<u8>, u32)]) -> Vec<u8> {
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

/// A WavPack, Monkey's Audio or Musepack file with an APEv2 tag of `items`
/// at its end.
pub fn ape_family_file(kind: Kind, items: &[(String, Vec<u8>, u32)]) -> Vec<u8> {
    [ape_family_audio(kind), ape_tag(items)].concat()
}

/// One APEv2 item: key, value and item flags, and its bytes in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApeItem {
    pub key: String,
    pub value: Vec<u8>,
    pub flags: u32,
    pub bytes: Vec<u8>,
}

/// The APEv2 tag at the end of `file` (before an ID3v1 tag, if any): where
/// it starts, header included, and its items in file order. `None` when the
/// file has no APEv2 footer there.
pub fn ape_tag_at_end(file: &[u8]) -> Option<(usize, Vec<ApeItem>)> {
    let mut end = file.len();
    if end >= 128 && &file[end - 128..end - 125] == b"TAG" {
        end -= 128;
    }
    if end < 32 || &file[end - 32..end - 24] != b"APETAGEX" {
        return None;
    }
    let footer = &file[end - 32..end];
    let le = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap()) as usize;
    let size = le(&footer[12..16]);
    let count = le(&footer[16..20]);
    let has_header = le(&footer[20..24]) & 0x8000_0000 != 0;
    let body_start = end - size;
    let start = body_start - if has_header { 32 } else { 0 };
    let mut list = Vec::new();
    let mut pos = body_start;
    for _ in 0..count {
        let len = le(&file[pos..pos + 4]);
        let flags = le(&file[pos + 4..pos + 8]) as u32;
        let key_end = pos + 8 + file[pos + 8..].iter().position(|b| *b == 0).unwrap();
        let key = String::from_utf8_lossy(&file[pos + 8..key_end]).to_string();
        let value = file[key_end + 1..key_end + 1 + len].to_vec();
        let item_end = key_end + 1 + len;
        list.push(ApeItem {
            key,
            value,
            flags,
            bytes: file[pos..item_end].to_vec(),
        });
        pos = item_end;
    }
    Some((start, list))
}

// ---------------------------------------------------------------------------
// Matroska
// ---------------------------------------------------------------------------

/// An MKA in the common encoder layout: the `Info`, the `Tracks`, one tag
/// with empty `Targets` holding `simples`, a `Void` of room and two clusters.
pub fn mka_file(simples: &[Vec<u8>]) -> Vec<u8> {
    let mut children = vec![mkaf::info_with_crc(None), mkaf::tracks_with_crc()];
    if !simples.is_empty() {
        children.push(mkaf::master_with_crc(
            mkaf::id::TAGS,
            &[mkaf::tag(mkaf::targets_empty(), simples)],
        ));
    }
    children.push(mkaf::void_of_total_len(1024));
    children.extend(mkaf::two_clusters());
    mkaf::mka(&children)
}

/// One `SimpleTag` of a tag that is not limited to a UID: its name, its
/// language, its `TagString` and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkaSimple {
    pub name: String,
    pub language: Option<String>,
    pub string: Option<String>,
    pub bytes: Vec<u8>,
}

/// Every top-level `SimpleTag` of the tags of `file` that are not limited to
/// a UID, in file order, read strictly by RFC 8794 and RFC 9559.
pub fn mka_simples(file: &[u8]) -> Vec<MkaSimple> {
    let (_, segment) = mkaf::header_and_segment(file, "lyrics simple tags");
    let uid_ids = [
        mkaf::id::TAG_TRACK_UID,
        mkaf::id::TAG_EDITION_UID,
        mkaf::id::TAG_CHAPTER_UID,
        mkaf::id::TAG_ATTACHMENT_UID,
    ];
    let mut out = Vec::new();
    for tags in segment.all(mkaf::id::TAGS) {
        for tag in tags.all(mkaf::id::TAG) {
            let limited = tag
                .first(mkaf::id::TARGETS)
                .is_some_and(|t| t.children.iter().any(|c| uid_ids.contains(&c.id)));
            if limited {
                continue;
            }
            for simple in tag.all(mkaf::id::SIMPLE_TAG) {
                out.push(MkaSimple {
                    name: simple
                        .first(mkaf::id::TAG_NAME)
                        .map(|n| n.text(file))
                        .unwrap_or_default(),
                    language: simple.first(mkaf::id::TAG_LANGUAGE).map(|n| n.text(file)),
                    string: simple.first(mkaf::id::TAG_STRING).map(|n| n.text(file)),
                    bytes: simple.bytes(file).to_vec(),
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The lyrics in their standard place, as another tagger reads them
// ---------------------------------------------------------------------------

/// The text of every item in the standard lyrics place of `kind` in `file`,
/// in file order: each `USLT`, each Vorbis `LYRICS` comment, each `data` of
/// `©lyr`, each APE `Lyrics` item, each Matroska `LYRICS` `SimpleTag`. Names
/// that the format compares without case are compared without case.
pub fn standard_lyrics(kind: Kind, file: &[u8]) -> Vec<String> {
    standard_lyrics_items(kind, file)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// [`standard_lyrics`] with the bytes each item has in the file: the body of
/// a `USLT` frame, the `NAME=value` of a comment, the whole `©lyr` atom, the
/// whole APE item, the whole `SimpleTag`.
pub fn standard_lyrics_items(kind: Kind, file: &[u8]) -> Vec<(String, Vec<u8>)> {
    match kind.family() {
        Family::Id3v2 => frame_bodies(file, "USLT")
            .into_iter()
            .map(|body| (read_uslt(&body, as_latin1).unwrap().text, body))
            .collect(),
        Family::Vorbis => vorbis_comments(kind, file)
            .into_iter()
            .filter_map(|comment| {
                let (name, value) = comment.split_once('=')?;
                name.eq_ignore_ascii_case("LYRICS")
                    .then(|| (value.to_string(), comment.as_bytes().to_vec()))
            })
            .collect(),
        Family::Mp4 => ilst_atoms(file)
            .into_iter()
            .filter(|atom| atom.name == "\u{a9}lyr")
            .flat_map(|atom| {
                let bytes = atom.bytes.clone();
                atom.data
                    .into_iter()
                    .map(move |(code, value)| {
                        assert_eq!(code, 1, "a ©lyr that is not UTF-8 text");
                        (String::from_utf8(value).unwrap(), bytes.clone())
                    })
                    .collect::<Vec<_>>()
            })
            .collect(),
        Family::Ape => ape_tag_at_end(file)
            .map(|(_, items)| items)
            .unwrap_or_default()
            .into_iter()
            .filter(|item| item.key.eq_ignore_ascii_case("Lyrics"))
            .map(|item| {
                assert_eq!(item.flags & 0b110, 0, "an APE Lyrics item that is not text");
                (String::from_utf8(item.value).unwrap(), item.bytes)
            })
            .collect(),
        Family::Matroska => mka_simples(file)
            .into_iter()
            .filter(|simple| simple.name.eq_ignore_ascii_case("LYRICS"))
            .filter_map(|simple| simple.string.map(|string| (string, simple.bytes)))
            .collect(),
    }
}

/// Every item of the tag of `file` whose name contains `needle`, compared
/// without case, as (name, text): `TXXX:<description>` and `USLT` in ID3v2,
/// the comment name in Vorbis, the atom name in MP4, the key in APE, the tag
/// name in Matroska.
pub fn items_named_like(kind: Kind, file: &[u8], needle: &str) -> Vec<(String, String)> {
    let needle = needle.to_ascii_uppercase();
    let matches = |name: &str| name.to_ascii_uppercase().contains(&needle);
    match kind.family() {
        Family::Id3v2 => {
            let mut out: Vec<(String, String)> = txxx_frames(file)
                .into_iter()
                .filter(|(description, _)| matches(description))
                .map(|(description, value)| (format!("TXXX:{description}"), value))
                .collect();
            if matches("USLT") {
                out.extend(
                    uslt_frames(file, as_latin1)
                        .into_iter()
                        .map(|frame| ("USLT".to_string(), frame.text)),
                );
            }
            out
        }
        Family::Vorbis => vorbis_comments(kind, file)
            .into_iter()
            .filter_map(|comment| {
                let (name, value) = comment.split_once('=')?;
                matches(name).then(|| (name.to_string(), value.to_string()))
            })
            .collect(),
        Family::Mp4 => ilst_atoms(file)
            .into_iter()
            .filter(|atom| matches(&atom.name))
            .flat_map(|atom| {
                let name = atom.name.clone();
                atom.data
                    .into_iter()
                    .map(move |(_, value)| (name.clone(), String::from_utf8_lossy(&value).into()))
                    .collect::<Vec<_>>()
            })
            .collect(),
        Family::Ape => ape_tag_at_end(file)
            .map(|(_, items)| items)
            .unwrap_or_default()
            .into_iter()
            .filter(|item| matches(&item.key))
            .map(|item| (item.key, String::from_utf8_lossy(&item.value).into_owned()))
            .collect(),
        Family::Matroska => mka_simples(file)
            .into_iter()
            .filter(|simple| matches(&simple.name))
            .map(|simple| (simple.name, simple.string.unwrap_or_default()))
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// Lyrics3, by the Lyrics3 v1 and v2 specifications, and ID3v1
// ---------------------------------------------------------------------------

/// A Lyrics3 v1 block: `LYRICSBEGIN`, the lyrics, `LYRICSEND`.
pub fn lyrics3v1(text: &str) -> Vec<u8> {
    [b"LYRICSBEGIN".as_slice(), text.as_bytes(), b"LYRICSEND"].concat()
}

/// A Lyrics3v2 block: `LYRICSBEGIN`, the fields, the six-digit size of both,
/// `LYRICS200`.
pub fn lyrics3v2(fields: &[(&str, &str)]) -> Vec<u8> {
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

/// An ID3v1.1 tag with a title, an artist, track 1 and genre 255.
pub fn id3v1(title: &str, artist: &str) -> Vec<u8> {
    let padded = |text: &str, len: usize| {
        let mut out = text.as_bytes().to_vec();
        assert!(out.len() <= len);
        out.resize(len, 0);
        out
    };
    let out = [
        b"TAG".to_vec(),
        padded(title, 30),
        padded(artist, 30),
        padded("", 30),
        padded("", 4),
        padded("", 28),
        vec![0, 1, 0xFF],
    ]
    .concat();
    assert_eq!(out.len(), 128);
    out
}
