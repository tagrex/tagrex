//! For the tests of #1082 and #1083: files of every format that the app writes
//! tags into, with audio that a test chooses. Two files with equal [`Audio`] have
//! the same audio, whatever their tags are, and two files that differ in one byte
//! of it do not.
//!
//! The files are built from bytes by the rules of each format, not with the app:
//! a file with other [`Tags`] is what another program makes of it. The layouts
//! come from the sources that `lyrics_fixture` names, and from the FLAC format
//! (verbatim subframes), the Ogg specification (packets that run over several
//! pages), the Speex manual (the header packet), and the WavPack block format.
//!
//! Undo helpers that both issues need are at the end.
//!
//! The crate root must have `mod lyrics_fixture;`, `mod lyrics_harness;`,
//! `mod mka_fixture;` and `mod undo_harness;`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::lyrics_fixture::*;
use crate::lyrics_harness::*;
use crate::mka_fixture as mkaf;
use crate::undo_harness::*;
use serde_json::Value;
use tagrex_commands::{App, SettingsDto};
use tagrex_core::model::{CoverArt, CoverKind, TagEngine, TagField};
use tagrex_core::plan::{UndoMode, UndoOptions};

// ---------------------------------------------------------------------------
// The audio
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mp3,
    Flac,
    Vorbis,
    Opus,
    Speex,
    M4a,
    Aac,
    Aiff,
    Wav,
    /// Stream version 7, and stream version 8.
    Musepack7,
    Musepack8,
    MonkeysAudio,
    WavPack,
    Mka,
}

use Format::*;

pub const FORMATS: [Format; 14] = [
    Mp3,
    Flac,
    Vorbis,
    Opus,
    Speex,
    M4a,
    Aac,
    Aiff,
    Wav,
    Musepack7,
    Musepack8,
    MonkeysAudio,
    WavPack,
    Mka,
];

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Mp3 => "mp3",
            Flac => "flac",
            Vorbis => "ogg",
            Opus => "opus",
            Speex => "spx",
            M4a => "m4a",
            Aac => "aac",
            Aiff => "aiff",
            Wav => "wav",
            Musepack7 | Musepack8 => "mpc",
            MonkeysAudio => "ape",
            WavPack => "wv",
            Mka => "mka",
        }
    }

    /// A file name that no other format has.
    pub fn file_name(self) -> String {
        format!("{self:?}.{}", self.extension())
    }

    /// The bytes of coded sound in one frame, packet or block.
    fn frame_len(self) -> usize {
        match self {
            Mp3 => 413,
            Flac => 576,
            Aac => 93,
            Musepack8 => 100,
            _ => 400,
        }
    }
}

/// The coded sound of a file, frame by frame. No byte is over 0x7F, so none
/// starts what a parser takes for the header of an MPEG or a FLAC frame.
pub type Audio = Vec<Vec<u8>>;

pub fn audio(format: Format, frames: usize, seed: u32) -> Audio {
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 24) as u8 & 0x7F
    };
    (0..frames)
        .map(|_| {
            let mut frame: Vec<u8> = (0..format.frame_len()).map(|_| next()).collect();
            match format {
                // The first bit of a Vorbis packet says that it is audio, and the
                // first byte of an Opus packet that it holds one frame.
                Vorbis | Opus => frame[0] &= 0xFC,
                _ => {}
            }
            frame
        })
        .collect()
}

/// A few frames: a file of some kilobytes.
pub fn short(format: Format) -> Audio {
    audio(format, 6, 1)
}

/// Over 200 KB of audio.
pub fn long(format: Format) -> Audio {
    audio(format, 240 * 1024 / format.frame_len() + 1, 1)
}

/// How the audio of a different file differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Other {
    /// Every frame, with the same length.
    AllOfIt,
    /// One byte, with the same length.
    First,
    Middle,
    Last,
    /// The first half of the frames: a download that stopped.
    Shorter,
    /// One frame more.
    Longer,
}

pub const OTHERS: [Other; 6] = [
    Other::AllOfIt,
    Other::First,
    Other::Middle,
    Other::Last,
    Other::Shorter,
    Other::Longer,
];

pub fn other(format: Format, audio: &Audio, how: Other) -> Audio {
    let mut out = audio.clone();
    let frames = out.len();
    let end = format.frame_len() - 1;
    match how {
        Other::AllOfIt => out = self::audio(format, frames, 2),
        Other::First => out[0][1] ^= 0x40,
        Other::Middle => out[frames / 2][end / 2] ^= 0x40,
        Other::Last => out[frames - 1][end] ^= 0x40,
        Other::Shorter => out.truncate(frames / 2),
        Other::Longer => out.extend(self::audio(format, 1, 3)),
    }
    assert_ne!(&out, audio);
    out
}

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

/// What a file has besides its audio.
#[derive(Debug, Clone, Default)]
pub struct Tags {
    pub title: Option<&'static str>,
    pub artist: Option<&'static str>,
    /// The length of one more text item.
    pub note: usize,
    /// Room after the tag, where the format has a place for it.
    pub padding: usize,
    /// The other tag blocks that the format can carry, each with only a title:
    /// APEv2 and ID3v1 in MP3 and AAC, ID3v2 and ID3v1 around a FLAC, the text
    /// chunks of WAV and AIFF, ID3v1 after the APEv2 tag. A format with one place
    /// for tags has them in the other order there: in front of the audio (M4A,
    /// and the ID3v2 chunk of WAV and AIFF), after it (MKA), or on the same page
    /// as the next header (Ogg).
    pub more: bool,
}

impl Tags {
    /// The tags of a file before a batch.
    pub fn plain() -> Self {
        Self {
            title: Some("Seed Title"),
            ..Self::default()
        }
    }

    pub fn by(artist: &'static str) -> Self {
        Self {
            artist: Some(artist),
            ..Self::plain()
        }
    }

    /// `NAME=value` items under the names that `names` gives the title, the
    /// artist and the note.
    fn items(&self, names: [&str; 3]) -> Vec<(String, String)> {
        let note = "Ж".repeat(self.note / 2);
        let values = [
            self.title.map(str::to_string),
            self.artist.map(str::to_string),
            (self.note > 0).then_some(note),
        ];
        names
            .iter()
            .zip(values)
            .filter_map(|(name, value)| Some((name.to_string(), value?)))
            .collect()
    }

    fn id3v2(&self) -> Vec<u8> {
        let mut content = Vec::new();
        for (name, value) in self.items(["TIT2", "TPE1", "TXXX"]) {
            content.extend(match name.as_str() {
                "TXXX" => id3_frame(4, b"TXXX", &txxx_utf16("NOTE", &value)),
                name => id3_frame(4, name.as_bytes().try_into().unwrap(), &text_utf16(&value)),
            });
        }
        content.extend(vec![0; self.padding]);
        if content.is_empty() {
            return Vec::new();
        }
        let mut out = b"ID3\x04\x00\x00".to_vec();
        out.extend(syncsafe(content.len()));
        out.extend(content);
        out
    }

    fn ape(&self) -> Vec<u8> {
        let items = self.items(["Title", "Artist", "Note"]);
        let items: Vec<_> = items
            .into_iter()
            .map(|(name, value)| (name, value.into_bytes(), 0))
            .collect();
        if items.is_empty() {
            return Vec::new();
        }
        ape_tag(&items)
    }

    fn vorbis(&self) -> Vec<u8> {
        let vendor = "another program";
        let mut out = (vendor.len() as u32).to_le_bytes().to_vec();
        out.extend(vendor.as_bytes());
        let items = self.items(["TITLE", "ARTIST", "NOTE"]);
        out.extend((items.len() as u32).to_le_bytes());
        for (name, value) in items {
            out.extend(((name.len() + 1 + value.len()) as u32).to_le_bytes());
            out.extend(format!("{name}={value}").as_bytes());
        }
        out
    }
}

fn block_v1() -> Vec<u8> {
    id3v1("Block title", "")
}

fn block_ape() -> Vec<u8> {
    ape_tag(&[("Title".to_string(), b"Block title".to_vec(), 0)])
}

fn block_id3v2() -> Vec<u8> {
    let tags = Tags {
        title: Some("Block title"),
        padding: 300,
        ..Tags::default()
    };
    tags.id3v2()
}

/// A file of `format` with this audio and these tags.
pub fn file(format: Format, audio: &Audio, tags: &Tags) -> Vec<u8> {
    match format {
        Mp3 | Aac => {
            let header: &[u8] = match format {
                Mp3 => &[0xFF, 0xFB, 0x90, 0x00],
                _ => &[0xFF, 0xF1, 0x50, 0x80, 0x0C, 0x9F, 0xFC],
            };
            let mut out = tags.id3v2();
            for frame in audio {
                out.extend(header);
                out.extend(frame);
            }
            if tags.more {
                out.extend(block_ape());
                out.extend(block_v1());
            }
            out
        }
        Aiff | Wav => iff_file(format, &audio.concat(), tags),
        Flac => flac_file(audio, tags),
        Vorbis | Opus | Speex => ogg_file(format, audio, tags),
        M4a => m4a_file(&audio.concat(), tags),
        Musepack7 | Musepack8 | MonkeysAudio | WavPack => {
            let mut out = match format {
                Musepack7 => musepack7(audio),
                Musepack8 => musepack8(audio),
                MonkeysAudio => monkeys(audio),
                _ => wavpack(audio),
            };
            out.extend(tags.ape());
            if tags.more {
                out.extend(block_v1());
            }
            out
        }
        Mka => mka_file(audio, tags),
    }
}

fn iff_file(format: Format, samples: &[u8], tags: &Tags) -> Vec<u8> {
    let little = format == Wav;
    let len = samples.len() as u32;
    let mut chunks = Vec::new();
    let sound = if little {
        let head = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
        chunks.push(iff_chunk(b"fmt ", &head, true));
        iff_chunk(b"data", samples, true)
    } else {
        let mut comm = vec![0, 1];
        comm.extend(len.to_be_bytes());
        comm.extend([0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
        chunks.push(iff_chunk(b"COMM", &comm, false));
        iff_chunk(b"SSND", &[&[0; 8], samples].concat(), false)
    };
    let id = if little { b"id3 " } else { b"ID3 " };
    let id3 = match tags.id3v2() {
        tag if tag.is_empty() => Vec::new(),
        tag => iff_chunk(id, &tag, little),
    };
    if tags.more {
        let text = if little {
            let title = iff_chunk(b"INAM", b"Block title\0", true);
            iff_chunk(b"LIST", &[b"INFO".to_vec(), title].concat(), true)
        } else {
            iff_chunk(b"NAME", b"Block title", false)
        };
        chunks.extend([text, id3, sound]);
    } else {
        chunks.extend([sound, id3]);
    }
    let (form, kind) = if little {
        (b"RIFF", b"WAVE")
    } else {
        (b"FORM", b"AIFF")
    };
    iff_chunk(form, &[kind.to_vec(), chunks.concat()].concat(), little)
}

/// 8-bit mono at 44.1 kHz in blocks of 576 samples, each in a verbatim subframe.
/// The stream info has no MD5 of the sound (all zeros: not known).
fn flac_file(audio: &Audio, tags: &Tags) -> Vec<u8> {
    let crc = |data: &[u8], poly: u32, bits: u32| {
        let mut crc = 0u32;
        for byte in data {
            crc ^= u32::from(*byte) << (bits - 8);
            for _ in 0..8 {
                crc <<= 1;
                if crc >> bits & 1 == 1 {
                    crc ^= 1 << bits | poly;
                }
            }
        }
        crc
    };
    let mut out = if tags.more { block_id3v2() } else { Vec::new() };
    out.extend(b"fLaC");
    let samples = (audio.len() * 576) as u64;
    let mut info = vec![0x02, 0x40, 0x02, 0x40, 0, 0, 0, 0, 0, 0];
    // 20 bits of sample rate, 3 of channels - 1, 5 of bits - 1, 36 of samples.
    info.extend((44_100u64 << 44 | 7 << 36 | samples).to_be_bytes());
    info.extend([0; 16]);
    let comments = tags.vorbis();
    let mut blocks = vec![(0u8, info), (4, comments)];
    if tags.padding > 0 {
        blocks.push((1, vec![0; tags.padding]));
    }
    let last = blocks.len() - 1;
    for (n, (kind, body)) in blocks.into_iter().enumerate() {
        out.push(kind | if n == last { 0x80 } else { 0 });
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend(body);
    }
    for (n, samples) in audio.iter().enumerate() {
        let mut frame = vec![0xFF, 0xF8, 0x29, 0x02];
        let n = u32::try_from(n).unwrap();
        frame.extend(char::from_u32(n).unwrap().to_string().bytes());
        frame.push(crc(&frame, 0x07, 8) as u8);
        frame.push(0x02);
        frame.extend(samples);
        frame.extend((crc(&frame, 0x8005, 16) as u16).to_be_bytes());
        out.extend(frame);
    }
    if tags.more {
        out.extend(block_v1());
    }
    out
}

/// An Ogg stream that is written packet by packet.
#[derive(Default)]
struct Ogg {
    out: Vec<u8>,
    pages: u32,
}

impl Ogg {
    /// Packets that start on a new page and share pages after that. `granule` is
    /// the position at the end of them.
    fn put(&mut self, packets: &[Vec<u8>], granule: u64, last: bool) {
        // Every segment, and whether it ends a packet.
        let mut segments: Vec<(&[u8], bool)> = Vec::new();
        for packet in packets {
            // A packet ends with a segment of under 255 bytes, which can be empty.
            let (whole, rest) = packet.as_chunks::<255>();
            segments.extend(whole.iter().map(|chunk| (chunk.as_slice(), false)));
            segments.push((rest, true));
        }
        let count = segments.len().div_ceil(255);
        let mut continued = false;
        for (n, page) in segments.chunks(255).enumerate() {
            let mut kind = u8::from(continued);
            kind |= if self.pages == 0 { 2 } else { 0 };
            kind |= if last && n + 1 == count { 4 } else { 0 };
            let ends = page.iter().any(|(_, end)| *end);
            let position = if ends { granule } else { u64::MAX };
            let mut bytes = b"OggS\0".to_vec();
            bytes.push(kind);
            bytes.extend(position.to_le_bytes());
            bytes.extend(0x1082u32.to_le_bytes());
            bytes.extend(self.pages.to_le_bytes());
            bytes.extend([0; 4]);
            bytes.push(page.len() as u8);
            bytes.extend(page.iter().map(|(segment, _)| segment.len() as u8));
            for (segment, _) in page {
                bytes.extend(*segment);
            }
            let crc = ogg_crc(&bytes);
            bytes[22..26].copy_from_slice(&crc.to_le_bytes());
            self.out.extend(bytes);
            self.pages += 1;
            continued = !page.last().unwrap().1;
        }
    }
}

fn ogg_crc(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..256u32)
            .map(|byte| {
                (0..8).fold(byte << 24, |crc, _| {
                    crc << 1 ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
                })
            })
            .collect()
    });
    data.iter().fold(0, |crc, byte| {
        crc << 8 ^ table[(crc >> 24) as usize ^ usize::from(*byte)]
    })
}

fn ogg_file(format: Format, audio: &Audio, tags: &Tags) -> Vec<u8> {
    let list = tags.vorbis();
    let (head, comment, setup) = match format {
        Vorbis => {
            let mut head = b"\x01vorbis\0\0\0\0\x01".to_vec();
            head.extend(44_100u32.to_le_bytes());
            head.extend([0; 4]);
            head.extend(64_000u32.to_le_bytes());
            head.extend([0, 0, 0, 0, 0xB8, 1]);
            let comment = [b"\x03vorbis".to_vec(), list, vec![1]].concat();
            let setup = [b"\x05vorbis".to_vec(), vec![0x42; 600]].concat();
            (head, comment, Some(setup))
        }
        Opus => {
            let mut head = b"OpusHead\x01\x01".to_vec();
            head.extend(312u16.to_le_bytes());
            head.extend(48_000u32.to_le_bytes());
            head.extend([0; 3]);
            (head, [b"OpusTags".to_vec(), list].concat(), None)
        }
        _ => {
            let mut head = b"Speex   1.2.1".to_vec();
            head.resize(28, 0);
            // Version, header size, rate, mode, bitstream version, channels, bit
            // rate, frame size, VBR, frames per packet, extra headers, reserved.
            for value in [1, 80, 16_000, 1, 4, 1, 27_800, 320, 0, 1, 0, 0, 0u32] {
                head.extend(value.to_le_bytes());
            }
            (head, list, None)
        }
    };
    let mut ogg = Ogg::default();
    ogg.put(&[head], 0, false);
    let headers: Vec<Vec<u8>> = [Some(comment), setup].into_iter().flatten().collect();
    if tags.more {
        ogg.put(&headers, 0, false);
    } else {
        for header in headers {
            ogg.put(&[header], 0, false);
        }
    }
    let count = audio.chunks(3).len();
    for (n, packets) in audio.chunks(3).enumerate() {
        let position = 960 * 3 * (n as u64 + 1);
        ogg.put(packets, position, n + 1 == count);
    }
    ogg.out
}

/// The smallest M4A with two samples of any size, `moov` after `mdat`, or in
/// front of it. The one chunk offset says where the sound starts.
fn m4a_file(sound: &[u8], tags: &Tags) -> Vec<u8> {
    let mut atoms = Vec::new();
    for (name, value) in tags.items(["\u{a9}nam", "\u{a9}ART", "\u{a9}cmt"]) {
        let kind = latin1_bytes(&name).try_into().unwrap();
        atoms.extend(ilst_text_atom(&kind, &value));
    }
    let whole = m4a_with(&atoms);
    let kind = whole[..28].to_vec();
    let mut moov = whole[52..].to_vec();
    assert_eq!(&moov[4..8], b"moov");
    assert_eq!(&moov[575..579], b"stsz");
    assert_eq!(&moov[595..599], b"stco");
    assert_eq!(sound.len() % 2, 0, "two samples of one size");
    moov[583..587].copy_from_slice(&(sound.len() as u32 / 2).to_be_bytes());
    let free = mp4_box(b"free", &vec![0; tags.padding]);
    let mut at = kind.len() + free.len() + 8;
    if tags.more {
        at += moov.len();
    }
    moov[607..611].copy_from_slice(&(at as u32).to_be_bytes());
    let mdat = mp4_box(b"mdat", sound);
    let file = if tags.more {
        [kind, moov, free, mdat].concat()
    } else {
        [kind, free, mdat, moov].concat()
    };
    assert_eq!(&file[at..at + sound.len()], sound);
    file
}

fn musepack7(audio: &Audio) -> Vec<u8> {
    let mut out = b"MP+\x07".to_vec();
    out.extend((audio.len() as u32).to_le_bytes());
    // Levels and gains, no gapless length, the encoder.
    out.extend([0; 20]);
    out.extend(audio.concat());
    out
}

fn musepack8(audio: &Audio) -> Vec<u8> {
    let packet = |key: &[u8; 2], payload: &[u8]| {
        let size = 3 + payload.len();
        assert!(size < 0x80);
        [key.to_vec(), vec![size as u8], payload.to_vec()].concat()
    };
    let whole = musepack_sv8();
    let start = whole.windows(2).position(|key| key == b"AP").unwrap();
    let mut out = whole[..start].to_vec();
    for frame in audio {
        out.extend(packet(b"AP", frame));
    }
    out.extend(packet(b"SE", &[]));
    out
}

/// The file of the fixture with other frame data.
fn monkeys(audio: &Audio) -> Vec<u8> {
    let sound = audio.concat();
    let mut out = monkeys_audio();
    assert_eq!(out.len(), 480);
    out.truncate(80);
    assert_eq!(out[24..28], 400u32.to_le_bytes());
    out[24..28].copy_from_slice(&(sound.len() as u32).to_le_bytes());
    out.extend(sound);
    out
}

/// One block for each frame, with the metadata of the fixture.
fn wavpack(audio: &Audio) -> Vec<u8> {
    let mut out = Vec::new();
    for (n, sound) in audio.iter().enumerate() {
        let mut block = MINIMAL_WAVPACK[..46].to_vec();
        block[12..16].copy_from_slice(&(800 * audio.len() as u32).to_le_bytes());
        block[16..20].copy_from_slice(&(800 * n as u32).to_le_bytes());
        block.push(0x8A);
        block.extend(&(sound.len() as u32 / 2).to_le_bytes()[..3]);
        block.extend(sound);
        let size = block.len() as u32 - 8;
        block[4..8].copy_from_slice(&size.to_le_bytes());
        out.extend(block);
    }
    out
}

/// One cluster for each frame, with cues to all of them.
fn mka_file(audio: &Audio, tags: &Tags) -> Vec<u8> {
    let clusters: Vec<Vec<u8>> = audio
        .iter()
        .enumerate()
        .map(|(n, sound)| mkaf::cluster_with(1, n as u64 * 10, sound))
        .collect();
    let simples: Vec<Vec<u8>> = tags
        .items(["TITLE", "ARTIST", "NOTE"])
        .iter()
        .map(|(name, value)| mkaf::simple(name, value))
        .collect();
    let tag = match simples.is_empty() {
        true => Vec::new(),
        false => mkaf::master_with_crc(
            mkaf::id::TAGS,
            &[mkaf::tag(mkaf::targets_empty(), &simples)],
        ),
    };
    let mut children = vec![mkaf::info_with_crc(None), mkaf::tracks_with_crc()];
    if !tags.more {
        children.push(tag.clone());
    }
    children.push(mkaf::void_of_total_len(100 + tags.padding));
    let mut at = children.concat().len() as u64;
    let mut points = Vec::new();
    for (n, cluster) in clusters.iter().enumerate() {
        points.push((n as u64 * 10, at));
        at += cluster.len() as u64;
    }
    children.extend(clusters);
    children.push(mkaf::cues(&points));
    if tags.more {
        children.push(tag);
    }
    mkaf::mka(&children)
}

// ---------------------------------------------------------------------------
// What another program does to the tags
// ---------------------------------------------------------------------------

/// An edit that leaves the audio as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// A long tag. In an Ogg file it takes more pages, so the number and the
    /// checksum of every page of audio change.
    Longer,
    /// The title goes, and the padding.
    Shorter,
    Padding,
    /// Other tag blocks, or another order of the parts (see [`Tags::more`]).
    Blocks,
    Image,
    /// The same bytes, written again.
    Nothing,
}

pub const EDITS: [Edit; 6] = [
    Edit::Longer,
    Edit::Shorter,
    Edit::Padding,
    Edit::Blocks,
    Edit::Image,
    Edit::Nothing,
];

/// Write a file with this audio to `path`, as another program leaves it after
/// `how`. `artist` is what the file says as its artist then.
pub fn save_edited(
    path: &Path,
    format: Format,
    audio: &Audio,
    artist: Option<&'static str>,
    how: Edit,
) {
    let mut tags = Tags {
        artist,
        ..Tags::plain()
    };
    match how {
        // More than one page of an Ogg file holds (65,025 bytes).
        Edit::Longer if matches!(format, Vorbis | Opus | Speex) => tags.note = 140_000,
        Edit::Longer => tags.note = 9_000,
        Edit::Shorter => tags.title = None,
        Edit::Padding => tags.padding = 5_000,
        Edit::Blocks => tags.more = true,
        Edit::Image => {}
        Edit::Nothing => {
            let bytes = std::fs::read(path).unwrap();
            std::fs::write(path, bytes).unwrap();
            return set_modified(path, later());
        }
    }
    std::fs::write(path, file(format, audio, &tags)).unwrap();
    if how == Edit::Image {
        TagEngine::write_covers(path, &[image()]).unwrap();
    }
    set_modified(path, later());
}

/// An image that no batch of a test writes.
pub fn image() -> CoverArt {
    CoverArt {
        mime: "image/png".to_string(),
        data: mkaf::png_of_len(7, 3_000),
        kind: CoverKind::Front,
        description: "Another image".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Times
// ---------------------------------------------------------------------------

pub fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

pub fn set_modified(path: &Path, time: SystemTime) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

/// A time of the past, in whole seconds, that no write in a test gives: that of a
/// file which was moved here and kept its own.
pub fn long_ago() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
}

/// An hour from now, so that a save differs in its time from the file before it on
/// a file system with a coarse clock too.
pub fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3600)
}

// ---------------------------------------------------------------------------
// Undo
// ---------------------------------------------------------------------------

pub const fn options(mode: UndoMode, skip_missing: bool) -> UndoOptions {
    UndoOptions { mode, skip_missing }
}

pub const STRICT: UndoOptions = options(UndoMode::Strict, false);
/// "Undo the others".
pub const WITHOUT_MISSING: UndoOptions = options(UndoMode::Strict, true);
/// "Undo the untouched".
pub const KEEP: UndoOptions = options(UndoMode::KeepChanged, false);
/// "Undo all, overwrite later edits".
pub const OVERWRITE: UndoOptions = options(UndoMode::Overwrite, false);

pub fn run(app: &mut App, id: i64, options: UndoOptions) -> Result<Value, Value> {
    app.undo_with_options(id, options, &mut |_| {})
        .map(|report| serde_json::to_value(report).unwrap())
        .map_err(answer)
}

#[track_caller]
pub fn undo(app: &mut App, id: i64, options: UndoOptions, context: &str) -> Value {
    run(app, id, options).unwrap_or_else(|refused| panic!("{context}: {refused}"))
}

/// The undo gives an error with this code about `path`, and changes nothing.
#[track_caller]
pub fn assert_refuses(
    library: &mut Library,
    id: i64,
    options: UndoOptions,
    (expected, path): (&str, &Path),
    context: &str,
) -> Value {
    let before = library.tree();
    let batches = history(&library.app);
    let redo = library.app.redo_count();
    let refused = match run(&mut library.app, id, options) {
        Err(refused) => refused,
        Ok(done) => panic!("{context}: undone without a question: {done}"),
    };
    assert_eq!(code(&refused), expected, "{context}: {refused}");
    let args = &refused["message"]["args"];
    assert_eq!(args["path"], key(path), "{context}");
    let renamed = refused.get("renamed").unwrap_or(&Value::Null);
    assert!(renamed.is_null(), "{context}: nothing changed: {refused}");
    assert_tree(&library.tree(), &before, context);
    assert_eq!(history(&library.app), batches, "{context}");
    assert_eq!(library.app.redo_count(), redo, "{context}");
    refused
}

/// The name of a file in a tree, as this system spells it.
pub fn native(name: &str) -> String {
    name.replace('/', std::path::MAIN_SEPARATOR_STR)
}

pub fn artist(path: &Path) -> Option<String> {
    field(path, &TagField::Artist)
}

/// Open the library with a journal that version 1.19.1 could have written: its
/// tables, and of each batch only what they have room for.
pub fn use_the_journal_of_an_older_version(library: &mut Library) {
    let batches = history(&library.app);
    let path = library.base.join("older.sqlite");
    let _ = std::fs::remove_file(&path);
    let older = rusqlite::Connection::open(&path).unwrap();
    older
        .execute_batch(include_str!("../fixtures/journal-1.19.1.sql"))
        .unwrap();
    let names = |sql: &str| -> Vec<String> {
        let mut found = older.prepare(sql).unwrap();
        let names = found.query_map([], |row| row.get(0)).unwrap();
        names.map(Result::unwrap).collect()
    };
    let tables =
        names("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'");
    assert_eq!(tables.len(), 23);
    let now = library.base.join("journal.sqlite");
    older.pragma_update(None, "foreign_keys", false).unwrap();
    older.execute("ATTACH ?1 AS now", [key(&now)]).unwrap();
    for table in tables {
        let columns = names(&format!("SELECT name FROM pragma_table_info('{table}')"));
        let columns = columns.join(", ");
        older
            .execute_batch(&format!(
                "INSERT INTO main.{table} ({columns}) SELECT {columns} FROM now.{table}"
            ))
            .unwrap();
    }
    // That version put only copies in this table.
    older
        .execute_batch(
            "DELETE FROM main.copy_stamps WHERE path NOT IN (
                 SELECT rename_to FROM main.file_changes WHERE copied = 1
                 UNION SELECT s.to_path FROM main.sidecar_renames s
                 JOIN main.file_changes f ON f.id = s.file_change_id WHERE f.copied = 1)",
        )
        .unwrap();
    drop(older);
    library.app = App::open(library.dir.clone(), &path).unwrap();
    library.app.apply_settings(&SettingsDto::default());
    assert_eq!(history(&library.app), batches);
}

/// The paths of one file of each format in the library, and the files.
pub fn save_each(library: &Library, tags: &Tags, audio: fn(Format) -> Audio) -> Vec<PathBuf> {
    FORMATS
        .iter()
        .map(|format| library.file(&format.file_name(), &file(*format, &audio(*format), tags)))
        .collect()
}
