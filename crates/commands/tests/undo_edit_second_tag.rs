//! #1088: the undo of an edit gives the second tag of a file its own values back: the
//! APE tag of an MP3, the RIFF INFO list of a WAV, and the text chunks of an AIFF. The
//! numbers in the names are the acceptance criteria of the issue. A test with `guard`
//! in its name holds what the app did before the issue too.
//!
//! The files are built from bytes by the rules of the formats (APEv2, RIFF, EA IFF 85
//! and AIFF 1.3), and the second tag is read back with the parser of this file, not
//! through the app or the tag library. Every value of the second tag differs from the
//! one of the ID3v2 tag.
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

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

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

// ---------------------------------------------------------------------------
// The second tag
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Block {
    /// The APE tag of an MP3.
    Ape,
    /// The RIFF INFO list of a WAV.
    Info,
    /// The text chunks of an AIFF.
    Text,
}

const BLOCKS: [Block; 3] = [Block::Ape, Block::Info, Block::Text];

/// The chunks that are the text of an AIFF.
const TEXT_IDS: [&str; 5] = ["NAME", "AUTH", "(c) ", "ANNO", "COMT"];

impl Block {
    /// The name of the block for the commands of the app.
    fn key(self) -> &'static str {
        match self {
            Self::Ape => "ape",
            Self::Info => "riff",
            Self::Text => "aiff",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Ape => "mp3",
            Self::Info => "wav",
            Self::Text => "aiff",
        }
    }

    /// Where the block has the value of a field, if it has a place for it. The comment
    /// of an AIFF is in the `COMT` chunk too.
    fn id_of(self, field: &str) -> Option<&'static str> {
        Some(match (self, field) {
            (Self::Ape, "title") => "Title",
            (Self::Ape, "artist") => "Artist",
            (Self::Ape, "album") => "Album",
            (Self::Ape, "year") => "Year",
            (Self::Ape, "comment") => "Comment",
            (Self::Ape, "genre") => "Genre",
            (Self::Ape, "track") => "Track",
            (Self::Ape, "composer") => "Composer",
            (Self::Info, "title") => "INAM",
            (Self::Info, "artist") => "IART",
            (Self::Info, "album") => "IPRD",
            (Self::Info, "year") => "ICRD",
            (Self::Info, "comment") => "ICMT",
            (Self::Info, "genre") => "IGNR",
            (Self::Info, "track") => "ITRK",
            (Self::Text, "title") => "NAME",
            (Self::Text, "artist") => "AUTH",
            (Self::Text, "comment") => "ANNO",
            _ => return None,
        })
    }
}

/// One item of an APE tag, one entry of a RIFF INFO list, or one text chunk.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    id: String,
    /// The flags of an APE item; zero in the other blocks.
    flags: u32,
    /// Every byte of the value, without the pad byte of a chunk.
    value: Vec<u8>,
}

fn item(id: &str, value: impl AsRef<[u8]>) -> Item {
    Item {
        id: id.to_string(),
        flags: 0,
        value: value.as_ref().to_vec(),
    }
}

/// The items one per line, for a readable comparison of every byte. A long value, such as
/// an image, has its length and a hash instead of its end.
fn listed(items: &[Item]) -> Vec<String> {
    let line = |item: &Item| {
        let value = match item.value.len() {
            len @ 2000.. => {
                let mut hash = std::hash::DefaultHasher::new();
                item.value.hash(&mut hash);
                let start = item.value[..40].escape_ascii();
                format!("{start}... {len} bytes, {:x}", hash.finish())
            }
            _ => item.value.escape_ascii().to_string(),
        };
        format!("{} [{}] {value}", item.id, item.flags)
    };
    items.iter().map(line).collect()
}

/// What the items say: without the zero bytes that end a value, and without the order of
/// items that differ in their id.
fn stated(items: &[Item]) -> Vec<String> {
    let mut items: Vec<Item> = items.to_vec();
    for item in &mut items {
        while item.value.last() == Some(&0) {
            item.value.pop();
        }
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    listed(&items)
}

fn numbers<const N: usize>(values: [u32; N]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// An APE tag: version 2000 with a header and a footer, or version 1000, which has only
/// a footer. The size counts the items and the footer.
fn ape_bytes(items: &[Item], version: u32) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend(numbers([item.value.len() as u32, item.flags]));
        body.extend(item.id.as_bytes());
        body.push(0);
        body.extend(&item.value);
    }
    let edge = |flags: u32| {
        let size = body.len() as u32 + 32;
        let numbers = numbers([version, size, items.len() as u32, flags, 0, 0]);
        [b"APETAGEX".to_vec(), numbers].concat()
    };
    match version {
        1000 => [body.clone(), edge(0)].concat(),
        _ => [edge(0xA000_0000), body.clone(), edge(0x8000_0000)].concat(),
    }
}

fn little(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize
}

/// Where the APE tag starts that ends at the end of `bytes`.
fn ape_start(bytes: &[u8]) -> Option<usize> {
    let footer = &bytes[bytes.len().checked_sub(32)?..];
    if !footer.starts_with(b"APETAGEX") {
        return None;
    }
    let size = little(&footer[12..]);
    let mut start = bytes.len().checked_sub(size).expect("the size of the tag");
    if little(&footer[20..]) & 0x8000_0000 != 0 {
        start = start.checked_sub(32).expect("the size of the tag");
        let header = &bytes[start..start + 32];
        assert!(header.starts_with(b"APETAGEX"), "no header of the APE tag");
        assert_eq!(header[8..20], footer[8..20], "the header and the footer");
    }
    Some(start)
}

fn ape_items(tag: &[u8]) -> Vec<Item> {
    let footer = &tag[tag.len() - 32..];
    let mut body = &tag[tag.len() - little(&footer[12..])..tag.len() - 32];
    let count = little(&footer[16..]);
    let mut items = Vec::new();
    while items.len() < count {
        let (size, flags) = (little(body), little(&body[4..]) as u32);
        let name = body[8..].iter().position(|byte| *byte == 0).unwrap();
        let start = 8 + name + 1;
        items.push(Item {
            id: String::from_utf8(body[8..8 + name].to_vec()).unwrap(),
            flags,
            value: body[start..start + size].to_vec(),
        });
        body = &body[start + size..];
    }
    // A reader takes a tag of 131 bytes for an ID3v1 tag, so the app makes it longer with
    // zero bytes after the last item.
    assert!(
        body.iter().all(|byte| *byte == 0),
        "more than the count of APE items"
    );
    items
}

/// The chunks in `bytes`, which must end with the last one.
fn chunks(mut bytes: &[u8], is_little: bool) -> Vec<(String, Vec<u8>)> {
    let mut list = Vec::new();
    while !bytes.is_empty() {
        assert!(bytes.len() >= 8, "junk after a chunk: {bytes:?}");
        let id = bytes[..4].iter().map(|byte| char::from(*byte)).collect();
        let size = match is_little {
            true => little(&bytes[4..]),
            false => u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize,
        };
        let whole = 8 + size + size % 2;
        assert!(whole <= bytes.len(), "the chunk {id} is cut");
        list.push((id, bytes[8..8 + size].to_vec()));
        bytes = &bytes[whole..];
    }
    list
}

// ---------------------------------------------------------------------------
// The file in its parts
// ---------------------------------------------------------------------------

const ID3V2: &str = "id3v2";
const ID3V1: &str = "id3v1";
const APE: &str = "ape";
const LYRICS3: &str = "lyrics3";
const INFO: &str = "LIST INFO";

fn is_version((name, _): &(String, Vec<u8>)) -> bool {
    name == "FVER"
}

/// A file cut into its tags, its audio and its other chunks, in their order.
#[derive(Clone, PartialEq)]
struct Parts {
    block: Block,
    list: Vec<(String, Vec<u8>)>,
}

impl Parts {
    fn of(path: &Path) -> Self {
        let block = BLOCKS.into_iter().find(|block| {
            let extension = path.extension().unwrap();
            extension == block.extension() || (*block == Block::Text && extension == "aifc")
        });
        Self::cut(block.unwrap(), &std::fs::read(path).unwrap())
    }

    /// Fails for a file with a wrong size in it, or with junk between its parts.
    fn cut(block: Block, bytes: &[u8]) -> Self {
        if block == Block::Ape {
            return Self::cut_mp3(bytes);
        }
        let is_little = block == Block::Info;
        let (form, kind) = match is_little {
            true => (b"RIFF", b"WAVE"),
            false => (b"FORM", b"AIFF"),
        };
        let whole = chunks(bytes, is_little);
        assert_eq!(whole.len(), 1, "one {} chunk", form.escape_ascii());
        assert!(bytes.starts_with(form));
        let mut list = chunks(&whole[0].1[4..], is_little);
        // Only an AIFC has a chunk with the version of the format.
        let kind = if list.iter().any(is_version) {
            b"AIFC"
        } else {
            kind
        };
        assert!(whole[0].1.starts_with(kind), "the kind of the file");
        for (name, body) in &mut list {
            match name.as_str() {
                "id3 " | "ID3 " => *name = ID3V2.to_string(),
                "LIST" => {
                    let kind: Vec<u8> = body.drain(..4).collect();
                    *name = format!("LIST {}", kind.escape_ascii());
                }
                _ => {}
            }
        }
        Self { block, list }
    }

    fn cut_mp3(bytes: &[u8]) -> Self {
        let mut list = Vec::new();
        let mut rest = bytes;
        if rest.starts_with(b"ID3") {
            let size = 10 + from_syncsafe(&rest[6..10]).unwrap();
            list.push((ID3V2.to_string(), rest[..size].to_vec()));
            rest = &rest[size..];
        }
        let mut after = Vec::new();
        if ape_start(rest).is_none() && rest[rest.len() - 128..].starts_with(b"TAG") {
            after.push((ID3V1.to_string(), rest[rest.len() - 128..].to_vec()));
            rest = &rest[..rest.len() - 128];
        }
        if let Some(content) = rest.strip_suffix(b"LYRICS200") {
            let (content, size) = content.split_at(content.len() - 6);
            let size: usize = std::str::from_utf8(size).unwrap().parse().unwrap();
            let start = content.len() - size;
            assert!(content[start..].starts_with(b"LYRICSBEGIN"));
            after.push((LYRICS3.to_string(), rest[start..].to_vec()));
            rest = &rest[..start];
        }
        if let Some(start) = ape_start(rest) {
            after.push((APE.to_string(), rest[start..].to_vec()));
            rest = &rest[..start];
        }
        list.push(("audio".to_string(), rest.to_vec()));
        list.extend(after.into_iter().rev());
        Self {
            block: Block::Ape,
            list,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        if self.block == Block::Ape {
            let parts: Vec<&[u8]> = self.list.iter().map(|(_, bytes)| &bytes[..]).collect();
            return parts.concat();
        }
        let is_little = self.block == Block::Info;
        let kind = match self.list.iter().any(is_version) {
            true => b"AIFC",
            false if is_little => b"WAVE",
            false => b"AIFF",
        };
        let mut out = kind.to_vec();
        for (name, body) in &self.list {
            out.extend(match name.strip_prefix("LIST ") {
                Some(kind) => {
                    let body = [kind.as_bytes(), body].concat();
                    iff_chunk(b"LIST", &body, is_little)
                }
                None if name == ID3V2 && is_little => iff_chunk(b"id3 ", body, true),
                None if name == ID3V2 => iff_chunk(b"ID3 ", body, false),
                None => iff_chunk(name.as_bytes().try_into().unwrap(), body, is_little),
            });
        }
        let form = if is_little { b"RIFF" } else { b"FORM" };
        iff_chunk(form, &out, is_little)
    }

    fn part(&self, name: &str) -> Option<&Vec<u8>> {
        let mut found = self.list.iter().filter(|(part, _)| part == name);
        let part = found.next();
        assert!(found.next().is_none(), "two parts {name}");
        part.map(|(_, bytes)| bytes)
    }

    fn is_of_block(&self, name: &str) -> bool {
        match self.block {
            Block::Ape => name == APE,
            Block::Info => name == INFO,
            Block::Text => TEXT_IDS.contains(&name),
        }
    }

    /// The items of the second tag, `None` when the file has none.
    fn items(&self) -> Option<Vec<Item>> {
        match self.block {
            Block::Ape => self.part(APE).map(|tag| ape_items(tag)),
            Block::Info => {
                // The items of all lists, if there are more than one.
                let lists = self.list.iter().filter(|(name, _)| name == INFO);
                let lists: Vec<_> = lists.map(|(_, list)| chunks(list, true)).collect();
                let items = lists.iter().flatten().map(|(id, value)| item(id, value));
                (!lists.is_empty()).then(|| items.collect())
            }
            Block::Text => {
                let texts = self.list.iter().filter(|(name, _)| self.is_of_block(name));
                let items: Vec<Item> = texts.map(|(id, value)| item(id, value)).collect();
                (!items.is_empty()).then_some(items)
            }
        }
    }

    /// The parts that hold these items.
    fn block_parts(&self, items: &[Item], ape_version: u32) -> Vec<(String, Vec<u8>)> {
        match self.block {
            Block::Ape => vec![(APE.to_string(), ape_bytes(items, ape_version))],
            Block::Info => {
                let chunk = |item: &Item| {
                    let id = item.id.as_bytes().try_into().unwrap();
                    iff_chunk(id, &item.value, true)
                };
                vec![(INFO.to_string(), items.iter().flat_map(chunk).collect())]
            }
            Block::Text => {
                let part = |item: &Item| (item.id.clone(), item.value.clone());
                items.iter().map(part).collect()
            }
        }
    }

    /// Put these items where the first part of the block is, as a program does that
    /// writes the whole block. With `None` the block goes.
    fn set_items(&mut self, items: Option<&[Item]>) {
        let first = self
            .list
            .iter()
            .position(|(name, _)| self.is_of_block(name));
        let first = first.expect("the file has the block");
        let is_old = self.block == Block::Ape && !self.list[first].1.starts_with(b"APETAGEX");
        let list = std::mem::take(&mut self.list);
        self.list = list
            .into_iter()
            .filter(|(name, _)| !self.is_of_block(name))
            .collect();
        if let Some(items) = items {
            let new = self.block_parts(items, if is_old { 1000 } else { 2000 });
            self.list.splice(first..first, new);
        }
    }

    /// The audio, the ID3v1 tag, and every chunk that is no tag.
    fn others(&self) -> Vec<(String, Vec<u8>)> {
        let others = self.list.iter();
        others
            .filter(|(name, _)| name != ID3V2 && !self.is_of_block(name))
            .cloned()
            .collect()
    }
}

/// Where the second tag stands, and what stands beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Layout {
    /// At the end of the MP3.
    ApeLast,
    /// In front of an ID3v1 tag.
    ApeThenId3v1,
    /// Version 1000, which has no header, in front of an ID3v1 tag.
    ApeWithoutHeader,
    /// In front of a Lyrics3v2 block, which an ID3v1 tag follows.
    ApeThenLyrics3,
    /// Before the audio.
    InfoFirst,
    /// After the audio and the ID3v2 tag.
    InfoLast,
    /// Between other chunks, one of them a list of another kind.
    InfoAmongOthers,
    /// One list before the audio with the first half of the items, and one after it.
    InfoTwice,
    TextFirst,
    TextLast,
    /// The file is an AIFC.
    TextInAifc,
    /// Some text before the audio, and some after it.
    TextSplit,
}

use Layout::*;

/// All but the two lists, which have tests of their own.
const LAYOUTS: [Layout; 11] = [
    ApeLast,
    ApeThenId3v1,
    ApeWithoutHeader,
    ApeThenLyrics3,
    InfoFirst,
    InfoLast,
    InfoAmongOthers,
    TextFirst,
    TextLast,
    TextInAifc,
    TextSplit,
];

/// One layout for each block.
const ONE_EACH: [Layout; 3] = [ApeThenId3v1, InfoFirst, TextLast];

impl Layout {
    fn block(self) -> Block {
        match self {
            ApeLast | ApeThenId3v1 | ApeWithoutHeader | ApeThenLyrics3 => Block::Ape,
            InfoFirst | InfoLast | InfoAmongOthers | InfoTwice => Block::Info,
            TextFirst | TextLast | TextInAifc | TextSplit => Block::Text,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            TextInAifc => "aifc",
            _ => self.block().extension(),
        }
    }

    /// A file with these tags. `sound` is the audio data.
    fn build(self, id3v2: Option<&[u8]>, items: Option<&[Item]>, sound: &[u8]) -> Parts {
        let block = self.block();
        let mut parts = Parts {
            block,
            list: Vec::new(),
        };
        let version = if self == ApeWithoutHeader { 1000 } else { 2000 };
        let tag = items.map(|items| match self {
            InfoTwice => {
                let (first, second) = items.split_at(items.len() / 2);
                [first, second]
                    .map(|items| parts.block_parts(items, 0))
                    .concat()
            }
            _ => parts.block_parts(items, version),
        });
        let tag = tag.unwrap_or_default();
        let part = |name: &str, bytes: &[u8]| vec![(name.to_string(), bytes.to_vec())];
        let id3v2 = id3v2.map_or(Vec::new(), |tag| part(ID3V2, tag));
        let list = match block {
            Block::Ape => {
                let v1 = match self {
                    ApeLast => Vec::new(),
                    _ => part(ID3V1, &id3v1("ID3v1 title", "ID3v1 artist")),
                };
                let lyrics = match self {
                    ApeThenLyrics3 => {
                        let fields = [("LYR", "Words of a song"), ("EAL", "Lyrics3 album")];
                        part(LYRICS3, &lyrics3v2(&fields))
                    }
                    _ => Vec::new(),
                };
                vec![id3v2, part("audio", sound), tag, lyrics, v1]
            }
            Block::Info => {
                let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
                let format = part("fmt ", &format);
                let data = part("data", sound);
                match self {
                    InfoFirst => vec![format, tag, data, id3v2],
                    InfoLast => vec![format, data, id3v2, tag],
                    InfoTwice => {
                        let (first, second) = tag.split_at(tag.len() / 2);
                        vec![format, first.to_vec(), data, id3v2, second.to_vec()]
                    }
                    _ => {
                        // One cue point, and its label in a list.
                        let cue = [numbers([1, 1, 0]), b"data".to_vec(), numbers([0, 0, 0])];
                        let label = [numbers([1]), b"A cue\0".to_vec()].concat();
                        let label = iff_chunk(b"labl", &label, true);
                        vec![
                            format,
                            part("bext", &[0x20; 602]),
                            data,
                            part("cue ", &cue.concat()),
                            part("LIST adtl", &label),
                            tag,
                            id3v2,
                            part("xtra", b"odd"),
                        ]
                    }
                }
            }
            Block::Text => {
                let mut common = vec![0, 1];
                common.extend((sound.len() as u32).to_be_bytes());
                common.extend([0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
                if self == TextInAifc {
                    // The kind of compression, and its name as a Pascal string.
                    common.extend(b"NONE\x0Enot compressed\0");
                }
                let common = part("COMM", &common);
                let data = part("SSND", &[&[0; 8], sound].concat());
                match self {
                    TextFirst => vec![common, tag, data, id3v2],
                    TextLast => vec![common, data, id3v2, tag],
                    TextInAifc => {
                        // The version of 1990, the only one there is.
                        let version = part("FVER", &0xA280_5140u32.to_be_bytes());
                        vec![version, common, data, tag, id3v2]
                    }
                    _ => {
                        let (first, second) = tag.split_at(tag.len().div_ceil(2));
                        // One marker with the name `A`.
                        let marker = part("MARK", &[0, 1, 0, 1, 0, 0, 0, 9, 1, b'A']);
                        let applied = part("APPL", b"testodd");
                        vec![
                            first.to_vec(),
                            common,
                            marker,
                            data,
                            id3v2,
                            applied,
                            second.to_vec(),
                        ]
                    }
                }
            }
        };
        parts.list = list.concat();
        parts
    }
}

fn sound(block: Block) -> Vec<u8> {
    match block {
        Block::Ape => file(Format::Mp3, &short(Format::Mp3), &Tags::default()),
        _ => short(Format::Wav).concat(),
    }
}

/// The `COMT` chunk of an AIFF: a count, and for each comment the time, the marker, the
/// length and the text, which a zero byte makes even.
fn comments(list: &[(u32, u16, &str)]) -> Item {
    let mut out = (list.len() as u16).to_be_bytes().to_vec();
    for (time, marker, text) in list {
        out.extend(time.to_be_bytes());
        out.extend(marker.to_be_bytes());
        out.extend((text.len() as u16).to_be_bytes());
        out.extend(text.as_bytes());
        out.extend(vec![0; text.len() % 2]);
    }
    item("COMT", out)
}

/// A front cover in an APE tag: a file name, a zero byte and the image. The flags say
/// that the item is binary.
fn ape_cover() -> Item {
    ape_cover_of(1)
}

/// One of several covers, each of about 5 KB.
fn ape_cover_of(seed: u8) -> Item {
    let mut image = mka_fixture::jpeg_bytes(seed);
    let end = image.split_off(image.len() - 2);
    image.extend(audio_harness::audio(Format::Wav, 13, seed.into()).concat());
    image.extend(end);
    Item {
        flags: 2,
        ..item(
            "Cover Art (Front)",
            [b"cover.jpg\0".to_vec(), image].concat(),
        )
    }
}

/// The items that most tests use. Their order is that of no list, their lengths are odd
/// and even, and some say what TagRex has no field for.
fn own(block: Block) -> Vec<Item> {
    match block {
        Block::Ape => vec![
            item("REPLAYGAIN_TRACK_GAIN", "-6.50 dB"),
            item("Title", "Old title"),
            item("Track", "9/15"),
            item("Artist", "Old artist\0Second artist"),
            ape_cover(),
            item("Year", "1987-05-01"),
            item("Album", "Old album"),
            item("MOOD", "Old mood"),
            item("Comment", "Old note  "),
            item("Genre", "Rock"),
            item("Composer", "Старый автор"),
            item("REPLAYGAIN_TRACK_PEAK", "0.988553"),
        ],
        Block::Info => vec![
            item("ISFT", "Old encoder 1.0\0"),
            item("INAM", "Old title\0"),
            item("ITRK", "9\0"),
            item("IART", "Old artist\0"),
            item("IXYZ", "Not in any list\0"),
            item("ICRD", "1987-05-01\0"),
            item("IPRD", "Old album\0"),
            item("ICMT", "Old note  \0"),
            item("ICOP", "Old rights\0"),
            item("IGNR", "Rock\0"),
        ],
        Block::Text => vec![
            item("ANNO", "First old note"),
            item("AUTH", "Old artist"),
            item("ANNO", "Second note"),
            item("(c) ", "1987 Old label"),
            comments(&[(2_600_000_000, 0, "Old remark"), (2_600_000_061, 0, "Odd")]),
            item("NAME", "Old title"),
        ],
    }
}

/// `items` after an ordinary edit of `field`: an item that is there gets the value or
/// goes, and one that is not there is not added (#621, #655). The comment of an AIFF
/// becomes one annotation.
fn with(block: Block, items: &[Item], field: &str, value: Option<&str>) -> Vec<Item> {
    if let (Block::Ape, Some(pair)) = (block, pair_of(field)) {
        return with_pair(items, pair, value);
    }
    let Some(id) = block.id_of(field) else {
        return items.to_vec();
    };
    let mut value = value.map(str::to_string);
    let mut out = Vec::new();
    for old in items {
        if old.id == id || (id == "ANNO" && old.id == "COMT") {
            out.extend(value.take().map(|value| item(id, value)));
        } else {
            out.push(old.clone());
        }
    }
    out
}

/// The APE item of a number or a total, and which half of the item it is.
fn pair_of(field: &str) -> Option<(&'static str, usize)> {
    Some(match field {
        "track" => ("Track", 0),
        "tracktotal" => ("Track", 1),
        "disc" => ("Disc", 0),
        "disctotal" => ("Disc", 1),
        _ => return None,
    })
}

/// One half of a pair like `9/15` has another value; the other half is the item's own. An
/// item with only a total has `0` as the number, as the app writes it (#640).
fn with_pair(items: &[Item], (id, half): (&str, usize), value: Option<&str>) -> Vec<Item> {
    let mut out = Vec::new();
    for old in items {
        if old.id != id {
            out.push(old.clone());
            continue;
        }
        let text = std::str::from_utf8(&old.value).unwrap();
        let mut halves = text.split('/').map(Some);
        let mut pair = [halves.next().flatten(), halves.next().flatten()];
        pair[half] = value;
        out.extend(match pair {
            [Some("0") | None, None] => None,
            [number, None] => number.map(|number| item(id, number)),
            [number, Some(total)] => Some(item(id, format!("{}/{total}", number.unwrap_or("0")))),
        });
    }
    out
}

fn with_all(block: Block, items: &[Item], edits: &[Edit]) -> Vec<Item> {
    edits.iter().fold(items.to_vec(), |items, (field, value)| {
        with(block, &items, field, *value)
    })
}

// ---------------------------------------------------------------------------
// The ID3v2 tag
// ---------------------------------------------------------------------------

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

fn main_id3v2() -> Vec<u8> {
    id3v2_but(4, &[])
}

// ---------------------------------------------------------------------------
// The batches
// ---------------------------------------------------------------------------

type Edit<'a> = (&'a str, Option<&'a str>);

const ARTIST: Edit = ("artist", Some("New artist"));
const BPM: Edit = ("bpm", Some("140"));

/// One edit of a field that every block has, one of a field that none has, and one that
/// clears the title and the comment of a file with these fields.
fn few_edits(tags: &TagMap) -> [Vec<Edit<'static>>; 3] {
    let mut clear = vec![("albumartist", Some("New album artist"))];
    for field in ["title", "comment"] {
        if tags.contains_key(&TagField::from_storage_key(field)) {
            clear.push((field, None));
        }
    }
    [vec![ARTIST], vec![BPM], clear]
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

/// A change of each field, the removal of each field of the file but the number of a
/// pair, and values of other kinds.
fn single_edits(tags: &TagMap) -> Vec<Vec<Edit<'static>>> {
    // The app does not show a total without a number.
    let has_number = tags.contains_key(&TagField::TrackNumber);
    let set = NEW.iter();
    let set = set.filter(move |(field, _)| has_number || *field != "tracktotal");
    // The app spells the name of this field as the tag that it reads does, and so it can
    // differ after the undo in a file that had only an APE tag.
    let is_ape = tags.contains_key(&TagField::from_storage_key("custom:Mood"));
    let set = set.filter(move |(field, _)| !is_ape || *field != "custom:MOOD");
    let set = set.map(|(field, new)| vec![(*field, Some(*new))]);
    let clear = MAIN.iter().filter(|(field, _)| {
        let has = tags.contains_key(&TagField::from_storage_key(field));
        has && *field != "track"
    });
    let clear = clear.map(|(field, _)| vec![(*field, None)]);
    let odd = [
        ("title", "Новое название"),
        ("artist", "One; Two; Three"),
        ("year", "2024-05-17"),
        ("comment", "A note\nin two lines"),
    ];
    let odd = odd.iter().map(|(field, new)| vec![(*field, Some(*new))]);
    set.chain(clear).chain(odd).collect()
}

fn edits_of(path: &Path, edits: &[Edit]) -> Vec<TagEditDto> {
    let edit = |(field, value): &Edit| TagEditDto {
        path: key(path),
        field: field.to_string(),
        value: value.map(str::to_string),
    };
    edits.iter().map(edit).collect()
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

fn plan_of(app: &App, path: &Path, edits: &[Edit]) -> PlanDto {
    let plan = plan_for(app, &[path.to_path_buf()], edits);
    assert_eq!(plan.changes[0].tag_changes.len(), edits.len(), "{edits:?}");
    plan
}

fn tags(path: &Path) -> TagMap {
    TagEngine::read(path).unwrap().tags
}

fn covers(path: &Path) -> Vec<CoverArt> {
    TagEngine::read_covers(path).unwrap()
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
    /// A program that does not know the second tag.
    Id3v2Only,
}

const BY: [By; 3] = [By::App, By::BothTags, By::Id3v2Only];

/// A library with one file, and the state that an undo has to give.
struct Case {
    library: Library,
    path: PathBuf,
    layout: Layout,
    id3v2: Option<Vec<u8>>,
    items: Vec<Item>,
    parts: Parts,
    tags: TagMap,
}

impl Case {
    /// With [`own`] items, beside an ID3v2 tag or alone.
    fn new(name: &str, layout: Layout, with_id3v2: bool) -> Self {
        let id3v2 = with_id3v2.then(main_id3v2);
        Self::with(name, layout, id3v2, own(layout.block()), "")
    }

    fn with(
        name: &str,
        layout: Layout,
        id3v2: Option<Vec<u8>>,
        items: Vec<Item>,
        code_page: &str,
    ) -> Self {
        let library = Library::open_in_code_page(name, code_page);
        let path = library.dir.join("track");
        let path = path.with_extension(layout.extension());
        let mut case = Self {
            library,
            path,
            layout,
            id3v2,
            items: Vec::new(),
            parts: Parts {
                block: layout.block(),
                list: Vec::new(),
            },
            tags: TagMap::new(),
        };
        case.set_items(items);
        case
    }

    /// The same file with other items in its second tag, in the same library.
    fn set_items(&mut self, items: Vec<Item>) {
        let sound = sound(self.block());
        self.parts = self
            .layout
            .build(self.id3v2.as_deref(), Some(&items), &sound);
        self.items = items;
        self.reset();
        assert!(self.now() == self.parts, "the parser of the test");
        self.tags = tags(&self.path);
    }

    fn block(&self) -> Block {
        self.layout.block()
    }

    /// Put the file of the case back.
    fn reset(&self) {
        put(&self.path, &self.parts.bytes());
    }

    fn now(&self) -> Parts {
        Parts::of(&self.path)
    }

    /// Put the file of the case back and apply a batch with these edits.
    fn apply(&mut self, edits: &[Edit]) -> i64 {
        self.reset();
        let plan = plan_of(&self.library.app, &self.path, edits);
        let id = self.library.apply(&plan).id;
        assert_eq!(tags(&self.path), edited(&self.tags, edits), "{edits:?}");
        id
    }

    fn undo(&mut self, id: i64, context: &str) {
        let report = undo(&mut self.library.app, id, STRICT, context);
        assert_eq!(kept(&report), [""; 0], "{context}");
    }

    /// The items are the same ones, with the same bytes and in the same order, and the
    /// fields and the rest of the file are as they were.
    #[track_caller]
    fn assert_back(&self, context: &str) {
        self.assert_back_at(&self.path, context);
    }

    #[track_caller]
    fn assert_back_at(&self, path: &Path, context: &str) {
        let now = Parts::of(path);
        assert_items(&now, &self.items, context);
        assert_eq!(tags(path), self.tags, "{context}: the fields");
        assert_others(&now, &self.parts, context);
    }

    /// The items say this, and the audio and the other chunks are as they were.
    #[track_caller]
    fn assert_states(&self, items: &[Item], context: &str) {
        let now = self.now();
        let found = now.items();
        let found = found.unwrap_or_else(|| panic!("{context}: no second tag"));
        assert_eq!(stated(&found), stated(items), "{context}: the values");
        self.assert_rest(context);
    }

    /// The same without the ID3v1 tag, which has the newer values too (#1087).
    #[track_caller]
    fn assert_rest(&self, context: &str) {
        let without_v1 = |mut parts: Parts| {
            parts.list.retain(|(name, _)| name != ID3V1);
            parts
        };
        let now = without_v1(self.now());
        assert_others(&now, &without_v1(self.parts.clone()), context);
    }

    #[track_caller]
    fn assert_no_block(&self, context: &str) {
        let found = self.now().items();
        let found = found.map(|items| listed(&items));
        assert_eq!(found, None, "{context}: a second tag");
        self.assert_rest(context);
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
                let mut parts = self.now();
                let id3v2 = id3v2_but(4, &[batch, later].concat());
                let mut list = parts.list.iter_mut();
                list.find(|(name, _)| name == ID3V2).unwrap().1 = id3v2;
                put(&self.path, &parts.bytes());
            }
        }
        assert_eq!(tags(&self.path), expected, "{by:?}: {later:?}");
    }

    /// Another program changes only the second tag.
    fn change_block(&self, change: impl FnOnce(&mut Vec<Item>)) {
        let mut parts = self.now();
        let mut items = parts.items().expect("a second tag");
        change(&mut items);
        parts.set_items(Some(&items));
        put(&self.path, &parts.bytes());
    }

    /// Another program removes the second tag.
    fn drop_block(&self) {
        let mut parts = self.now();
        parts.set_items(None);
        put(&self.path, &parts.bytes());
    }

    /// The app removes the second tag in a batch of its own.
    fn drop_block_in_app(&mut self) {
        let paths = std::slice::from_ref(&self.path);
        let app = &self.library.app;
        let plan = app.preview_remove_tag_block(paths, self.block().key());
        self.library.apply(&plan.unwrap());
    }
}

#[track_caller]
fn assert_items(now: &Parts, items: &[Item], context: &str) {
    // A list with nothing in it says as much as none.
    let found = now.items().unwrap_or_default();
    assert_eq!(listed(&found), listed(items), "{context}: the items");
}

#[track_caller]
fn assert_others(now: &Parts, before: &Parts, context: &str) {
    let names = |list: &[(String, Vec<u8>)]| -> Vec<String> {
        list.iter().map(|(name, _)| name.clone()).collect()
    };
    let (now, before) = (now.others(), before.others());
    assert_eq!(names(&now), names(&before), "{context}: the other parts");
    for ((name, now), (_, before)) in now.iter().zip(&before) {
        assert!(now == before, "{context}: another {name}");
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

// ---------------------------------------------------------------------------
// 1. The same items
// ---------------------------------------------------------------------------

/// The steps of the issue.
#[test]
fn c1_the_steps_of_the_issue() {
    let id3v2 = [
        frame(4, "title", "Main title"),
        frame(4, "artist", "Main artist"),
    ];
    let id3v2 = id3_tag(4, &id3v2);
    let items = vec![item("INAM", "Old title\0"), item("IART", "Old artist\0")];
    let mut case = Case::with("issue", InfoLast, Some(id3v2), items, "");
    let id = case.apply(&[BPM]);
    case.undo(id, "the undo");
    case.assert_back("the undo");
}

#[test]
fn c1_the_items_are_back_after_an_edit_of_each_field() {
    // With no ID3v2 tag the app shows an ID3v1 tag, and not the APE tag beside it.
    for (layout, with_id3v2) in [
        (ApeThenId3v1, true),
        (ApeLast, false),
        (InfoFirst, true),
        (InfoFirst, false),
        (TextLast, true),
        (TextLast, false),
    ] {
        let mut case = Case::new("each-field", layout, with_id3v2);
        for edits in single_edits(&case.tags) {
            let context = format!("{layout:?}, ID3v2: {with_id3v2}, {edits:?}");
            let id = case.apply(&edits);
            case.undo(id, &context);
            case.assert_back(&context);
        }
    }
}

#[test]
fn c1_the_items_are_back_wherever_the_block_stands() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("layouts", layout, with_id3v2);
            for edits in few_edits(&case.tags) {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, {edits:?}");
                let id = case.apply(&edits);
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// A file with an ID3v2.3 tag, and one whose ID3v2 tag has only a few fields.
#[test]
fn c1_the_items_are_back_beside_other_id3v2_tags() {
    let artist = id3_tag(4, &[frame(4, "artist", "Main artist")]);
    for layout in ONE_EACH {
        for (name, id3v2) in [
            ("ID3v2.3", id3v2_but(3, &[])),
            ("only an artist", artist.clone()),
        ] {
            let mut case = Case::with("other-id3v2", layout, Some(id3v2), own(layout.block()), "");
            for edits in [
                vec![ARTIST],
                vec![("title", Some("New title"))],
                vec![("artist", None), BPM],
            ] {
                let context = format!("{layout:?}, {name}, {edits:?}");
                let id = case.apply(&edits);
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

#[test]
fn c1_the_items_are_back_after_an_edit_of_many_fields() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("many-fields", layout, with_id3v2);
            let set: Vec<Edit> = NEW
                .iter()
                .map(|(field, new)| (*field, Some(*new)))
                .collect();
            let paths = std::slice::from_ref(&case.path);
            let app = &case.library.app;
            let plans = [
                app.preview_tag_edits(&edits_of(&case.path, &set)).unwrap(),
                app.preview_clear_tags(paths).unwrap(),
            ];
            for (n, plan) in plans.iter().enumerate() {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, plan {n}");
                case.reset();
                let id = case.library.apply(plan).id;
                case.undo(id, &context);
                let now = case.now();
                assert_items(&now, &case.items, &context);
                assert_others(&now, &case.parts, &context);
                // The undo can show more: a value that only the block had, such as the
                // copyright, is in the ID3v2 tag after it, as before the issue.
                let known = |tags: TagMap| -> TagMap {
                    let known = |field: &TagField| !matches!(field, TagField::Custom(_));
                    tags.into_iter().filter(|(field, _)| known(field)).collect()
                };
                let fields = known(tags(&case.path));
                assert_eq!(fields, known(case.tags.clone()), "{context}: the fields");
            }
        }
    }
}

/// The kinds of second tag that there are in files, each with a name. The app cannot
/// open an AIFF with text that is not UTF-8, so there is none here.
fn shapes(block: Block) -> Vec<(&'static str, Vec<Item>)> {
    let cyrillic = "Старое название";
    match block {
        Block::Ape => vec![
            ("one item", vec![item("Artist", "Old artist")]),
            (
                "only ReplayGain",
                vec![
                    item("replaygain_track_gain", "+1.20 dB"),
                    item("replaygain_track_peak", "0.5"),
                ],
            ),
            (
                "several values, and one empty",
                vec![
                    item("Artist", "One\0Two\0Three"),
                    item("Genre", "Rock\0"),
                    item("Title", ""),
                    item("Album", "Old album"),
                ],
            ),
            (
                "spaces and zero bytes",
                vec![
                    item("Title", "  Old title  "),
                    item("Artist", "Old artist\0\0"),
                    item("Comment", " "),
                ],
            ),
            (
                "keys in capitals",
                vec![
                    item("TITLE", "Old title"),
                    item("ARTIST", "Old artist"),
                    item("ALBUM ARTIST", "Old album artist"),
                    item("TRACK", "09"),
                ],
            ),
            (
                "items of other types",
                vec![
                    ape_cover(),
                    item("Title", "Old title"),
                    Item {
                        flags: 4,
                        ..item("Related", "https://example.com/")
                    },
                    Item {
                        flags: 2,
                        ..item("BinaryStuff", [0, 1, 2, 0xFF, 0])
                    },
                    // A text that a program must not change.
                    Item {
                        flags: 1,
                        ..item("Artist", "Old artist")
                    },
                ],
            ),
            (
                "Cyrillic",
                vec![item("Title", cyrillic), item("Artist", "Ёлка")],
            ),
            (
                "the values of the ID3v2 tag",
                vec![item("Title", "Main title"), item("Artist", "Main artist")],
            ),
        ],
        Block::Info => vec![
            ("one item", vec![item("INAM", "Old title\0")]),
            (
                "no zero byte at the end",
                vec![item("INAM", "Old title"), item("IART", "Old artist")],
            ),
            (
                "spaces and zero bytes",
                vec![
                    item("INAM", "  Old title  \0"),
                    item("IART", "Old artist\0\0\0\0"),
                    item("IPRD", "Old album   "),
                    item("ICMT", " \0"),
                ],
            ),
            (
                "two items of one id",
                vec![
                    item("IART", "First artist\0"),
                    item("INAM", "Old title\0"),
                    item("IART", "Second artist\0"),
                    item("ISFT", "One\0"),
                    item("ISFT", "Another\0"),
                ],
            ),
            (
                "an empty item",
                vec![
                    item("INAM", ""),
                    item("IART", "Old artist\0"),
                    item("IPRD", "\0"),
                ],
            ),
            (
                "the total beside the number",
                vec![item("ITRK", "09/15\0"), item("IART", "Old artist\0")],
            ),
            ("only the encoder", vec![item("ISFT", "Old encoder\0")]),
            (
                "Cyrillic in UTF-8",
                vec![
                    item("INAM", format!("{cyrillic}\0")),
                    item("IART", "Ёлка\0"),
                ],
            ),
            (
                "Cyrillic in windows-1251",
                vec![
                    item("INAM", [cp1251(cyrillic), vec![0]].concat()),
                    item("IART", [cp1251("Ёлка"), vec![0]].concat()),
                ],
            ),
            (
                "one item of several in windows-1251",
                vec![
                    item("IART", "Old artist\0"),
                    item("INAM", [cp1251(cyrillic), vec![0]].concat()),
                    item("IPRD", "Ёлка\0"),
                ],
            ),
            (
                "the values of the ID3v2 tag",
                vec![
                    item("INAM", "Main title"),
                    item("IART", "Main artist\0\0\0"),
                    item("ICRD", "2021-03-04\0"),
                ],
            ),
            ("no items", Vec::new()),
        ],
        Block::Text => vec![
            ("one chunk", vec![item("NAME", "Old title")]),
            (
                "spaces and zero bytes",
                vec![
                    item("NAME", "  Old title  "),
                    item("AUTH", "Old artist\0\0\0"),
                    item("ANNO", "Old note\0"),
                ],
            ),
            (
                "several annotations",
                vec![
                    item("ANNO", "Third"),
                    item("NAME", "Old title"),
                    item("ANNO", "First"),
                    item("ANNO", "First"),
                    item("ANNO", ""),
                    item("AUTH", "Old artist"),
                ],
            ),
            (
                "only a comment with its time",
                vec![comments(&[(3_000_000_001, 0, "Old remark")])],
            ),
            (
                "a comment with a marker, before the annotation",
                vec![
                    comments(&[(1, 0, "Even"), (2_900_000_000, 7, "Odd")]),
                    item("ANNO", "Old note"),
                    item("(c) ", "Old rights"),
                ],
            ),
            (
                "an empty title",
                vec![item("NAME", ""), item("AUTH", "Old artist")],
            ),
            ("only the rights", vec![item("(c) ", "Old rights")]),
            (
                "Cyrillic in UTF-8",
                vec![item("NAME", cyrillic), item("AUTH", "Ёлка")],
            ),
            (
                "the values of the ID3v2 tag",
                vec![
                    item("ANNO", "Main note"),
                    item("ANNO", "Old note"),
                    item("NAME", "Main title"),
                ],
            ),
        ],
    }
}

#[test]
fn c1_c8_every_kind_of_second_tag_is_back() {
    for layout in [ApeThenId3v1, InfoLast, TextFirst] {
        for (code_page, with_id3v2) in [("", true), ("windows-1251", true), ("", false)] {
            let id3v2 = with_id3v2.then(main_id3v2);
            let own = own(layout.block());
            let mut case = Case::with("each-kind", layout, id3v2, own, code_page);
            for (name, items) in shapes(layout.block()) {
                // The app shows the pair in another way when it is in an ID3v2 tag.
                if name == "the total beside the number" && !with_id3v2 {
                    continue;
                }
                case.set_items(items);
                for (n, edits) in few_edits(&case.tags).iter().enumerate() {
                    let context = format!("{name}, {code_page:?}, ID3v2: {with_id3v2}, {edits:?}");
                    let id = case.apply(edits);
                    if n == 1 {
                        case.library.restart();
                    }
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

/// The code page is a setting of the app, and the person can change it in between.
#[test]
fn c1_the_items_are_back_in_another_code_page() {
    let shapes = shapes(Block::Info);
    let mut shapes = shapes.iter();
    let cyrillic = shapes.find(|(name, _)| *name == "one item of several in windows-1251");
    let (_, items) = cyrillic.unwrap();
    for (before, after) in [("", "windows-1251"), ("windows-1251", "koi8-r")] {
        for with_id3v2 in [true, false] {
            let id3v2 = with_id3v2.then(main_id3v2);
            let mut case = Case::with("code-page", InfoFirst, id3v2, items.clone(), before);
            let id = case.apply(&[BPM]);
            case.library.app.apply_settings(&SettingsDto {
                legacy_code_page: after.to_string(),
                ..SettingsDto::default()
            });
            let context = format!("{before:?}, then {after:?}, ID3v2: {with_id3v2}");
            case.undo(id, &context);
            assert_items(&case.now(), &case.items, &context);
        }
    }
}

/// The batch puts an image in, or takes the ones of the file out.
#[test]
fn c1_the_items_are_back_after_a_change_of_images_too() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("images", layout, with_id3v2);
            let before = covers(&case.path);
            for embed in [true, false] {
                if !embed && before.is_empty() {
                    continue;
                }
                for edits in few_edits(&case.tags) {
                    let context =
                        format!("{layout:?}, ID3v2: {with_id3v2}, embed: {embed}, {edits:?}");
                    case.reset();
                    let app = &case.library.app;
                    let mut plan = plan_of(app, &case.path, &edits);
                    let paths = std::slice::from_ref(&case.path);
                    let change = match embed {
                        true => app.preview_cover_embed(paths, &cover()),
                        false => app.preview_cover_remove(paths),
                    };
                    plan.changes[0].cover_change = change.unwrap().changes[0].cover_change.clone();
                    assert!(plan.changes[0].cover_change.is_some());
                    let id = case.library.apply(&plan).id;
                    assert_ne!(covers(&case.path), before, "{context}");
                    case.undo(id, &context);
                    case.assert_back(&context);
                    assert_eq!(covers(&case.path), before, "{context}");
                }
            }
        }
    }
}

/// The change of a block that a plan makes besides its edits.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    Remove(&'static str),
    Convert(&'static str, &'static str),
    Version,
    Encoding,
}

impl Change {
    /// Put this change into a plan with one file.
    fn add_to(self, app: &App, path: &Path, plan: &mut PlanDto) {
        let paths = &[path.to_path_buf()];
        let blocks = match self {
            Self::Remove(kind) => app.preview_remove_tag_block(paths, kind),
            Self::Convert(from, to) => app.preview_convert_tag_block(paths, from, to, None),
            Self::Version => app.preview_convert_tag_block(paths, "id3v2", "id3v2", Some("id3v23")),
            Self::Encoding => app.preview_fix_encoding(paths),
        };
        let blocks = blocks.unwrap_or_else(|err| panic!("{self:?}: {err}"));
        assert_eq!(blocks.changes.len(), 1, "{self:?} has nothing to do");
        plan.changes[0].block_changes = blocks.changes[0].block_changes.clone();
        assert!(!plan.changes[0].block_changes.is_empty());
    }
}

#[track_caller]
fn assert_back_after_a_change_of_a_block(case: &mut Case, change: Change, renames: &[bool]) {
    for edits in few_edits(&case.tags) {
        for rename in renames {
            let context = format!("{:?}, {change:?}, {edits:?}, {rename}", case.layout);
            case.reset();
            let app = &case.library.app;
            let mut plan = plan_of(app, &case.path, &edits);
            change.add_to(app, &case.path, &mut plan);
            if *rename {
                let new = case.path.with_file_name("новое имя");
                let new = new.with_extension(case.layout.extension());
                plan.changes[0].rename_to = Some(key(&new));
            }
            let id = case.library.apply(&plan).id;
            assert_eq!(case.path.exists(), !rename, "{context}");
            case.undo(id, &context);
            assert_eq!(case.library.tree().len(), 1, "{context}");
            case.assert_back(&context);
        }
    }
}

/// The batch also removes the ID3v1 or the ID3v2 tag, or changes the version of the
/// ID3v2 tag.
#[test]
fn c1_the_items_are_back_after_a_change_of_another_block_too() {
    for layout in ONE_EACH {
        let mut case = Case::new("blocks", layout, true);
        let mut changes = vec![Change::Version, Change::Remove("id3v2")];
        if layout == ApeThenId3v1 {
            changes.push(Change::Remove("id3v1"));
        }
        for change in changes {
            assert_back_after_a_change_of_a_block(&mut case, change, &[false, true]);
        }
    }
}

/// The batch writes the block itself: the ID3v2 tag becomes an APE tag, over the one that
/// is there, or the other way round.
#[test]
fn c1_the_items_are_back_after_a_conversion_too() {
    let conversions = [
        (ApeLast, Change::Convert("id3v2", "ape")),
        (ApeThenId3v1, Change::Convert("ape", "id3v2")),
        (InfoLast, Change::Convert("riff", "id3v2")),
        (TextFirst, Change::Convert("aiff", "id3v2")),
    ];
    for (layout, change) in conversions {
        let mut case = Case::new("conversions", layout, true);
        assert_back_after_a_change_of_a_block(&mut case, change, &[false]);
    }
}

/// An ID3v2.3 tag with windows-1251 text that it calls Latin-1.
#[test]
fn c1_the_items_are_back_after_a_fixed_encoding_too() {
    let text = |id, value| id3_frame(3, id, &[vec![0], cp1251(value)].concat());
    let id3v2 = id3_tag(
        3,
        &[
            text(b"TIT2", "Название"),
            text(b"TPE1", "Исполнитель"),
            text(b"TBPM", "128"),
            id3_frame(
                3,
                b"COMM",
                &[b"\0eng\0".to_vec(), cp1251("Заметка")].concat(),
            ),
        ],
    );
    for layout in ONE_EACH {
        let items = own(layout.block());
        let mut case = Case::with("fixed", layout, Some(id3v2.clone()), items, "windows-1251");
        assert_eq!(case.tags[&TagField::Title], "Название");
        assert_back_after_a_change_of_a_block(&mut case, Change::Encoding, &[false]);
    }
}

#[test]
fn c1_the_items_are_back_under_the_old_name() {
    let long = "Длинное имя ".repeat(9);
    let names = [
        vec!["Новое имя"],
        // Only the case differs.
        vec!["TRACK"],
        vec![long.trim_end()],
        vec!["New folder", "Second", "track"],
    ];
    for layout in ONE_EACH {
        let mut case = Case::new("rename", layout, true);
        for name in &names {
            for edits in few_edits(&case.tags) {
                let context = format!("{layout:?}, {name:?}, {edits:?}");
                case.reset();
                let mut renamed = name
                    .iter()
                    .fold(case.library.dir.clone(), |dir, name| dir.join(name));
                renamed.set_extension(case.layout.extension());
                let mut plan = plan_of(&case.library.app, &case.path, &edits);
                plan.changes[0].rename_to = Some(key(&renamed));
                let id = case.library.apply(&plan).id;
                assert!(renamed.is_file(), "{context}");
                case.undo(id, &context);
                assert_eq!(case.library.tree().len(), 1, "{context}");
                case.assert_back(&context);
            }
        }
    }
}

/// Fields, an image, another block and the name in one batch.
#[test]
fn c1_the_items_are_back_after_a_batch_with_all_kinds_of_changes() {
    for layout in LAYOUTS {
        for restart in [false, true] {
            let context = format!("{layout:?}, restart: {restart}");
            let mut case = Case::new("all-kinds", layout, true);
            let app = &case.library.app;
            let paths = std::slice::from_ref(&case.path);
            let mut plan = plan_of(app, &case.path, &[ARTIST, ("bpm", None), ("title", None)]);
            let image = app.preview_cover_embed(paths, &cover()).unwrap();
            let renamed = case.library.dir.join("Новое").join("имя");
            let renamed = renamed.with_extension(case.layout.extension());
            Change::Version.add_to(app, &case.path, &mut plan);
            plan.changes[0].cover_change = image.changes[0].cover_change.clone();
            plan.changes[0].rename_to = Some(key(&renamed));
            let images = covers(&case.path);
            let id = case.library.apply(&plan).id;
            assert!(renamed.is_file());
            if restart {
                case.library.restart();
            }
            case.undo(id, &context);
            case.assert_back(&context);
            assert_eq!(covers(&case.path), images, "{context}");
            assert!(!renamed.exists(), "{context}");
        }
    }
}

/// A file of each kind with items of its own, and some with no second tag.
fn several(library: &Library) -> (Vec<PathBuf>, Vec<Parts>) {
    let files = [
        ("a.mp3", ApeThenId3v1, Some("Old A")),
        ("б.wav", InfoFirst, Some("Old B")),
        ("c.aiff", TextSplit, Some("Old C")),
        ("d.wav", InfoLast, None),
        ("e.mp3", ApeLast, None),
        ("f.wav", InfoAmongOthers, Some("Old F")),
        ("g.aiff", TextFirst, None),
        ("h.mp3", ApeLast, Some("Old H")),
        ("i.aiff", TextLast, Some("Old I")),
    ];
    let mut paths = Vec::new();
    let mut parts = Vec::new();
    for (name, layout, title) in files {
        let block = layout.block();
        let items = title.map(|title| with(block, &own(block), "title", Some(title)));
        let file = layout.build(Some(&main_id3v2()), items.as_deref(), &sound(block));
        paths.push(library.file(name, &file.bytes()));
        parts.push(file);
    }
    (paths, parts)
}

/// The items of the file and the rest of it are the ones of `before`.
#[track_caller]
fn assert_file(path: &Path, before: &Parts, context: &str) {
    let context = format!("{context}, {}", path.display());
    let now = Parts::of(path);
    match before.items() {
        Some(items) => assert_items(&now, &items, &context),
        None => assert!(now.items().is_none(), "{context}: a new second tag"),
    }
    assert_others(&now, before, &context);
}

#[test]
fn c1_c9_each_file_of_a_batch_has_its_own_items_back() {
    let mut library = Library::open("own-items");
    let (paths, parts) = several(&library);
    let mut plan = plan_for(&library.app, &paths, &[ARTIST, ("isrc", None)]);
    for change in &mut plan.changes {
        change.rename_to = Some(change.path.replacen(".", " new.", 1));
        let name = Path::new(&change.path).file_name().unwrap();
        let name = format!("new {}", name.to_string_lossy());
        change.rename_to = Some(key(&library.dir.join(name)));
    }
    let id = library.apply(&plan).id;
    undo(&mut library.app, id, STRICT, "own items");
    for (path, parts) in paths.iter().zip(&parts) {
        assert_file(path, parts, "own items");
    }
}

/// "Undo the others": a file of the batch is no longer there.
#[test]
fn c1_the_other_files_have_their_items_back_when_one_is_missing() {
    for gone in [0, 1] {
        let mut library = Library::open("missing");
        let (paths, parts) = several(&library);
        let id = library
            .apply(&plan_for(&library.app, &paths, &[ARTIST, BPM]))
            .id;
        std::fs::remove_file(&paths[gone]).unwrap();
        undo(&mut library.app, id, WITHOUT_MISSING, "missing");
        assert!(!paths[gone].exists());
        for (n, (path, parts)) in paths.iter().zip(&parts).enumerate() {
            if n != gone {
                assert_file(path, parts, "missing");
            }
        }
    }
}

/// "Undo all, overwrite later edits": the field of the batch does not stay.
#[test]
fn c1_an_undo_over_later_edits_gives_the_items_back() {
    for layout in ONE_EACH {
        for by in BY {
            let mut case = Case::new("overwrite", layout, true);
            let batch = [ARTIST, ("bpm", None)];
            for later in [
                ("artist", Some("Later artist")),
                ("artist", None),
                ("bpm", Some("150")),
            ] {
                let context = format!("{layout:?}, {by:?}, {later:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &[later]);
                let report = undo(&mut case.library.app, id, OVERWRITE, &context);
                assert_eq!(kept(&report), [""; 0], "{context}");
                case.assert_back(&context);
            }
        }
    }
}

/// The person put the file back from a copy: the undo has nothing to correct.
#[test]
fn guard_a_file_that_is_back_already_keeps_its_items() {
    for layout in LAYOUTS {
        let mut case = Case::new("back-already", layout, true);
        for edits in few_edits(&case.tags) {
            let id = case.apply(&edits);
            case.reset();
            case.undo(id, "back already");
            case.assert_back(&format!("{layout:?}, {edits:?}"));
        }
    }
}

/// A batch with only an image or only a name.
#[test]
fn guard_a_batch_without_fields_leaves_the_items() {
    for layout in LAYOUTS {
        let mut case = Case::new("no-fields", layout, true);
        let paths = std::slice::from_ref(&case.path);
        let app = &case.library.app;
        let image = app.preview_cover_embed(paths, &cover()).unwrap();
        let name = app.preview_rename_file(&case.path, "Новое имя").unwrap();
        for plan in [image, name] {
            case.reset();
            let id = case.library.apply(&plan).id;
            case.undo(id, "no fields");
            case.assert_back(&format!("{layout:?}"));
        }
    }
}

/// The write of the tag library would cut the audio in front of an APE tag of version
/// 2000 with no header, so the app refuses to edit such a file (#769).
#[test]
fn guard_an_edit_of_an_ape_tag_that_lacks_its_header_is_refused() {
    let mut library = Library::open("no-header");
    let mut tag = ape_bytes(&own(Block::Ape), 2000)[32..].to_vec();
    // The footer says that there is no header.
    let flags = tag.len() - 12;
    tag[flags..flags + 4].copy_from_slice(&[0; 4]);
    let bytes = [main_id3v2(), sound(Block::Ape), tag].concat();
    let path = library.file("a.mp3", &bytes);
    let plan = plan_of(&library.app, &path, &[ARTIST]);
    assert!(library.app.apply(&plan).is_err());
    assert!(std::fs::read(&path).unwrap() == bytes);
}

// ---------------------------------------------------------------------------
// 2. Redo, and a second undo
// ---------------------------------------------------------------------------

#[test]
fn c2_a_redo_gives_the_tags_of_the_apply_and_a_second_undo_the_same_items() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("redo", layout, with_id3v2);
            for edits in few_edits(&case.tags) {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, {edits:?}");
                let mut id = case.apply(&edits);
                let applied = (tags(&case.path), case.now().items().unwrap());
                case.undo(id, &context);
                case.assert_back(&context);
                for _ in 0..2 {
                    assert_eq!(case.library.app.redo_count(), 1, "{context}");
                    let again = case.library.app.redo_with(&mut |_| {});
                    let again = again.unwrap_or_else(|err| panic!("{context}: redo: {err}"));
                    id = again.expect("a batch to redo").id;
                    let items = case.now().items().expect("a second tag");
                    assert_eq!(stated(&items), stated(&applied.1), "{context}: redo");
                    assert_eq!(tags(&case.path), applied.0, "{context}: redo");
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

/// Each undo takes the newest batch. The state before the second batch is the one that
/// the first batch left.
#[test]
fn c1_c2_a_stack_of_batches_goes_back_and_forward_step_by_step() {
    for layout in LAYOUTS {
        for restart in [false, true] {
            let mut case = Case::new("stack", layout, true);
            let steps: [&[Edit]; 3] = [
                &[ARTIST],
                &[
                    ("album", Some("New album")),
                    ("artist", Some("Third artist")),
                    ("comment", None),
                ],
                &[("bpm", None), ("genre", Some("Jazz"))],
            ];
            let mut states = vec![case.items.clone()];
            let mut ids = Vec::new();
            for edits in steps {
                let plan = plan_of(&case.library.app, &case.path, edits);
                ids.push(case.library.apply(&plan).id);
                states.push(case.now().items().unwrap());
            }
            // The last batch removes the block.
            let mut plan = plan_of(&case.library.app, &case.path, &[("isrc", None)]);
            let block = case.block().key();
            Change::Remove(block).add_to(&case.library.app, &case.path, &mut plan);
            ids.push(case.library.apply(&plan).id);
            assert!(case.now().items().is_none());
            if restart {
                case.library.restart();
            }
            for (n, id) in ids.iter().enumerate().rev() {
                let context = format!("{layout:?}, undo of batch {n}, restart: {restart}");
                case.undo(*id, &context);
                assert_items(&case.now(), &states[n], &context);
            }
            case.assert_back("all undone");
            for (n, state) in states[1..].iter().enumerate() {
                let context = format!("{layout:?}, redo of batch {n}");
                let redone = case.library.app.redo_with(&mut |_| {});
                assert!(redone.unwrap().is_some(), "{context}");
                let items = case.now().items().unwrap();
                assert_eq!(stated(&items), stated(state), "{context}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Newer values
// ---------------------------------------------------------------------------

/// A value of the batch and a later one for each field that a block has.
const LATER: [(&str, &str, &str); 7] = [
    ("title", "New", "Later title"),
    ("artist", "New", "Later artist"),
    ("album", "New", "Later album"),
    ("year", "2024", "2025"),
    ("comment", "New", "Later note"),
    ("track", "7", "8"),
    ("genre", "Pop", "Jazz"),
];

fn later_edits(block: Block) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    let all = LATER.into_iter();
    all.filter(move |(field, _, _)| block.id_of(field).is_some())
}

/// What the tests of this criterion expect of an ordinary edit.
#[test]
fn c3_guard_what_an_ordinary_edit_leaves() {
    for layout in ONE_EACH {
        let mut case = Case::new("ordinary", layout, true);
        let block = case.block();
        for (field, _, later) in later_edits(block) {
            for value in [Some(later), None] {
                // The numbers of an APE tag have a test of their own.
                if field == "track" && (value.is_none() || block == Block::Ape) {
                    continue;
                }
                let edit = (field, value);
                case.apply(&[edit]);
                let id = block.id_of(field).unwrap();
                let of_field = |items: &[Item]| -> Vec<String> {
                    let is_of_field = |item: &&Item| {
                        item.id == id
                            || (block, field, &item.id[..]) == (Block::Text, "comment", "COMT")
                    };
                    stated(
                        &items
                            .iter()
                            .filter(is_of_field)
                            .cloned()
                            .collect::<Vec<_>>(),
                    )
                };
                let expected = with(block, &case.items, field, value);
                let found = case.now().items().unwrap();
                assert_eq!(
                    of_field(&found),
                    of_field(&expected),
                    "{layout:?}, {edit:?}"
                );
            }
        }
    }
}

/// "Undo the untouched": the batch changed two fields, and one was edited since.
#[test]
fn c3_a_kept_field_has_its_newer_value_in_the_block_and_the_others_their_own() {
    for layout in ONE_EACH {
        for by in BY {
            let mut case = Case::new("kept", layout, true);
            for (n, (field, new, later)) in later_edits(layout.block()).enumerate() {
                // The other field of the batch: one that the block has, or not.
                let other = match n % 2 {
                    0 => BPM,
                    _ if field == "artist" => ("title", Some("New title")),
                    _ => ARTIST,
                };
                let batch = [(field, Some(new)), other];
                let later = [(field, Some(later))];
                let context = format!("{layout:?}, {by:?}, {batch:?}, {later:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &later);
                let refused = run(&mut case.library.app, id, STRICT).unwrap_err();
                assert_eq!(code(&refused), "error.plan.changedSinceApplied");
                if n % 3 == 0 {
                    case.library.restart();
                }
                let report = undo(&mut case.library.app, id, KEEP, &context);
                assert_eq!(kept(&report), [field], "{context}");
                let expected = with_all(case.block(), &case.items, &later);
                case.assert_states(&expected, &context);
                assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
            }
        }
    }
}

/// The batch did not change the field, so the undo does not ask and leaves it.
#[test]
fn c3_a_field_outside_the_batch_has_its_newer_value_in_the_block() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for layout in ONE_EACH {
        for by in BY {
            let mut case = Case::new("outside", layout, true);
            for (n, (field, _, later)) in later_edits(layout.block()).enumerate() {
                for (m, batch) in [ARTIST, ("title", None), BPM].into_iter().enumerate() {
                    if batch.0 == field {
                        continue;
                    }
                    let mode = modes[(n + m) % 3];
                    let later = [(field, Some(later))];
                    let context = format!("{layout:?}, {by:?}, {batch:?}, {later:?}, {mode:?}");
                    let id = case.apply(&[batch]);
                    case.edit_later(by, &[batch], &later);
                    if m == 1 {
                        case.library.restart();
                    }
                    let report = undo(&mut case.library.app, id, mode, &context);
                    assert_eq!(kept(&report), [""; 0], "{context}");
                    let expected = with_all(case.block(), &case.items, &later);
                    case.assert_states(&expected, &context);
                    assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
                }
            }
        }
    }
}

/// The same in a file that had only the second tag before the batch.
#[test]
fn c3_a_newer_value_in_a_file_that_had_no_id3v2_tag() {
    for layout in LAYOUTS {
        for by in [By::App, By::BothTags] {
            let mut case = Case::new("no-id3v2", layout, false);
            for (batch, mode) in [
                (vec![ARTIST], STRICT),
                (vec![ARTIST, ("title", Some("New title"))], KEEP),
                (vec![ARTIST, ("title", None)], KEEP),
            ] {
                let later = [("title", Some("Later title"))];
                let context = format!("{layout:?}, {by:?}, {batch:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &later);
                undo(&mut case.library.app, id, mode, &context);
                assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
                if batch.contains(&("title", None)) {
                    // The item was gone, and an edit adds none. The issue does not say
                    // if it comes back, but it must not say something else.
                    let id = case.block().id_of("title").unwrap();
                    let items = case.now().items().unwrap();
                    let mut titles = items.iter().filter(|item| item.id == id);
                    assert!(
                        titles.all(|item| item.value.starts_with(b"Later title")),
                        "{context}: {:?}",
                        listed(&items)
                    );
                    continue;
                }
                let expected = with_all(case.block(), &case.items, &later);
                case.assert_states(&expected, &context);
            }
        }
    }
}

/// Both kinds of a newer value together, and an overwritten one.
#[test]
fn c3_several_newer_values_of_one_file() {
    let batch = [ARTIST, ("title", Some("New title")), ("isrc", None)];
    let later = [
        ("artist", Some("Later artist")),
        ("album", Some("Later album")),
        ("comment", None),
    ];
    for layout in LAYOUTS {
        for by in BY {
            let mut case = Case::new("several", layout, true);
            for (mode, stays) in [(KEEP, &later[..]), (OVERWRITE, &later[1..])] {
                let context = format!("{layout:?}, {by:?}, {mode:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &later);
                undo(&mut case.library.app, id, mode, &context);
                let expected = with_all(case.block(), &case.items, stays);
                case.assert_states(&expected, &context);
                assert_eq!(tags(&case.path), edited(&case.tags, stays), "{context}");
            }
        }
    }
}

/// The newer value is that there is none.
#[test]
fn c3_a_field_that_was_cleared_later_is_not_in_the_block() {
    for layout in ONE_EACH {
        for by in BY {
            let mut case = Case::new("cleared", layout, true);
            for field in ["title", "comment"] {
                // In the batch with another field, and outside the batch.
                for (batch, mode) in [
                    (vec![(field, Some("New")), ARTIST], KEEP),
                    (vec![ARTIST], STRICT),
                    (vec![BPM], KEEP),
                ] {
                    let later = [(field, None)];
                    let context = format!("{layout:?}, {by:?}, {field}, {batch:?}");
                    let id = case.apply(&batch);
                    case.edit_later(by, &batch, &later);
                    undo(&mut case.library.app, id, mode, &context);
                    let expected = with_all(case.block(), &case.items, &later);
                    case.assert_states(&expected, &context);
                    assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
                }
            }
        }
    }
}

/// The block has no item for the newer value, and gets none.
#[test]
fn c3_a_newer_value_that_the_block_does_not_have_leaves_the_items() {
    for layout in ONE_EACH {
        let mut case = Case::new("no-place", layout, true);
        for later in [
            ("bpm", Some("150")),
            ("isrc", None),
            ("publisher", Some("L")),
        ] {
            for by in [By::App, By::BothTags] {
                for (batch, mode) in [
                    (vec![ARTIST], STRICT),
                    (vec![ARTIST, (later.0, Some("90"))], KEEP),
                ] {
                    let context = format!("{layout:?}, {by:?}, {mode:?}, {later:?}");
                    let id = case.apply(&batch);
                    case.edit_later(by, &batch, &[later]);
                    undo(&mut case.library.app, id, mode, &context);
                    case.assert_states(&case.items, &context);
                    let expected = edited(&case.tags, &[later]);
                    assert_eq!(tags(&case.path), expected, "{context}");
                }
            }
        }
    }
}

/// One newer value in a block of each kind: the other items are its own, also two of one
/// id, an image, and a comment with its time.
#[test]
fn c3_the_other_items_of_every_kind_of_block_are_their_own() {
    for layout in [ApeLast, InfoFirst, TextSplit] {
        let mut case = Case::new("own-kinds", layout, true);
        let block = case.block();
        for (name, items) in shapes(block) {
            if name == "no items" || name.ends_with("windows-1251") {
                continue;
            }
            case.set_items(items);
            for (batch, mode) in [
                (vec![ARTIST], STRICT),
                (vec![BPM, ("title", Some("New title"))], KEEP),
            ] {
                let later = [("title", Some("Later title"))];
                let context = format!("{layout:?}, {name}, {mode:?}");
                let id = case.apply(&batch);
                case.edit_later(By::BothTags, &batch, &later);
                undo(&mut case.library.app, id, mode, &context);
                let mut expected = with_all(block, &case.items, &later);
                if name == "keys in capitals" {
                    // The case of a letter in an APE key means nothing.
                    expected[0].value = b"Later title".to_vec();
                }
                let same_case = |items: &[Item]| {
                    let lower = |item: &Item| Item {
                        id: item.id.to_lowercase(),
                        ..item.clone()
                    };
                    stated(&items.iter().map(lower).collect::<Vec<_>>())
                };
                let found = case.now().items().expect("a second tag");
                // An item with no text can be one that the block does not have.
                if name.contains("empty") {
                    let titled = |items: &[Item]| -> Vec<Item> {
                        let id = block.id_of("title").unwrap();
                        items.iter().filter(|item| item.id != id).cloned().collect()
                    };
                    let (found, expected) = (titled(&found), titled(&expected));
                    assert_eq!(same_case(&found), same_case(&expected), "{context}");
                    continue;
                }
                assert_eq!(same_case(&found), same_case(&expected), "{context}");
            }
        }
    }
}

/// The number of a track and the total are two fields in one item of an APE tag. The
/// batch changed one, and the other was edited later.
#[test]
fn c3_a_later_number_beside_a_total_of_the_batch() {
    for layout in ONE_EACH {
        for by in [By::App, By::BothTags] {
            let mut case = Case::new("pair", layout, true);
            let batch = [("tracktotal", Some("20"))];
            let later = [("track", Some("8"))];
            let context = format!("{layout:?}, {by:?}");
            let id = case.apply(&batch);
            case.edit_later(by, &batch, &later);
            case.undo(id, &context);
            // `8/15` in an APE tag.
            let expected = with_all(case.block(), &case.items, &later);
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
        }
    }
}

/// A list whose track number has no total has no place for it, and an APE tag has. The
/// number stays its own.
#[test]
fn c3_a_later_total_of_tracks_does_not_bring_the_track_number() {
    for layout in ONE_EACH {
        for by in [By::App, By::BothTags] {
            let mut case = Case::new("total", layout, true);
            let later = [("tracktotal", Some("20"))];
            let context = format!("{layout:?}, {by:?}");
            let id = case.apply(&[ARTIST]);
            case.edit_later(by, &[ARTIST], &later);
            case.undo(id, &context);
            // `9/20` in an APE tag.
            let expected = with_all(case.block(), &case.items, &later);
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
        }
    }
}

/// The number, the total and the item of the tracks and of the discs.
const PAIRS: [(&str, &str, &str); 2] = [
    ("track", "tracktotal", "Track"),
    ("disc", "disctotal", "Disc"),
];

/// [`main_id3v2`] with this artist, and these pairs instead of its own.
fn id3v2_with_pairs(artist: &str, pairs: [Option<&str>; 2]) -> Vec<u8> {
    let frames = MAIN.iter().filter_map(|(field, value)| match *field {
        "track" => pairs[0].map(|pair| frame(4, field, pair)),
        "artist" => Some(frame(4, field, artist)),
        _ => Some(frame(4, field, value)),
    });
    let mut frames: Vec<Vec<u8>> = frames.collect();
    frames.extend(pairs[1].map(|pair| id3_frame(4, b"TPOS", &text_utf16(pair))));
    id3_tag(4, &frames)
}

/// An MP3 with the track `5/12` and the disc `1/2` in ID3v2, and these in APE.
fn numbered(name: &str, track: &str, disc: &str) -> Case {
    let id3v2 = id3v2_with_pairs("Main artist", [Some("5/12"), Some("1/2")]);
    let mut items = own(Block::Ape);
    let old = items.iter_mut().find(|item| item.id == "Track");
    old.unwrap().value = track.as_bytes().to_vec();
    items.insert(4, item("Disc", disc));
    let case = Case::with(name, ApeThenId3v1, Some(id3v2), items, "");
    for (field, value) in [
        ("track", "5"),
        ("tracktotal", "12"),
        ("disc", "1"),
        ("disctotal", "2"),
    ] {
        assert_eq!(case.tags[&TagField::from_storage_key(field)], value);
    }
    case
}

/// The later edits of one pair. The app takes the total away with the number.
fn pair_edits(number: &'static str, total: &'static str) -> [Vec<Edit<'static>>; 5] {
    [
        vec![(number, Some("8"))],
        vec![(total, Some("20"))],
        vec![(number, Some("8")), (total, Some("20"))],
        vec![(total, None)],
        vec![(number, None), (total, None)],
    ]
}

/// The changelog of #655: an APE tag follows a save, an edited field is updated in it and
/// a cleared one is taken out.
#[test]
fn c3_an_ordinary_edit_of_a_number_gets_into_an_ape_tag() {
    let mut case = numbered("ordinary-pair", "9/15", "3/4");
    for (number, total, id) in PAIRS {
        for edits in pair_edits(number, total) {
            case.apply(&edits);
            let items = case.now().items().unwrap();
            let found = items.iter().find(|item| item.id == id);
            let found = found.map(|item| String::from_utf8(item.value.clone()).unwrap());
            for (field, value) in &edits {
                // The issue does not say what the other half is before the undo.
                let mut halves = found.iter().flat_map(|pair| pair.split('/'));
                let half = halves.nth(usize::from(*field == total));
                assert_eq!(half, *value, "{edits:?}: {found:?}");
            }
            // The other pair stays as it is.
            let is_other = |item: &&Item| ["Track", "Disc"].contains(&&*item.id) && item.id != id;
            let other = |items: &[Item]| {
                listed(&items.iter().filter(is_other).cloned().collect::<Vec<_>>())
            };
            assert_eq!(other(&items), other(&case.items), "{edits:?}");
        }
    }
}

#[test]
fn c1_the_numbers_of_an_ape_tag_are_back() {
    for (track, disc) in [("9/15", "3/4"), ("09/15", "3"), ("9", "03/04")] {
        let mut case = numbered("numbers", track, disc);
        for (number, total, _) in PAIRS {
            for edits in pair_edits(number, total) {
                let context = format!("{track}, {disc}, {edits:?}");
                let id = case.apply(&edits);
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// A later number or total, set or cleared, in the batch or not. The other half of the
/// item is its own, also when the batch changed it. When every field of the batch was
/// edited later, the undo restores none, and the block stays as it is (criterion 6).
#[test]
fn c3_c6_the_later_half_of_a_pair_is_in_the_ape_tag_beside_its_own_half() {
    let mut case = numbered("halves", "9/15", "3/4");
    for (number, total, id) in PAIRS {
        for batch in [
            vec![ARTIST],
            vec![ARTIST, (number, Some("7"))],
            vec![(total, Some("30"))],
            vec![(number, Some("7")), (total, Some("30"))],
        ] {
            for later in pair_edits(number, total) {
                for by in BY {
                    let context = format!("{by:?}, {batch:?}, {later:?}");
                    let batch_id = case.apply(&batch);
                    if by == By::Id3v2Only {
                        let now = edited(&tags(&case.path), &later);
                        let of = |name: &str| now.get(&TagField::from_storage_key(name)).cloned();
                        let pairs = PAIRS.map(|(number, total, _)| match (of(number), of(total)) {
                            (Some(number), Some(total)) => Some(format!("{number}/{total}")),
                            (number, _) => number,
                        });
                        let pairs = pairs.each_ref().map(Option::as_deref);
                        let id3v2 = id3v2_with_pairs(&now[&TagField::Artist], pairs);
                        let mut parts = case.now();
                        let old = parts.list.iter_mut().find(|(name, _)| name == ID3V2);
                        old.unwrap().1 = id3v2;
                        put(&case.path, &parts.bytes());
                        assert_eq!(tags(&case.path), now, "{context}: the later edit");
                    } else {
                        case.edit_later(by, &batch, &later);
                    }
                    let before = case.now().items().unwrap();
                    undo(&mut case.library.app, batch_id, KEEP, &context);
                    assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
                    let is_later = |(field, _): &Edit| later.iter().any(|(name, _)| name == field);
                    if batch.iter().all(is_later) {
                        assert_items(&case.now(), &before, &context);
                        continue;
                    }
                    // Such as `8/15`, `9/20`, `8/20`, `9` and no item for the tracks.
                    let expected = with_all(Block::Ape, &case.items, &later);
                    let has_item = expected.iter().any(|item| item.id == id);
                    assert_eq!(has_item, later[0] != (number, None), "{context}");
                    case.assert_states(&expected, &context);
                }
            }
        }
    }
}

/// An item with a number alone has no other half to keep.
#[test]
fn c3_a_later_number_in_an_ape_item_without_a_total() {
    let mut case = numbered("no-half", "9", "3");
    for (number, _, _) in PAIRS {
        for by in [By::App, By::BothTags] {
            let context = format!("{by:?}, {number}");
            let later = [(number, Some("8"))];
            let id = case.apply(&[ARTIST]);
            case.edit_later(by, &[ARTIST], &later);
            case.undo(id, &context);
            let expected = with_all(Block::Ape, &case.items, &later);
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
        }
    }
}

/// The track number of a RIFF INFO list can state the total too.
#[test]
fn c3_the_later_half_of_a_pair_is_in_the_info_list_beside_its_own_half() {
    let mut items = own(Block::Info);
    replace(&mut items, &item("ITRK", "9/15"));
    let mut case = Case::with("info-pair", InfoFirst, Some(main_id3v2()), items, "");
    for (half, later) in [(0, ("track", Some("8"))), (1, ("tracktotal", Some("20")))] {
        for by in [By::App, By::BothTags] {
            let context = format!("{by:?}, {later:?}");
            let id = case.apply(&[ARTIST]);
            case.edit_later(by, &[ARTIST], &[later]);
            case.undo(id, &context);
            let expected = with_pair(&case.items, ("ITRK", half), later.1);
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &[later]), "{context}");
        }
    }
}

/// The app shows the values of the APE tag when it is the first in the read priority. (A
/// WAV and an AIFF with an ID3v2 tag show that one in any priority.)
#[test]
fn c3_a_newer_value_stays_when_the_app_reads_the_ape_tag_first() {
    let later = [("title", Some("Later title"))];
    let settings = SettingsDto {
        read_priority: vec!["ape".to_string(), "id3v2".to_string()],
        ..SettingsDto::default()
    };
    for layout in [ApeLast, ApeThenId3v1] {
        let mut case = Case::new("ape-first", layout, true);
        case.library.app.apply_settings(&settings);
        case.tags = tags(&case.path);
        assert_eq!(case.tags[&TagField::Title], "Old title", "{layout:?}");
        for by in [By::App, By::BothTags] {
            for (batch, mode) in [
                (vec![ARTIST], STRICT),
                (vec![ARTIST, ("title", Some("New title"))], KEEP),
            ] {
                let context = format!("{layout:?}, {by:?}, {batch:?}");
                let id = case.apply(&batch);
                case.edit_later(by, &batch, &later);
                undo(&mut case.library.app, id, mode, &context);
                let expected = with_all(case.block(), &case.items, &later);
                case.assert_states(&expected, &context);
                assert_eq!(tags(&case.path), edited(&case.tags, &later), "{context}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. A change only in the second tag
// ---------------------------------------------------------------------------

/// Another value for each item of [`own`] that a program can change alone.
fn foreign(block: Block) -> Vec<Item> {
    match block {
        Block::Ape => vec![
            item("Title", "Foreign title"),
            item("Album", "Foreign album"),
            item("Track", "3/4"),
            item("REPLAYGAIN_TRACK_GAIN", "-1.00 dB"),
            item("MOOD", "Foreign mood"),
        ],
        Block::Info => vec![
            item("INAM", "Foreign title\0"),
            item("IPRD", "Foreign album\0"),
            item("ITRK", "3\0"),
            item("ICRD", "2003\0"),
            item("ISFT", "Another program\0"),
            item("ICOP", "Foreign rights\0"),
            item("IXYZ", "Foreign\0"),
        ],
        Block::Text => vec![
            item("NAME", "Foreign title"),
            item("(c) ", "Foreign rights"),
        ],
    }
}

fn replace(items: &mut [Item], new: &Item) {
    let old = items.iter_mut().find(|old| old.id == new.id);
    *old.unwrap_or_else(|| panic!("no {}", new.id)) = new.clone();
}

#[test]
fn c4_an_item_that_another_program_changed_stays() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("changed", layout, with_id3v2);
            for (n, new) in foreign(layout.block()).iter().enumerate() {
                for batch in [ARTIST, BPM] {
                    let mode = modes[n % 3];
                    let context = format!("{layout:?}, {with_id3v2}, {batch:?}, {mode:?}, {new:?}");
                    let id = case.apply(&[batch]);
                    case.change_block(|items| replace(items, new));
                    if n == 0 {
                        case.library.restart();
                    }
                    undo(&mut case.library.app, id, mode, &context);
                    let mut expected = case.items.clone();
                    replace(&mut expected, new);
                    case.assert_states(&expected, &context);
                    // The ID3v2 tag does not have the value.
                    assert_eq!(tags(&case.path), case.tags, "{context}");
                }
            }
        }
    }
}

/// The program changed the comment of an AIFF. The batch had made one annotation of all
/// of them, or left them alone.
#[test]
fn c4_a_note_that_another_program_changed_stays() {
    for with_id3v2 in [true, false] {
        let mut case = Case::new("note", TextLast, with_id3v2);
        for batch in [ARTIST, BPM] {
            let context = format!("ID3v2: {with_id3v2}, {batch:?}");
            let new = item("ANNO", "Foreign note");
            let id = case.apply(&[batch]);
            case.change_block(|items| replace(items, &new));
            case.undo(id, &context);
            let items = case.now().items().unwrap();
            assert!(items.contains(&new), "{context}: {:?}", listed(&items));
            for name in ["NAME", "AUTH", "(c) "] {
                let named = |items: &[Item]| items.iter().find(|item| item.id == name).cloned();
                assert_eq!(named(&items), named(&case.items), "{context}");
            }
        }
    }
}

#[test]
fn c4_an_item_that_another_program_added_stays() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for layout in ONE_EACH {
        let mut items = own(layout.block());
        items.retain(|item| item.id != "(c) " && item.id != "ICOP");
        let added = match layout.block() {
            Block::Ape => vec![
                item("REPLAYGAIN_ALBUM_GAIN", "-2.00 dB"),
                item("Label", "Foreign label"),
                item("Foreign key", "Foreign"),
            ],
            Block::Info => vec![
                item("ICOP", "Foreign rights\0"),
                item("IENG", "Foreign engineer\0"),
                item("IABC", "Foreign\0"),
            ],
            Block::Text => vec![item("(c) ", "Foreign rights")],
        };
        let mut case = Case::with("added", layout, Some(main_id3v2()), items, "");
        for (n, new) in added.iter().enumerate() {
            for batch in [ARTIST, BPM, ("title", None)] {
                let context = format!("{layout:?}, {batch:?}, {new:?}");
                let id = case.apply(&[batch]);
                case.change_block(|items| items.insert(0, new.clone()));
                undo(&mut case.library.app, id, modes[n], &context);
                let expected = [&case.items[..], std::slice::from_ref(new)].concat();
                case.assert_states(&expected, &context);
                assert_eq!(tags(&case.path), case.tags, "{context}");
            }
        }
    }
}

#[test]
fn c4_an_item_that_another_program_removed_stays_away() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for layout in LAYOUTS {
        let mut case = Case::new("taken", layout, true);
        for (n, gone) in foreign(layout.block()).iter().enumerate() {
            for batch in [ARTIST, BPM] {
                let context = format!("{layout:?}, {batch:?}, {}", gone.id);
                let id = case.apply(&[batch]);
                case.change_block(|items| items.retain(|item| item.id != gone.id));
                undo(&mut case.library.app, id, modes[n % 3], &context);
                let mut expected = case.items.clone();
                expected.retain(|item| item.id != gone.id);
                case.assert_states(&expected, &context);
                assert_eq!(tags(&case.path), case.tags, "{context}");
            }
        }
    }
}

/// A program saves a new BPM in ID3v2, writes the other values into both tags, and
/// signs the second one.
#[test]
fn c4_c3_a_program_that_writes_both_tags_changes_an_item_of_its_own() {
    for layout in LAYOUTS {
        let mut case = Case::new("signed", layout, true);
        let foreign = foreign(layout.block());
        let signed = foreign.iter().find(|item| {
            let ids = ["REPLAYGAIN_TRACK_GAIN", "ISFT", "(c) "];
            ids.contains(&item.id.as_str())
        });
        let signed = signed.unwrap();
        for batch in [ARTIST, ("title", None)] {
            let context = format!("{layout:?}, {batch:?}");
            let later = ("bpm", Some("150"));
            let id = case.apply(&[batch]);
            case.edit_later(By::BothTags, &[batch], &[later]);
            case.change_block(|items| replace(items, signed));
            case.undo(id, &context);
            let mut expected = case.items.clone();
            replace(&mut expected, signed);
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &[later]), "{context}");
        }
    }
}

/// The batch did change the field, so the undo gives the item its own value back.
#[test]
fn c1_c4_an_item_of_a_field_of_the_batch_is_back_over_a_foreign_value() {
    for layout in ONE_EACH {
        let mut case = Case::new("of-batch", layout, true);
        let foreign = foreign(layout.block());
        for value in [Some("New title"), None] {
            let context = format!("{layout:?}, {value:?}");
            let id = case.apply(&[("title", value)]);
            case.change_block(|items| {
                items.retain(|item| item.id != foreign[0].id);
                items.push(foreign[0].clone());
            });
            case.undo(id, &context);
            case.assert_states(&case.items, &context);
        }
    }
}

/// The program writes the values that the batch left there with other bytes: they are no
/// newer values, so the items are back.
#[test]
fn c4_the_same_value_in_another_spelling_is_not_a_change() {
    let info: [(&str, &[u8]); 8] = [
        ("INAM", b"Main title"),
        ("INAM", b"Main title\0\0\0\0"),
        ("INAM", b"Main title  \0"),
        ("IPRD", b"Main album"),
        ("ICRD", b"2021"),
        ("ITRK", b"05\0"),
        ("ITRK", b"5/12\0"),
        ("IGNR", b"Techno\0\0"),
    ];
    let text: [(&str, &[u8]); 4] = [
        ("NAME", b"Main title\0"),
        ("NAME", b"Main title "),
        ("ANNO", b"Main note\0"),
        ("ANNO", b"Main note  "),
    ];
    for (layout, spellings) in [(InfoLast, &info[..]), (TextFirst, &text[..])] {
        let mut case = Case::new("spelling", layout, true);
        for batch in [ARTIST, BPM] {
            for (id, value) in spellings {
                let new = item(id, value);
                let context = format!("{layout:?}, {batch:?}, {new:?}");
                let batch_id = case.apply(&[batch]);
                case.change_block(|items| replace(items, &new));
                case.undo(batch_id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// The batch does not write the other items of an APE tag. So one of them has its own
/// bytes or those of the program, and says the same.
#[test]
fn c4_the_same_value_in_another_spelling_in_an_ape_tag() {
    let spellings = [
        ("Album", item("ALBUM", "Old album")),
        ("Track", item("Track", "09/15")),
        ("Title", item("Title", "Old title\0")),
    ];
    let mut case = Case::new("ape-spelling", ApeLast, true);
    for batch in [ARTIST, BPM] {
        for (old, new) in &spellings {
            let context = format!("{batch:?}, {new:?}");
            let id = case.apply(&[batch]);
            case.change_block(|items| {
                let at = items.iter().position(|item| item.id == *old).unwrap();
                items[at] = new.clone();
            });
            case.undo(id, &context);
            let mut respelled = case.items.clone();
            let at = respelled.iter().position(|item| item.id == *old);
            respelled[at.unwrap()] = new.clone();
            let found = stated(&case.now().items().unwrap());
            assert!(
                found == stated(&case.items) || found == stated(&respelled),
                "{context}: {found:#?}"
            );
        }
    }
}

/// A Russian program writes the same words in its code page. The app cannot open an AIFF
/// with such text, so there it is only UTF-8.
#[test]
fn c4_a_cyrillic_value_in_another_code_page_is_not_a_change() {
    let main = [("title", Some("Название")), ("artist", Some("Ёлка"))];
    // An ID3v2.3 tag that calls its windows-1251 text Latin-1.
    let text = |id, value| id3_frame(3, id, &[vec![0], cp1251(value)].concat());
    let frames = [
        text(b"TIT2", "Название"),
        text(b"TPE1", "Ёлка"),
        text(b"TALB", "Альбом"),
        text(b"TBPM", "128"),
    ];
    let tags = [
        ("UTF-16", id3v2_but(4, &main)),
        ("windows-1251", id3_tag(3, &frames)),
    ];
    for layout in [InfoFirst, InfoLast, TextLast] {
        for (name, id3v2) in &tags {
            let own = own(layout.block());
            let id3v2 = Some(id3v2.clone());
            let mut case = Case::with("cyrillic", layout, id3v2, own, "windows-1251");
            assert_eq!(case.tags[&TagField::Title], "Название", "{name}");
            for bytes in [cp1251("Название"), "Название".as_bytes().to_vec()] {
                if layout == TextLast && std::str::from_utf8(&bytes).is_err() {
                    continue;
                }
                let new = item(case.block().id_of("title").unwrap(), &bytes);
                for batch in [ARTIST, BPM] {
                    let bytes = bytes.escape_ascii();
                    let context = format!("{layout:?}, ID3v2 in {name}, {batch:?}, {bytes}");
                    let id = case.apply(&[batch]);
                    case.change_block(|items| replace(items, &new));
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

/// The second tag had no item for a field that the ID3v2 tag has. The program adds it,
/// with a value of its own or with the one of the ID3v2 tag.
#[test]
fn c4_an_added_item_of_a_field_that_only_id3v2_had_stays() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for (layout, field) in [
        (ApeLast, "album"),
        (ApeThenId3v1, "album"),
        (InfoFirst, "album"),
        (InfoLast, "album"),
        (TextFirst, "title"),
        (TextLast, "title"),
    ] {
        let block = layout.block();
        let id = block.id_of(field).unwrap();
        let mut items = own(block);
        items.retain(|item| item.id != id);
        let mut case = Case::with("added-known", layout, Some(main_id3v2()), items, "");
        let same = case.tags[&TagField::from_storage_key(field)].clone();
        for (n, value) in ["Foreign value", &same].into_iter().enumerate() {
            let new = item(id, value);
            for (m, batch) in [ARTIST, BPM].into_iter().enumerate() {
                let context = format!("{layout:?}, {batch:?}, {value}");
                let batch_id = case.apply(&[batch]);
                case.change_block(|items| items.push(new.clone()));
                if n != m {
                    case.library.restart();
                }
                undo(&mut case.library.app, batch_id, modes[n + m], &context);
                let expected = [&case.items[..], std::slice::from_ref(&new)].concat();
                case.assert_states(&expected, &context);
                assert_eq!(tags(&case.path), case.tags, "{context}");
            }
        }
    }
}

/// The program writes a value that only looks like the one of the ID3v2 tag: it says
/// more, or something else.
#[test]
fn c4_a_foreign_value_near_the_one_of_id3v2_stays() {
    let modes = [STRICT, KEEP, OVERWRITE];
    let cyrillic = [("title", Some("Название"))];
    // The last title has as many letters as the one in the ID3v2 tag.
    let near = [
        ("comment", "Main note and more text"),
        ("comment", "More text before Main note"),
        ("year", "2021-05-06"),
        ("track", "5/20"),
        ("title", "Who is it?"),
        ("title", "Why not?"),
    ];
    for layout in ONE_EACH {
        let block = layout.block();
        for code_page in ["", "windows-1251"] {
            let id3v2 = Some(id3v2_but(4, &cyrillic));
            let mut case = Case::with("near", layout, id3v2, own(block), code_page);
            for (n, (field, value)) in near.into_iter().enumerate() {
                let Some(id) = block.id_of(field) else {
                    continue;
                };
                let new = item(id, value);
                for batch in [ARTIST, BPM] {
                    let context = format!("{layout:?}, {code_page:?}, {batch:?}, {value}");
                    let batch_id = case.apply(&[batch]);
                    case.change_block(|items| replace(items, &new));
                    undo(&mut case.library.app, batch_id, modes[n % 3], &context);
                    assert_eq!(tags(&case.path), case.tags, "{context}");
                    if id == "ANNO" {
                        // The issue does not say what the other notes are then.
                        let items = case.now().items().unwrap();
                        assert!(items.contains(&new), "{context}: {:?}", listed(&items));
                        continue;
                    }
                    let mut expected = case.items.clone();
                    replace(&mut expected, &new);
                    case.assert_states(&expected, &context);
                }
            }
        }
    }
}

/// The undo of a fixed encoding puts the whole old ID3v2 tag back, so a later value of
/// another field is not in it either. The item of that field has its own value then.
#[test]
fn c4_c1_a_later_value_that_the_old_id3v2_tag_replaces_is_not_in_the_block() {
    let text = |id, value| id3_frame(3, id, &[vec![0], cp1251(value)].concat());
    let id3v2 = id3_tag(
        3,
        &[
            text(b"TIT2", "Название"),
            text(b"TPE1", "Исполнитель"),
            text(b"TALB", "Альбом"),
            text(b"TBPM", "128"),
        ],
    );
    for layout in LAYOUTS {
        let items = own(layout.block());
        let mut case = Case::with(
            "fixed-later",
            layout,
            Some(id3v2.clone()),
            items,
            "windows-1251",
        );
        assert_eq!(case.tags[&TagField::Album], "Альбом");
        // The text of an AIFF has no album.
        for later in [
            ("album", Some("Later album")),
            ("title", Some("Later title")),
        ] {
            for by in [By::App, By::BothTags] {
                for restart in [false, true] {
                    let context = format!("{layout:?}, {by:?}, {later:?}, restart: {restart}");
                    case.reset();
                    let app = &case.library.app;
                    let mut plan = plan_of(app, &case.path, &[ARTIST]);
                    Change::Encoding.add_to(app, &case.path, &mut plan);
                    let id = case.library.apply(&plan).id;
                    case.edit_later(by, &[ARTIST], &[later]);
                    if restart {
                        case.library.restart();
                    }
                    case.undo(id, &context);
                    // The undo gives the ID3v2 tag its old value.
                    assert_eq!(tags(&case.path), case.tags, "{context}: the fields");
                    case.assert_back(&context);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

/// A broken APE tag with two front covers. An edit of the BPM does not write the tag, and
/// its undo must not lose one of them either.
#[test]
fn c1_guard_two_covers_of_one_key_stay() {
    for layout in [ApeLast, ApeThenId3v1, ApeWithoutHeader, ApeThenLyrics3] {
        for (name, second) in [("different", 2), ("equal", 1)] {
            for with_id3v2 in [true, false] {
                let mut items = own(Block::Ape);
                items.insert(2, ape_cover_of(second));
                let id3v2 = with_id3v2.then(main_id3v2);
                let mut case = Case::with("two-covers", layout, id3v2, items, "");
                for restart in [false, true] {
                    let context =
                        format!("{layout:?}, {name}, ID3v2: {with_id3v2}, restart: {restart}");
                    let id = case.apply(&[BPM]);
                    if restart {
                        case.library.restart();
                    }
                    case.undo(id, &context);
                    case.assert_back(&context);
                    let same = case.now().part(APE) == case.parts.part(APE);
                    assert!(same, "{context}: other bytes of the APE tag");
                }
            }
        }
    }
}

/// The history of an edit of a field has no copy of the images in the APE tag.
#[test]
fn c1_large_images_in_an_ape_tag_are_back_and_not_in_the_history() {
    const IMAGE: usize = 1_000_000;
    let mut library = Library::open("large-images");
    let mut paths = Vec::new();
    let mut files = Vec::new();
    for seed in 1..=4 {
        let noise = audio_harness::audio(Format::Wav, IMAGE / 400, seed).concat();
        assert_eq!(noise.len(), IMAGE);
        let image = [b"cover.png\0\x89PNG\r\n\x1A\n".to_vec(), noise].concat();
        let mut items = own(Block::Ape);
        let old = items.iter_mut().find(|item| item.flags == 2);
        old.unwrap().value = image;
        let file = ApeThenId3v1.build(Some(&main_id3v2()), Some(&items), &sound(Block::Ape));
        paths.push(library.file(&format!("{seed}.mp3"), &file.bytes()));
        files.push(file);
    }
    let history_size = |library: &Library| -> u64 {
        let files = std::fs::read_dir(&library.base)
            .unwrap()
            .map(Result::unwrap);
        let files = files.filter(|file| file.file_name().to_string_lossy().contains("journal"));
        files.map(|file| file.metadata().unwrap().len()).sum()
    };
    let before = history_size(&library);
    let edits = [ARTIST, ("title", None), BPM];
    let id = library.apply(&plan_for(&library.app, &paths, &edits)).id;
    let grown = history_size(&library).saturating_sub(before);
    assert!(
        grown < IMAGE as u64 / 2,
        "{grown} bytes for 4 images of {IMAGE}"
    );
    library.restart();
    undo(&mut library.app, id, STRICT, "large images");
    for (path, file) in paths.iter().zip(&files) {
        // Not `assert_file`: a difference would print the image.
        let (now, own) = (Parts::of(path).items().unwrap(), file.items().unwrap());
        let ids = |items: &[Item]| items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&now), ids(&own), "{path:?}");
        for (now, own) in now.iter().zip(&own) {
            assert!(now == own, "{path:?}: another {}", own.id);
        }
        assert_others(&Parts::of(path), file, "large images");
    }
}

// ---------------------------------------------------------------------------
// 5. A block that was removed
// ---------------------------------------------------------------------------

#[test]
fn c5_a_block_removed_after_the_batch_does_not_come_back() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("removed", layout, with_id3v2);
            for by_app in [false, true] {
                for (n, edits) in few_edits(&case.tags).iter().enumerate() {
                    let context = format!("{layout:?}, {with_id3v2}, {by_app}, {edits:?}");
                    let id = case.apply(edits);
                    if by_app {
                        case.drop_block_in_app();
                    } else {
                        case.drop_block();
                    }
                    case.assert_no_block("removed");
                    if n == 1 {
                        case.library.restart();
                    }
                    undo(&mut case.library.app, id, modes[n], &context);
                    case.assert_no_block(&context);
                    assert_eq!(tags(&case.path), case.tags, "{context}");
                }
            }
        }
    }
}

fn title_and_artist(block: Block) -> Vec<Item> {
    let mut items = own(block);
    items.retain(|item| {
        let id = Some(item.id.as_str());
        id == block.id_of("title") || id == block.id_of("artist")
    });
    assert_eq!(items.len(), 2);
    items
}

/// An ordinary edit removes the block when it clears every field that it holds.
#[test]
fn c5_a_block_that_a_later_edit_emptied_does_not_come_back() {
    let clear = [("title", None), ("artist", None)];
    for layout in LAYOUTS {
        let items = title_and_artist(layout.block());
        let mut case = Case::with("emptied", layout, Some(main_id3v2()), items, "");
        for by in [By::App, By::BothTags] {
            for (batch, mode, back) in [
                (BPM, STRICT, &[][..]),
                (ARTIST, OVERWRITE, &[("artist", Some("Main artist"))]),
            ] {
                let context = format!("{layout:?}, {by:?}, {batch:?}");
                let id = case.apply(&[batch]);
                case.edit_later(by, &[batch], &clear);
                case.assert_no_block("emptied");
                undo(&mut case.library.app, id, mode, &context);
                case.assert_no_block(&context);
                let expected = edited(&edited(&case.tags, &clear), back);
                assert_eq!(tags(&case.path), expected, "{context}");
            }
        }
    }
}

/// The batch changed fields and removed the block.
#[test]
fn c5_c1_a_block_that_the_batch_removed_comes_back() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("comes-back", layout, with_id3v2);
            for edits in few_edits(&case.tags) {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, {edits:?}");
                case.reset();
                let app = &case.library.app;
                let mut plan = plan_of(app, &case.path, &edits);
                Change::Remove(case.block().key()).add_to(app, &case.path, &mut plan);
                let id = case.library.apply(&plan).id;
                case.assert_no_block(&context);
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// The batch cleared every field, so nothing was left in the block.
#[test]
fn c5_c1_a_block_that_the_batch_emptied_comes_back() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            for restart in [false, true] {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, restart: {restart}");
                let id3v2 = with_id3v2.then(main_id3v2);
                let items = title_and_artist(layout.block());
                let mut case = Case::with("batch-emptied", layout, id3v2, items, "");
                let paths = std::slice::from_ref(&case.path);
                let plan = case.library.app.preview_clear_tags(paths).unwrap();
                let id = case.library.apply(&plan).id;
                case.assert_no_block(&context);
                if restart {
                    case.library.restart();
                }
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// The batch did nothing but remove the block. What TagRex shows comes back.
#[test]
fn c5_guard_a_block_that_was_removed_alone_comes_back() {
    for layout in LAYOUTS {
        let items = title_and_artist(layout.block());
        let mut case = Case::with("alone", layout, Some(main_id3v2()), items, "");
        let paths = std::slice::from_ref(&case.path);
        let app = &case.library.app;
        let plan = app.preview_remove_tag_block(paths, case.block().key());
        let id = case.library.apply(&plan.unwrap()).id;
        case.undo(id, "alone");
        case.assert_states(&case.items, &format!("{layout:?}"));
    }
}

// ---------------------------------------------------------------------------
// 6. "Undo the untouched" that restores no field
// ---------------------------------------------------------------------------

#[test]
fn c6_a_file_of_which_no_field_goes_back_keeps_its_block() {
    let one = (vec![ARTIST], vec![("artist", Some("Later artist"))]);
    let two = (
        vec![ARTIST, ("bpm", None)],
        vec![("artist", None), BPM, ("title", Some("Later title"))],
    );
    for layout in LAYOUTS {
        for by in BY {
            let mut case = Case::new("nothing-back", layout, true);
            for (n, (batch, later)) in [&one, &two].into_iter().enumerate() {
                let context = format!("{layout:?}, {by:?}, {batch:?}, {later:?}");
                let id = case.apply(batch);
                case.edit_later(by, batch, later);
                // An item that TagRex does not show is another one too.
                let foreign = foreign(layout.block());
                case.change_block(|items| replace(items, foreign.last().unwrap()));
                let before = case.now().items().unwrap();
                if n == 1 {
                    case.library.restart();
                }
                let report = undo(&mut case.library.app, id, KEEP, &context);
                assert_eq!(kept(&report).len(), batch.len(), "{context}");
                assert_items(&case.now(), &before, &context);
                assert_eq!(tags(&case.path), edited(&case.tags, later), "{context}");
            }
        }
    }
}

/// The image and the name go back, but no field does.
#[test]
fn c6_the_block_stays_when_only_the_image_and_the_name_go_back() {
    for layout in LAYOUTS {
        let mut case = Case::new("no-field", layout, true);
        let images = covers(&case.path);
        let new = case.path.with_file_name("новое имя");
        let new = new.with_extension(case.layout.extension());
        let paths = std::slice::from_ref(&case.path);
        let mut plan = plan_of(&case.library.app, &case.path, &[ARTIST]);
        let image = case.library.app.preview_cover_embed(paths, &cover());
        plan.changes[0].cover_change = image.unwrap().changes[0].cover_change.clone();
        plan.changes[0].rename_to = Some(key(&new));
        let id = case.library.apply(&plan).id;
        undo_harness::edit_outside(&new, TagField::Artist, "Later artist");
        let before = Parts::of(&new).items().unwrap();
        let context = format!("{layout:?}");
        let report = undo(&mut case.library.app, id, KEEP, &context);
        assert_eq!(kept(&report), ["artist"], "{context}");
        assert!(!new.exists(), "{context}");
        assert_eq!(covers(&case.path), images, "{context}");
        assert_items(&case.now(), &before, &context);
        case.assert_rest(&context);
        assert_eq!(tags(&case.path)[&TagField::Artist], "Later artist");
    }
}

/// One file keeps its fields, the other files get theirs back.
#[test]
fn c6_c1_only_the_file_that_was_edited_keeps_its_block() {
    for kept_file in [0, 1, 2] {
        let mut library = Library::open("one-edited");
        let (paths, parts) = several(&library);
        let id = library.apply(&plan_for(&library.app, &paths, &[ARTIST])).id;
        undo_harness::edit_outside(&paths[kept_file], TagField::Artist, "Later artist");
        let before = Parts::of(&paths[kept_file]);
        undo(&mut library.app, id, KEEP, "one edited");
        for (n, (path, parts)) in paths.iter().zip(&parts).enumerate() {
            let expected = if n == kept_file { &before } else { parts };
            assert_file(path, expected, "one edited");
        }
    }
}

// ---------------------------------------------------------------------------
// 7. An undo that stops part-way
// ---------------------------------------------------------------------------

/// Everything is written, and then the history cannot be. The next undo, in a new
/// session, gives the same, also where a newer value stays. (The history refuses to let
/// the batch go. With a locked history the app would wait for 20 seconds.)
#[test]
fn c7_an_undo_that_stops_at_the_history_can_be_started_again() {
    let mut library = Library::open("history");
    let (paths, parts) = several(&library);
    let batch = [ARTIST, ("title", Some("New title")), ("comment", None)];
    let mut plan = plan_for(&library.app, &paths, &batch);
    let renamed = paths[5].with_file_name("новое.wav");
    plan.changes[5].rename_to = Some(key(&renamed));
    let id = library.apply(&plan).id;
    // One file of each kind has a newer value.
    for path in &paths[..3] {
        undo_harness::edit_outside(path, TagField::Artist, "Later artist");
    }

    let journal = library.base.join("journal.sqlite");
    let other = rusqlite::Connection::open(journal).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE DELETE ON batches
             BEGIN SELECT RAISE(ABORT, 'stopped by the test'); END",
        )
        .unwrap();
    let failed = run(&mut library.app, id, KEEP).unwrap_err();
    assert_eq!(code(&failed), "error.journal", "{failed}");
    assert_eq!(tags(&paths[3])[&TagField::Artist], "Main artist");
    other.execute_batch("DROP TRIGGER stop").unwrap();
    drop(other);
    assert_eq!(history(&library.app), [id]);
    library.restart();
    undo(&mut library.app, id, KEEP, "started again");
    for (path, parts) in paths.iter().zip(&parts).skip(3) {
        assert_file(path, parts, "started again");
    }
    for (path, parts) in paths.iter().zip(&parts).take(3) {
        let later = ("artist", Some("Later artist"));
        let expected = with_all(parts.block, &parts.items().unwrap(), &[later]);
        let found = Parts::of(path).items().unwrap();
        assert_eq!(stated(&found), stated(&expected), "{path:?}");
    }
    assert_eq!(history(&library.app), [0i64; 0]);
}

/// The app was killed in the undo: the ID3v2 tag is back, and the block says the same as
/// it, or still what the batch wrote.
#[test]
fn c7_an_undo_that_was_killed_before_the_block_is_finished() {
    for layout in LAYOUTS {
        let mut case = Case::new("killed", layout, true);
        for (n, edits) in few_edits(&case.tags).iter().enumerate() {
            for of_batch in [true, false] {
                let context = format!("{layout:?}, {edits:?}, of the batch: {of_batch}");
                let id = case.apply(edits);
                let main: Vec<Edit> = MAIN
                    .iter()
                    .map(|(field, value)| (*field, Some(*value)))
                    .filter(|(field, _)| *field != "track")
                    .collect();
                let mut now = case.now();
                let id3v2 = now.list.iter_mut().find(|(name, _)| name == ID3V2);
                id3v2.unwrap().1 = main_id3v2();
                // The fields of an APE tag that the batch did not change are its own.
                let copied: Vec<Edit> = main
                    .into_iter()
                    .filter(|(field, _)| {
                        case.block() != Block::Ape || edits.iter().any(|(name, _)| name == field)
                    })
                    .collect();
                if !of_batch {
                    let items = with_all(case.block(), &now.items().unwrap(), &copied);
                    now.set_items(Some(&items));
                }
                put(&case.path, &now.bytes());
                if n == 1 {
                    case.library.restart();
                }
                case.undo(id, &context);
                assert_items(&case.now(), &case.items, &context);
                assert_eq!(tags(&case.path), case.tags, "{context}");
            }
        }
    }
}

/// One file of the batch cannot be written, each in turn.
#[cfg(unix)]
#[test]
fn c7_an_undo_that_stops_at_a_read_only_file_can_be_started_again() {
    use undo_harness::Shut;
    for layout in ONE_EACH {
        for locked in [0, 1] {
            for restart in [false, true] {
                let mut library = Library::open("read-only");
                let block = layout.block();
                let before = layout.build(Some(&main_id3v2()), Some(&own(block)), &sound(block));
                let paths = ["A", "B"].map(|dir| {
                    let name = format!("{dir}/track.{}", block.extension());
                    library.file(&name, &before.bytes())
                });
                let id = library
                    .apply(&plan_for(&library.app, &paths, &[ARTIST, ("title", None)]))
                    .id;
                let applied = std::fs::read(&paths[locked]).unwrap();
                let (Some(folder), Some(file)) = (
                    Shut::folder(paths[locked].parent().unwrap()),
                    Shut::new(&paths[locked], 0o444),
                ) else {
                    return;
                };
                run(&mut library.app, id, STRICT).unwrap_err();
                let now = std::fs::read(&paths[locked]).unwrap();
                assert!(now == applied, "{layout:?}: the locked file");
                assert_eq!(history(&library.app), [id]);
                drop((folder, file));
                if restart {
                    library.restart();
                }
                undo(&mut library.app, id, STRICT, "started again");
                for path in &paths {
                    assert_file(path, &before, "started again");
                }
            }
        }
    }
}

/// A write that a full disk stops, at many places of the file: the audio and the other
/// parts are whole, no tag is there in part, and the next undo gives the items back.
#[cfg(unix)]
#[test]
fn c7_an_undo_that_a_failed_write_stops_can_be_started_again() {
    write_limit::alone(
        "c7_an_undo_that_a_failed_write_stops_can_be_started_again",
        || {
            let title = "A long title ".repeat(1000);
            let note = "A long note ".repeat(1500);
            for layout in [ApeThenId3v1, InfoFirst, InfoLast, TextLast] {
                let mut library = Library::open("full-disk");
                let block = layout.block();
                // The journal is a file too, and must stay shorter than the limits.
                let sound = sound(block);
                let sound = sound.repeat(1_000_000 / sound.len());
                let id3v2 = id3v2_but(4, &[("title", Some(title.trim_end()))]);
                let items = with(block, &own(block), "comment", Some(note.trim_end()));
                let before = layout.build(Some(&id3v2), Some(&items), &sound);
                let bytes = before.bytes();
                let path = library.file(&format!("a.{}", layout.extension()), &bytes);
                let tags_before = tags(&path);
                let edits = [("title", Some("New title")), ARTIST, ("comment", None)];
                // As one apply and one undo leave it, so that the lengths are known.
                let plan = plan_of(&library.app, &path, &edits);
                let id = library.apply(&plan).id;
                let short = std::fs::metadata(&path).unwrap().len() as usize;
                let of_batch = stated(&Parts::of(&path).items().unwrap());
                undo(&mut library.app, id, STRICT, "the lengths");
                let whole = std::fs::metadata(&path).unwrap().len() as usize;
                assert!(short + 1000 < whole, "{layout:?}: {short}, {whole}");
                // A whole value of an item: its own, the one of the batch, or the one of
                // the ID3v2 tag.
                let of_main: Vec<Item> = with_all(
                    block,
                    &items,
                    &MAIN.map(|(field, value)| match field {
                        "title" => (field, Some(title.trim_end())),
                        _ => (field, Some(value.split('/').next().unwrap())),
                    }),
                );
                let whole_items = [stated(&items), of_batch, stated(&of_main)].concat();

                let mut stopped = 0;
                for limit in [
                    short - 200,
                    short - 1,
                    short,
                    short + 5_000,
                    (short + whole) / 2,
                    whole - 5_000,
                    whole - 200,
                    whole - 1,
                ] {
                    for once in [false, true] {
                        let context = format!("{layout:?}, {limit} of {whole}, once: {once}");
                        put(&path, &bytes);
                        let plan = plan_of(&library.app, &path, &edits);
                        let id = library.apply(&plan).id;
                        let (result, reached) =
                            write_limit::with(limit, once, || run(&mut library.app, id, STRICT));
                        if reached && result.is_err() {
                            stopped += 1;
                            let now = Parts::of(&path);
                            assert_others_but_id3v1(&now, &before, &context);
                            for item in stated(&now.items().unwrap_or_default()) {
                                assert!(
                                    whole_items.contains(&item),
                                    "{context}: an item in part: {item:.200}"
                                );
                            }
                            let now = tags(&path);
                            assert!(
                                now == tags_before || now == edited(&tags_before, &edits),
                                "{context}: the fields in part"
                            );
                            assert_eq!(history(&library.app)[0], id, "{context}");
                            undo(&mut library.app, id, STRICT, &context);
                        } else {
                            result.unwrap_or_else(|err| panic!("{context}: {err}"));
                        }
                        assert_file(&path, &before, &context);
                        assert_eq!(tags(&path), tags_before, "{context}");
                    }
                }
                assert!(stopped >= 6, "{layout:?}: {stopped} undos failed");
                let journal = std::fs::metadata(library.base.join("journal.sqlite"));
                assert!((journal.unwrap().len() as usize) < sound.len());
            }
        },
    );
}

#[track_caller]
fn assert_others_but_id3v1(now: &Parts, before: &Parts, context: &str) {
    let [now, before] = [now, before].map(|parts| {
        let mut parts = parts.clone();
        parts.list.retain(|(name, _)| name != ID3V1);
        parts
    });
    assert_others(&now, &before, context);
}

// ---------------------------------------------------------------------------
// 8. After a restart, and from the journal of an older version
// ---------------------------------------------------------------------------

#[test]
fn c8_the_items_are_back_after_a_restart() {
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            let mut case = Case::new("restart", layout, with_id3v2);
            for edits in few_edits(&case.tags) {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, {edits:?}");
                let id = case.apply(&edits);
                case.library.restart();
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// "As today", by the table of the issue: an APE tag has the values of the ID3v2 tag in
/// the fields of the edit, a RIFF INFO list in each field that it has, and the text of an
/// AIFF in the title, the artist and the comment. What the edit cleared is gone.
#[test]
fn c8_guard_a_batch_of_an_older_version_is_undone_as_before() {
    for layout in ONE_EACH {
        for n in 0..3 {
            let mut case = Case::new("older", layout, true);
            let edits = few_edits(&case.tags)[n].clone();
            let context = format!("{layout:?}, {edits:?}");
            let id = case.apply(&edits);
            use_the_journal_of_an_older_version(&mut case.library);
            case.undo(id, &context);
            let mut expected = case.items.clone();
            for (field, value) in MAIN {
                let edit = edits.iter().find(|(name, _)| *name == field);
                let is_cleared = edit.is_some_and(|(_, value)| value.is_none());
                if edit.is_some() || case.block() != Block::Ape {
                    let value = value.split('/').next().filter(|_| !is_cleared);
                    expected = with(case.block(), &expected, field, value);
                }
            }
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), case.tags, "{context}");
            let redo = case.library.app.redo_with(&mut |_| {});
            assert!(redo.is_ok_and(|batch| batch.is_some()), "{context}: redo");
        }
    }
}

// ---------------------------------------------------------------------------
// A WAV with two RIFF INFO lists
// ---------------------------------------------------------------------------

/// Each item is there once, in the order of before, in one list or in two.
#[test]
fn c1_c2_c8_the_items_of_two_lists_are_back() {
    for with_id3v2 in [true, false] {
        let mut case = Case::new("two-lists", InfoTwice, with_id3v2);
        for edits in few_edits(&case.tags) {
            for restart in [false, true] {
                let context = format!("ID3v2: {with_id3v2}, {edits:?}, restart: {restart}");
                let id = case.apply(&edits);
                let applied = tags(&case.path);
                if restart {
                    case.library.restart();
                }
                case.undo(id, &context);
                case.assert_back(&context);
                let again = case.library.app.redo_with(&mut |_| {}).unwrap();
                assert_eq!(tags(&case.path), applied, "{context}: redo");
                case.undo(again.expect("a batch to redo").id, &context);
                case.assert_back(&context);
            }
        }
    }
}

#[test]
fn c3_a_newer_value_beside_two_lists() {
    let mut case = Case::new("two-lists-later", InfoTwice, true);
    // One item of the first list, and one of the second.
    for later in [
        ("title", Some("Later title")),
        ("album", Some("Later album")),
    ] {
        for by in BY {
            let context = format!("{by:?}, {later:?}");
            let id = case.apply(&[ARTIST]);
            case.edit_later(by, &[ARTIST], &[later]);
            case.undo(id, &context);
            let expected = with_all(Block::Info, &case.items, &[later]);
            case.assert_states(&expected, &context);
            assert_eq!(tags(&case.path), edited(&case.tags, &[later]), "{context}");
        }
    }
}

#[test]
fn c5_c6_two_lists_that_are_gone_or_not_undone() {
    let mut case = Case::new("two-lists-gone", InfoTwice, true);
    for mode in [STRICT, KEEP, OVERWRITE] {
        let id = case.apply(&[ARTIST]);
        case.drop_block();
        undo(&mut case.library.app, id, mode, "gone");
        case.assert_no_block(&format!("{mode:?}"));
        assert_eq!(tags(&case.path), case.tags, "{mode:?}");
    }
    let id = case.apply(&[ARTIST]);
    case.edit_later(By::App, &[ARTIST], &[("artist", Some("Later artist"))]);
    let before = case.now();
    undo(&mut case.library.app, id, KEEP, "nothing goes back");
    assert!(case.now() == before, "another file");
}

// ---------------------------------------------------------------------------
// 9. A file without such a block, and the rest of the file
// ---------------------------------------------------------------------------

#[test]
fn c9_guard_a_file_without_a_second_tag_does_not_get_one() {
    let modes = [STRICT, KEEP, OVERWRITE];
    for layout in LAYOUTS {
        for with_id3v2 in [true, false] {
            // An MP3 with no tag at all has no field to come back.
            if !with_id3v2 && layout.block() == Block::Ape {
                continue;
            }
            let mut library = Library::open("no-block");
            let block = layout.block();
            let id3v2 = with_id3v2.then(main_id3v2);
            let parts = layout.build(id3v2.as_deref(), None, &sound(block));
            let path = library.file(&format!("a.{}", layout.extension()), &parts.bytes());
            let before = tags(&path);
            for (n, mode) in modes.into_iter().enumerate() {
                let context = format!("{layout:?}, ID3v2: {with_id3v2}, {mode:?}");
                put(&path, &parts.bytes());
                let edits = [ARTIST, ("title", Some("New title"))];
                let id = library.apply(&plan_of(&library.app, &path, &edits)).id;
                let later = [("album", Some("Later album"))];
                if n > 0 {
                    undo_harness::edit_outside(&path, TagField::Album, "Later album");
                }
                undo(&mut library.app, id, mode, &context);
                let now = Parts::of(&path);
                assert!(now.items().is_none(), "{context}: a second tag");
                assert_others_but_id3v1(&now, &parts, &context);
                let expected = edited(&before, &later[..n.min(1)]);
                assert_eq!(tags(&path), expected, "{context}");
            }
        }
    }
}

/// "As today" is what the undo of the same edit leaves in a file without a second tag:
/// the ID3v2 tag and the rest of the file do not depend on that tag.
#[test]
fn c9_the_rest_of_the_file_is_the_one_of_a_file_without_a_second_tag() {
    for layout in LAYOUTS {
        let id3v2 = main_id3v2();
        let block = layout.block();
        let control = layout.build(Some(&id3v2), None, &sound(block));
        let mut library = Library::open("control");
        let path = library.file(&format!("a.{}", layout.extension()), &control.bytes());
        let all = match ONE_EACH.contains(&layout) {
            true => single_edits(&tags(&path)),
            false => few_edits(&tags(&path)).to_vec(),
        };
        let mut expected = Vec::new();
        for edits in &all {
            put(&path, &control.bytes());
            let id = library.apply(&plan_of(&library.app, &path, edits)).id;
            undo(&mut library.app, id, STRICT, "control");
            expected.push(Parts::of(&path));
        }
        // One library at a time.
        drop(library);
        let mut case = Case::new("rest", layout, true);
        for (edits, expected) in all.iter().zip(&expected) {
            let context = format!("{layout:?}, {edits:?}");
            let id = case.apply(edits);
            case.undo(id, &context);
            let now = case.now();
            assert!(
                now.part(ID3V2) == expected.part(ID3V2),
                "{context}: another ID3v2 tag"
            );
            assert_others(&now, expected, &context);
            assert_items(&now, &case.items, &context);
        }
    }
}
