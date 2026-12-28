//! Matroska audio (`.mka`) files, read by this crate itself (#1023): the tag
//! backend has no Matroska support.
//!
//! The reader walks the EBML structure of the file with bounds checks at every
//! step. A size a file states is never trusted for an allocation: a value is
//! read only when it lies inside its parent and inside the file, and the text
//! and number values it keeps have their own small limits. A damaged element
//! ends the walk of its parent, so a damaged file reads as far as it is whole.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

use crate::model::{multi_value_separator, CoverArt, CoverKind, TagField};

pub mod write;

// Element IDs, from RFC 9559.
const EBML: u32 = 0x1A45_DFA3;
const DOC_TYPE: u32 = 0x4282;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
const DURATION: u32 = 0x4489;
const TITLE: u32 = 0x7BA9;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_UID: u32 = 0x73C5;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const AUDIO: u32 = 0xE1;
const SAMPLING_FREQUENCY: u32 = 0xB5;
const OUTPUT_SAMPLING_FREQUENCY: u32 = 0x78B5;
const CHANNELS: u32 = 0x9F;
const CLUSTER: u32 = 0x1F43_B675;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const CUES: u32 = 0x1C53_BB6B;
const CHAPTERS: u32 = 0x1043_A770;
const TAGS: u32 = 0x1254_C367;
const TAG: u32 = 0x7373;
const TARGETS: u32 = 0x63C0;
const TARGET_TYPE_VALUE: u32 = 0x68CA;
const TARGET_TYPE: u32 = 0x63CA;
const TAG_TRACK_UID: u32 = 0x63C5;
const TAG_EDITION_UID: u32 = 0x63C9;
const TAG_CHAPTER_UID: u32 = 0x63C4;
const TAG_ATTACHMENT_UID: u32 = 0x63C6;
const SIMPLE_TAG: u32 = 0x67C8;
const TAG_NAME: u32 = 0x45A3;
const TAG_LANGUAGE: u32 = 0x447A;
const TAG_LANGUAGE_BCP47: u32 = 0x447B;
const TAG_STRING: u32 = 0x4487;
const ATTACHMENTS: u32 = 0x1941_A469;
const ATTACHED_FILE: u32 = 0x61A7;
const FILE_DESCRIPTION: u32 = 0x467E;
const FILE_NAME: u32 = 0x466E;
const FILE_MEDIA_TYPE: u32 = 0x4660;
const FILE_DATA: u32 = 0x465C;
const FILE_UID: u32 = 0x46AE;

/// The children of a `Segment` that end an unknown-size `Cluster`.
const SEGMENT_CHILDREN: [u32; 8] = [
    SEEK_HEAD,
    INFO,
    TRACKS,
    CLUSTER,
    CUES,
    CHAPTERS,
    TAGS,
    ATTACHMENTS,
];

/// The longest text value kept. A tag value longer than this is cut there.
const MAX_TEXT: u64 = 1 << 20;
/// The most elements one read walks, so a file of tiny elements cannot keep
/// the read busy for long.
const MAX_ELEMENTS: usize = 2_000_000;
/// The longest duration taken as one, in seconds: about 136 years.
const MAX_DURATION_SECS: f64 = u32::MAX as f64;
/// How many bytes of a file are searched for the document type of its EBML
/// header.
const MAX_HEADER: usize = 4096;
/// The most bytes of one cover image read into memory.
const MAX_COVER: u64 = 64 << 20;

/// Whether the file at `path` starts with an EBML header whose document type
/// is Matroska. Reads a few bytes only.
pub fn is_matroska(path: &Path) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let mut head = vec![0u8; MAX_HEADER];
    let mut filled = 0;
    while filled < head.len() {
        let read = file.read(&mut head[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(doc_type(&head[..filled]).is_some_and(|doc| doc == "matroska"))
}

/// The document type an EBML header at the start of `head` states.
fn doc_type(head: &[u8]) -> Option<String> {
    let (id, id_len) = read_id(head)?;
    if id != EBML {
        return None;
    }
    let (size, size_len) = read_size(&head[id_len..])?;
    let start = id_len + size_len;
    let end = start
        .checked_add(usize::try_from(size?).ok()?)?
        .min(head.len());
    let body = &head[start..end];
    let mut pos = 0;
    while pos < body.len() {
        let (id, id_len) = read_id(&body[pos..])?;
        let (size, size_len) = read_size(&body[pos + id_len..])?;
        let data = pos + id_len + size_len;
        let next = data.checked_add(usize::try_from(size?).ok()?)?;
        if id == DOC_TYPE {
            let text = body.get(data..next)?;
            return Some(
                String::from_utf8_lossy(text)
                    .trim_end_matches('\0')
                    .to_string(),
            );
        }
        pos = next;
    }
    None
}

/// An element ID at the start of `data`, with its length: 1 to 4 bytes, the
/// marker bit kept, as the specification writes IDs.
fn read_id(data: &[u8]) -> Option<(u32, usize)> {
    let first = *data.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return None;
    }
    let bytes = data.get(..len)?;
    let id = bytes.iter().fold(0u32, |id, b| (id << 8) | u32::from(*b));
    // An ID of all ones in its value bits is reserved.
    let value_bits = 7 * len as u32;
    if id & ((1u32 << value_bits) - 1) == (1u32 << value_bits) - 1 {
        return None;
    }
    Some((id, len))
}

/// An element size at the start of `data`, with its length. `None` inside the
/// result for the unknown size (all value bits set).
fn read_size(data: &[u8]) -> Option<(Option<u64>, usize)> {
    let first = *data.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let bytes = data.get(..len)?;
    let mask = if len == 8 { 0 } else { 0xFFu8 >> len };
    let mut value = u64::from(first & mask);
    for byte in &bytes[1..] {
        value = (value << 8) | u64::from(*byte);
    }
    let all_ones = (1u64 << (7 * len as u32)) - 1;
    Some(((value != all_ones).then_some(value), len))
}

/// One element header as found in the file.
#[derive(Debug, Clone, Copy)]
struct Header {
    id: u32,
    /// Where the header starts.
    start: u64,
    /// Where the data starts.
    data: u64,
    /// Where the element ends: the data start plus the size, or the end of
    /// the parent for an unknown size.
    end: u64,
    unknown_size: bool,
}

/// `bytes` as text, each invalid sequence as U+FFFD, cut where the text would
/// grow past the bytes it came from: no value takes more memory than the file
/// gives it (#1023).
fn lossy_within(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        let replacement = if chunk.invalid().is_empty() {
            ""
        } else {
            "\u{FFFD}"
        };
        for piece in [chunk.valid(), replacement] {
            let room = bytes.len() - text.len();
            if piece.len() > room {
                let mut cut = room;
                while !piece.is_char_boundary(cut) {
                    cut -= 1;
                }
                text.push_str(&piece[..cut]);
                return text;
            }
            text.push_str(piece);
        }
    }
    text
}

/// What a read of a Matroska file found.
#[derive(Debug, Clone, Default)]
pub struct Matroska {
    /// `Info` `Title`.
    pub info_title: Option<String>,
    /// The duration in seconds, from `Info`.
    pub duration_secs: Option<f64>,
    /// The first audio track.
    pub audio: Option<AudioTrack>,
    /// Every `Tag`, in file order.
    pub tags: Vec<MkTag>,
    /// Whether the file has a `Tags` element.
    pub has_tags_element: bool,
    /// Every attachment, in file order.
    pub attachments: Vec<Attachment>,
    /// The file size.
    pub file_len: u64,
    /// Whether the walk met an element it could not make sense of.
    pub damaged: bool,
}

/// The first audio `TrackEntry`.
#[derive(Debug, Clone, Default)]
pub struct AudioTrack {
    pub uid: u64,
    pub codec_id: String,
    pub sample_rate: Option<f64>,
    pub channels: Option<u64>,
}

/// One `Tag` element.
#[derive(Debug, Clone, Default)]
pub struct MkTag {
    /// `TargetTypeValue`, 50 when the file does not state one.
    pub level: u64,
    pub target_type: Option<String>,
    pub track_uids: Vec<u64>,
    /// Whether the tag is limited to an edition, chapter or attachment.
    pub other_uids: bool,
    pub simple: Vec<SimpleTag>,
}

/// One `SimpleTag`.
#[derive(Debug, Clone, Default)]
pub struct SimpleTag {
    pub name: String,
    pub language: Option<String>,
    pub string: Option<String>,
}

/// One `AttachedFile`, with where its data is.
#[derive(Debug, Clone, Default)]
pub struct Attachment {
    pub name: String,
    pub media_type: String,
    pub description: String,
    pub data_offset: u64,
    pub data_len: u64,
}

impl Attachment {
    /// Whether the attachment is a picture that the file holds. One whose
    /// `FileData` is missing or damaged is not a cover.
    pub(crate) fn is_image(&self) -> bool {
        self.data_len > 0
            && matches!(
                self.media_type.to_ascii_lowercase().as_str(),
                "image/jpeg" | "image/jpg" | "image/png"
            )
    }
}

/// The walk: a buffered file, its length, and how many elements it has read.
struct Walk {
    file: BufReader<File>,
    /// Where the next read starts, when known. A move relative to it keeps
    /// what the buffer holds, which an absolute seek drops.
    at: Option<u64>,
    /// Whether the tag values are read. Without them, a tag keeps only its
    /// stated bitrate.
    fields: bool,
    elements: usize,
    damaged: bool,
}

impl Walk {
    /// Read `buf.len()` bytes at `pos`.
    fn read_at(&mut self, pos: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let delta = self
            .at
            .and_then(|at| i64::try_from(i128::from(pos) - i128::from(at)).ok());
        let moved = match delta {
            Some(delta) => self.file.seek_relative(delta),
            None => self.file.seek(SeekFrom::Start(pos)).map(|_| ()),
        };
        self.at = None;
        moved?;
        self.file.read_exact(buf)?;
        self.at = Some(pos + buf.len() as u64);
        Ok(())
    }

    /// The element header at `pos`, inside a parent that ends at `end`.
    /// `None` at the end of the parent, or when the header does not make
    /// sense there, which marks the file damaged.
    fn header(&mut self, pos: u64, end: u64) -> Option<Header> {
        self.header_in(pos, end, false)
    }

    /// [`header`](Self::header), but an element that runs past `end` ends
    /// there instead: a `Segment` of a file that was cut short.
    fn header_in(&mut self, pos: u64, end: u64, clamp: bool) -> Option<Header> {
        if pos >= end {
            return None;
        }
        self.elements += 1;
        if self.elements > MAX_ELEMENTS {
            self.damaged = true;
            return None;
        }
        let mut buf = [0u8; 12];
        let want = usize::try_from((end - pos).min(12)).ok()?;
        if self.read_at(pos, &mut buf[..want]).is_err() {
            self.damaged = true;
            return None;
        }
        let parsed = read_id(&buf[..want]).and_then(|(id, id_len)| {
            read_size(&buf[id_len..want]).map(|(size, size_len)| (id, id_len + size_len, size))
        });
        let Some((id, header_len, size)) = parsed else {
            self.damaged = true;
            return None;
        };
        let data = pos + header_len as u64;
        let (element_end, unknown_size) = match size {
            Some(size) => match data.checked_add(size) {
                Some(element_end) if element_end <= end => (element_end, false),
                _ if clamp => {
                    self.damaged = true;
                    (end, false)
                }
                _ => {
                    self.damaged = true;
                    return None;
                }
            },
            None => (end, true),
        };
        Some(Header {
            id,
            start: pos,
            data,
            end: element_end,
            unknown_size,
        })
    }

    /// The children of the master element `parent`, one by one.
    fn children(&mut self, parent: &Header) -> Vec<Header> {
        let mut found = Vec::new();
        let mut pos = parent.data;
        while let Some(child) = self.header(pos, parent.end) {
            // Only a Segment child may have an unknown size here; inside the
            // elements this reader parses, it is damage.
            if child.unknown_size {
                self.damaged = true;
                break;
            }
            pos = child.end;
            found.push(child);
        }
        found
    }

    /// The bytes of a leaf element, up to `limit` of them.
    fn bytes(&mut self, element: &Header, limit: u64) -> Option<Vec<u8>> {
        let len = (element.end - element.data).min(limit);
        let mut data = vec![0u8; usize::try_from(len).ok()?];
        self.read_at(element.data, &mut data).ok()?;
        Some(data)
    }

    fn text(&mut self, element: &Header) -> Option<String> {
        // Valid text keeps the buffer it was read into: a long value is not
        // copied on the way (#1023).
        let mut text = match String::from_utf8(self.bytes(element, MAX_TEXT)?) {
            Ok(text) => text,
            Err(error) => lossy_within(&error.into_bytes()),
        };
        let unpadded = text.trim_end_matches('\0').len();
        text.truncate(unpadded);
        Some(text)
    }

    fn uint(&mut self, element: &Header) -> Option<u64> {
        if element.end - element.data > 8 {
            return None;
        }
        let bytes = self.bytes(element, 8)?;
        Some(bytes.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b)))
    }

    fn float(&mut self, element: &Header) -> Option<f64> {
        let bytes = self.bytes(element, 8)?;
        match bytes.len() {
            4 => Some(f64::from(f32::from_be_bytes(bytes.try_into().ok()?))),
            8 => Some(f64::from_be_bytes(bytes.try_into().ok()?)),
            0 => Some(0.0),
            _ => None,
        }
    }
}

/// Read the structure of the Matroska file at `path`.
pub fn read(path: &Path) -> std::io::Result<Matroska> {
    read_parts(path, true)
}

/// [`read`] without the tag values, for a caller that needs the properties
/// or the covers only: a long tag value is then not held in memory.
pub fn read_without_fields(path: &Path) -> std::io::Result<Matroska> {
    read_parts(path, false)
}

fn read_parts(path: &Path, fields: bool) -> std::io::Result<Matroska> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut walk = Walk {
        file: BufReader::new(file),
        at: None,
        fields,
        elements: 0,
        damaged: false,
    };
    let mut found = Matroska {
        file_len: len,
        ..Matroska::default()
    };
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not a Matroska file");
    let ebml = walk
        .header(0, len)
        .filter(|h| h.id == EBML && !h.unknown_size);
    let ebml = ebml.ok_or_else(bad)?;
    // A file cut short still reads up to where it ends.
    let segment = walk
        .header_in(ebml.end, len, true)
        .filter(|h| h.id == SEGMENT)
        .ok_or_else(bad)?;
    read_segment(&mut walk, &segment, &mut found);
    found.damaged |= walk.damaged;
    Ok(found)
}

/// Where the frames of the blocks are in the file at `path`, for [`crate::audio`].
/// What is around them is left out: a write changes the position and the checksum of
/// a cluster, and a program that copies the stream can divide the clusters another
/// way. `None` when the structure is damaged.
pub(crate) fn audio_ranges(path: &Path) -> std::io::Result<Option<Vec<Range<u64>>>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut walk = Walk {
        file: BufReader::new(file),
        at: None,
        fields: false,
        elements: 0,
        damaged: false,
    };
    let Some(ebml) = walk.header(0, len).filter(|h| !h.unknown_size) else {
        return Ok(None);
    };
    let segment = walk.header_in(ebml.end, len, true);
    let Some(segment) = segment.filter(|h| h.id == SEGMENT) else {
        return Ok(None);
    };
    let mut found = Vec::new();
    let mut pos = segment.data;
    while let Some(child) = walk.header(pos, segment.end) {
        pos = match child.unknown_size {
            true => unknown_size_end(&mut walk, &child, segment.end),
            false => child.end,
        };
        if child.id != CLUSTER {
            continue;
        }
        let mut inner = child.data;
        // Not counted against the limit of the walk, as for a write (#1024).
        while let Some(block) = {
            walk.elements = 0;
            walk.header(inner, pos)
        } {
            let block_in = match block.id {
                SIMPLE_BLOCK => Some(block),
                BLOCK_GROUP => {
                    let mut parts = walk.children(&block).into_iter();
                    parts.find(|part| part.id == BLOCK)
                }
                _ => None,
            };
            if let Some(frames) = block_in {
                // The number of the track, a time of two bytes, and the flags.
                let mut first = [0u8; 1];
                walk.read_at(frames.data, &mut first)?;
                let header = u64::from(first[0].leading_zeros()) + 1 + 3;
                found.push((frames.data + header).min(frames.end)..frames.end);
            }
            inner = block.end;
        }
    }
    Ok((!walk.damaged).then_some(found))
}

/// Walk the children of `segment`. Clusters are passed over; once the first
/// one is reached, the elements a `SeekHead` places after it are read from
/// there, and the walk goes on through the clusters only for what no
/// `SeekHead` places.
fn read_segment(walk: &mut Walk, segment: &Header, found: &mut Matroska) {
    // The byte ranges of the elements read so far. They never overlap, so no
    // byte of the file is read into more than one value (#1023): a SeekHead
    // entry that points inside an element already read, or around one, is
    // passed over.
    let mut read = ReadRanges::default();
    let mut seeks: Vec<(u32, u64)> = Vec::new();
    let mut pos = segment.data;
    let mut passed_clusters = false;
    while let Some(child) = walk.header(pos, segment.end) {
        if child.id == CLUSTER && !passed_clusters {
            passed_clusters = true;
            // A SeekHead found on the way (one placed after the clusters
            // lists more) adds to the list while it is read.
            let mut next_seek = 0;
            while let Some((id, position)) = seeks.get(next_seek).copied() {
                next_seek += 1;
                if !matches!(id, INFO | TRACKS | TAGS | ATTACHMENTS | SEEK_HEAD) {
                    continue;
                }
                let Some(at) = segment.data.checked_add(position) else {
                    continue;
                };
                if at <= child.start {
                    continue;
                }
                if let Some(element) = walk.header(at, segment.end) {
                    if element.id == id && !element.unknown_size && read.claim(&element) {
                        read_top(walk, &element, found, &mut seeks);
                    }
                }
            }
            let wanted = [INFO, TRACKS, TAGS, ATTACHMENTS];
            let all_placed = wanted
                .iter()
                .all(|id| seeks.iter().any(|(seek, _)| seek == id) || seen_kind(found, *id));
            if all_placed {
                break;
            }
        }
        let next = if child.unknown_size {
            unknown_size_end(walk, &child, segment.end)
        } else {
            child.end
        };
        let parsed = matches!(child.id, SEEK_HEAD | INFO | TRACKS | TAGS | ATTACHMENTS);
        if parsed && !child.unknown_size && read.claim(&child) {
            read_top(walk, &child, found, &mut seeks);
        }
        if next <= pos {
            break;
        }
        pos = next;
    }
}

/// The byte ranges a walk has read, none overlapping another.
#[derive(Default)]
struct ReadRanges(BTreeMap<u64, u64>);

impl ReadRanges {
    /// Take the range of `element` if it overlaps none taken before. Returns
    /// whether it was taken.
    fn claim(&mut self, element: &Header) -> bool {
        let (start, end) = (element.start, element.end);
        // The ranges are disjoint, so only the last one that starts before
        // `end` can reach into this one.
        let overlaps = self
            .0
            .range(..end)
            .next_back()
            .is_some_and(|(_, before_end)| *before_end > start);
        if !overlaps {
            self.0.insert(start, end);
        }
        !overlaps
    }
}

/// Whether the walk has already read an element of kind `id`.
fn seen_kind(found: &Matroska, id: u32) -> bool {
    match id {
        INFO => found.duration_secs.is_some() || found.info_title.is_some(),
        TRACKS => found.audio.is_some(),
        TAGS => found.has_tags_element,
        ATTACHMENTS => !found.attachments.is_empty(),
        _ => false,
    }
}

/// Where an unknown-size `Cluster` ends: at the first child that is a child
/// of a `Segment` instead.
fn unknown_size_end(walk: &mut Walk, element: &Header, end: u64) -> u64 {
    let mut pos = element.data;
    while let Some(child) = walk.header(pos, end) {
        if SEGMENT_CHILDREN.contains(&child.id) || child.unknown_size {
            return child.start;
        }
        pos = child.end;
    }
    end
}

fn read_seek_head(walk: &mut Walk, element: &Header) -> Vec<(u32, u64)> {
    let mut seeks = Vec::new();
    for seek in walk.children(element) {
        if seek.id != SEEK {
            continue;
        }
        let mut id = None;
        let mut position = None;
        for field in walk.children(&seek) {
            match field.id {
                SEEK_ID => {
                    id = walk
                        .bytes(&field, 4)
                        .map(|b| b.iter().fold(0u32, |n, x| (n << 8) | u32::from(*x)))
                }
                SEEK_POSITION => position = walk.uint(&field),
                _ => {}
            }
        }
        if let (Some(id), Some(position)) = (id, position) {
            seeks.push((id, position));
        }
    }
    seeks
}

fn read_top(walk: &mut Walk, element: &Header, found: &mut Matroska, seeks: &mut Vec<(u32, u64)>) {
    match element.id {
        INFO => read_info(walk, element, found),
        TRACKS => read_tracks(walk, element, found),
        TAGS => {
            found.has_tags_element = true;
            for tag in walk.children(element) {
                if tag.id == TAG {
                    let tag = read_tag(walk, &tag);
                    found.tags.push(tag);
                }
            }
        }
        ATTACHMENTS => {
            for file in walk.children(element) {
                if file.id == ATTACHED_FILE {
                    let attachment = read_attachment(walk, &file);
                    found.attachments.push(attachment);
                }
            }
        }
        SEEK_HEAD => seeks.extend(read_seek_head(walk, element)),
        _ => {}
    }
}

fn read_info(walk: &mut Walk, element: &Header, found: &mut Matroska) {
    let mut scale = 1_000_000u64;
    let mut duration = None;
    for field in walk.children(element) {
        match field.id {
            TIMESTAMP_SCALE => scale = walk.uint(&field).filter(|s| *s > 0).unwrap_or(scale),
            DURATION => duration = walk.float(&field),
            TITLE => found.info_title = walk.text(&field).filter(|t| !t.is_empty()),
            _ => {}
        }
    }
    // A duration past what any recording lasts is damage, not a length.
    let secs = duration.map(|d| d * scale as f64 / 1e9);
    found.duration_secs = secs.filter(|s| s.is_finite() && *s >= 0.0 && *s <= MAX_DURATION_SECS);
}

fn read_tracks(walk: &mut Walk, element: &Header, found: &mut Matroska) {
    for entry in walk.children(element) {
        if entry.id != TRACK_ENTRY || found.audio.is_some() {
            continue;
        }
        let mut track = AudioTrack::default();
        let mut kind = None;
        for field in walk.children(&entry) {
            match field.id {
                TRACK_UID => track.uid = walk.uint(&field).unwrap_or(0),
                TRACK_TYPE => kind = walk.uint(&field),
                CODEC_ID => track.codec_id = walk.text(&field).unwrap_or_default(),
                AUDIO => {
                    let mut output = None;
                    for audio in walk.children(&field) {
                        match audio.id {
                            SAMPLING_FREQUENCY => track.sample_rate = walk.float(&audio),
                            OUTPUT_SAMPLING_FREQUENCY => output = walk.float(&audio),
                            CHANNELS => track.channels = walk.uint(&audio),
                            _ => {}
                        }
                    }
                    if output.is_some_and(|rate| rate > 0.0) {
                        track.sample_rate = output;
                    }
                    if track.sample_rate.is_none() {
                        track.sample_rate = Some(8000.0);
                    }
                    if track.channels.is_none() {
                        track.channels = Some(1);
                    }
                }
                _ => {}
            }
        }
        if kind == Some(2) {
            found.audio = Some(track);
        }
    }
}

fn read_tag(walk: &mut Walk, element: &Header) -> MkTag {
    let mut tag = MkTag {
        level: 50,
        ..MkTag::default()
    };
    for child in walk.children(element) {
        match child.id {
            TARGETS => {
                for target in walk.children(&child) {
                    match target.id {
                        TARGET_TYPE_VALUE => tag.level = walk.uint(&target).unwrap_or(50),
                        TARGET_TYPE => tag.target_type = walk.text(&target),
                        TAG_TRACK_UID => {
                            if let Some(uid) = walk.uint(&target).filter(|uid| *uid != 0) {
                                tag.track_uids.push(uid);
                            }
                        }
                        TAG_EDITION_UID | TAG_CHAPTER_UID | TAG_ATTACHMENT_UID => {
                            tag.other_uids |= walk.uint(&target).is_some_and(|uid| uid != 0);
                        }
                        _ => {}
                    }
                }
            }
            SIMPLE_TAG => {
                let simple = read_simple_tag(walk, &child);
                tag.simple.push(simple);
            }
            _ => {}
        }
    }
    tag
}

/// One `SimpleTag`. A nested `SimpleTag` gives no value and is not read.
fn read_simple_tag(walk: &mut Walk, element: &Header) -> SimpleTag {
    let mut simple = SimpleTag::default();
    let mut bcp47 = None;
    let mut string = None;
    for field in walk.children(element) {
        match field.id {
            TAG_NAME => simple.name = walk.text(&field).unwrap_or_default(),
            TAG_LANGUAGE => simple.language = walk.text(&field),
            TAG_LANGUAGE_BCP47 => bcp47 = walk.text(&field),
            TAG_STRING => string = Some(field),
            _ => {}
        }
    }
    if bcp47.is_some() {
        simple.language = bcp47;
    }
    // Without the fields, only the stated bitrate is kept.
    if walk.fields || simple.name.eq_ignore_ascii_case("BPS") {
        simple.string = string.and_then(|field| walk.text(&field));
    }
    simple
}

fn read_attachment(walk: &mut Walk, element: &Header) -> Attachment {
    let mut attachment = Attachment::default();
    for field in walk.children(element) {
        match field.id {
            FILE_NAME => attachment.name = walk.text(&field).unwrap_or_default(),
            FILE_MEDIA_TYPE => attachment.media_type = walk.text(&field).unwrap_or_default(),
            FILE_DESCRIPTION => attachment.description = walk.text(&field).unwrap_or_default(),
            FILE_DATA => {
                attachment.data_offset = field.data;
                attachment.data_len = field.end - field.data;
            }
            _ => {}
        }
    }
    attachment
}

/// [`Matroska::level_of`] for a tag of a file whose first audio track has the
/// UID `audio`.
fn level_for(tag: &MkTag, audio: Option<u64>) -> Option<u64> {
    if tag.other_uids {
        return None;
    }
    if tag.track_uids.is_empty() {
        return Some(if tag.is_track_level() { 30 } else { tag.level });
    }
    let audio = audio?;
    tag.track_uids.iter().all(|uid| *uid == audio).then_some(30)
}

impl MkTag {
    /// The names of the statistics a muxer wrote into this tag: those its
    /// `_STATISTICS_TAGS` lists, and the `_STATISTICS_` ones. They describe
    /// the stream, not the recording, and are not fields.
    fn statistics_names(&self) -> Vec<String> {
        let Some(listed) = self.simple.iter().find_map(|simple| {
            simple
                .name
                .eq_ignore_ascii_case("_STATISTICS_TAGS")
                .then_some(simple.string.as_deref())
                .flatten()
        }) else {
            return Vec::new();
        };
        let mut names: Vec<String> = listed.split_whitespace().map(str::to_string).collect();
        names.extend(
            self.simple
                .iter()
                .filter(|simple| simple.name.to_ascii_uppercase().starts_with("_STATISTICS_"))
                .map(|simple| simple.name.clone()),
        );
        names
    }

    /// Whether the tag is a track-level one, by its value or its type name.
    fn is_track_level(&self) -> bool {
        self.level == 30
            || self
                .target_type
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case("TRACK") || t.eq_ignore_ascii_case("SONG"))
    }
}

/// Every tag name the reader takes as a field rather than a custom one, in
/// either layout (#1023). The common layout reads all of them.
const FIELD_NAMES: &[&str] = &[
    "TITLE",
    "ARTIST",
    "ALBUM",
    "ALBUM_ARTIST",
    "PART_NUMBER",
    "TOTAL_PARTS",
    "DISC",
    "DATE",
    "DATE_RELEASED",
    "GENRE",
    "COMMENT",
    "COMPOSER",
    "BPM",
    "ISRC",
    "URL",
    "PUBLISHER",
    "LABEL",
    "INITIAL_KEY",
    "CATALOG_NUMBER",
    "ORIGINAL_MEDIA_TYPE",
];

/// The tag names the reader takes as fields in the standard layout.
const STANDARD_FIELD_NAMES: &[&str] = &[
    "TITLE",
    "ARTIST",
    "PART_NUMBER",
    "TOTAL_PARTS",
    "DATE_RELEASED",
    "GENRE",
    "COMMENT",
    "COMPOSER",
    "BPM",
    "ISRC",
    "URL",
    "LABEL",
    "PUBLISHER",
    "INITIAL_KEY",
    "CATALOG_NUMBER",
    "ORIGINAL_MEDIA_TYPE",
];

/// Whether a custom field named `name` reads back as itself from `file`
/// (#1024): not as one of the fields of its layout, and not as statistics.
pub(crate) fn is_custom_name_in(file: &Matroska, name: &str) -> bool {
    let fields = if file.standard_layout() {
        STANDARD_FIELD_NAMES
    } else {
        FIELD_NAMES
    };
    !fields.iter().any(|n| n.eq_ignore_ascii_case(name))
        && !name.to_ascii_uppercase().starts_with("_STATISTICS")
        && !file
            .tags
            .iter()
            .flat_map(MkTag::statistics_names)
            .any(|n| n.eq_ignore_ascii_case(name))
}

impl Matroska {
    /// Whether the file shows a Matroska tag block: a `Tags` element or an
    /// `Info` `Title`.
    pub fn has_tag_block(&self) -> bool {
        self.has_tags_element || self.info_title.is_some()
    }

    /// The bitrate in kbps: the one the file states for its audio track (the
    /// `BPS` statistics tag a common muxer writes), else the file size over
    /// the duration.
    pub fn bitrate_kbps(&self) -> Option<u32> {
        if let Some(bps) = self.stated_bitrate() {
            return u32::try_from(bps.saturating_add(500) / 1000).ok();
        }
        let secs = self.duration_secs.filter(|s| *s > 0.0)?;
        let kbps = self.file_len as f64 * 8.0 / secs / 1000.0;
        (kbps.is_finite() && kbps < f64::from(u32::MAX)).then(|| kbps.round() as u32)
    }

    /// The `BPS` value of a tag limited to the audio track.
    fn stated_bitrate(&self) -> Option<u64> {
        let audio = self.audio.as_ref()?.uid;
        self.tags
            .iter()
            .filter(|tag| {
                !tag.track_uids.is_empty() && tag.track_uids.iter().all(|uid| *uid == audio)
            })
            .flat_map(|tag| &tag.simple)
            .filter(|simple| simple.name.eq_ignore_ascii_case("BPS"))
            .find_map(|simple| simple.string.as_deref()?.trim().parse::<u64>().ok())
            .filter(|bps| *bps > 0)
    }

    /// The level a tag counts at for the field values, or `None` for a tag
    /// that gives no values: one limited to an edition, chapter or
    /// attachment, or to a track other than the first audio track. A tag
    /// limited to that track counts as a track-level one.
    fn level_of(&self, tag: &MkTag) -> Option<u64> {
        level_for(tag, self.audio.as_ref().map(|a| a.uid))
    }

    /// Whether the file uses the standard layout: a track-level tag that is
    /// not limited to any UID.
    pub fn standard_layout(&self) -> bool {
        self.tags
            .iter()
            .any(|tag| !tag.other_uids && tag.track_uids.is_empty() && tag.is_track_level())
    }

    /// Every value of `name` at `level`, in file order. Values with a
    /// language of their own give way to those without one, when both exist.
    fn values(&self, level: u64, name: &str) -> Vec<&str> {
        let mut plain = Vec::new();
        let mut localised = Vec::new();
        for tag in &self.tags {
            if self.level_of(tag) != Some(level) {
                continue;
            }
            for simple in &tag.simple {
                if !simple.name.eq_ignore_ascii_case(name) {
                    continue;
                }
                let Some(value) = &simple.string else {
                    continue;
                };
                let undetermined = simple
                    .language
                    .as_deref()
                    .is_none_or(|l| l.is_empty() || l.eq_ignore_ascii_case("und"));
                if undetermined {
                    plain.push(value.as_str());
                } else {
                    localised.push(value.as_str());
                }
            }
        }
        if plain.is_empty() {
            localised
        } else {
            plain
        }
    }

    /// The values of the first of `names` at the first of `levels` that has
    /// any.
    fn first(&self, levels: &[u64], names: &[&str]) -> Vec<&str> {
        for level in levels {
            for name in names {
                let values = self.values(*level, name);
                if !values.is_empty() {
                    return values;
                }
            }
        }
        Vec::new()
    }

    fn has_level(&self, level: u64) -> bool {
        self.tags
            .iter()
            .any(|tag| self.level_of(tag) == Some(level))
    }

    /// The field values, in the order the app should take them in. Several
    /// values of one field come one by one.
    pub fn fields(&self) -> Vec<(TagField, String)> {
        // The values are copied out of the file's tags only here, once.
        let own =
            |values: Vec<&str>| -> Vec<String> { values.into_iter().map(str::to_string).collect() };
        let mut fields = Vec::new();
        let mut push = |field: TagField, values: Vec<String>| {
            for value in values {
                fields.push((field.clone(), value));
            }
        };
        let before = |value: &str| value.split('/').next().unwrap_or("").trim().to_string();
        let after = |value: &str| {
            value
                .split_once('/')
                .map(|(_, total)| total.trim().to_string())
        };
        let non_empty = |values: Vec<String>| -> Vec<String> {
            values.into_iter().filter(|v| !v.is_empty()).collect()
        };
        let known: &[&str];
        let custom_level: u64;
        if self.standard_layout() {
            known = STANDARD_FIELD_NAMES;
            custom_level = 30;
            let has_40 = self.has_level(40);
            push(TagField::Title, own(self.first(&[30], &["TITLE"])));
            push(TagField::Artist, own(self.first(&[30, 50], &["ARTIST"])));
            push(TagField::Album, own(self.first(&[50], &["TITLE"])));
            push(TagField::AlbumArtist, own(self.first(&[50], &["ARTIST"])));
            push(
                TagField::TrackNumber,
                own(self.first(&[30], &["PART_NUMBER"])),
            );
            let total_level = if has_40 { 40 } else { 50 };
            push(
                TagField::TrackTotal,
                own(self.first(&[total_level], &["TOTAL_PARTS"])),
            );
            push(
                TagField::DiscNumber,
                own(self.first(&[40], &["PART_NUMBER"])),
            );
            if has_40 {
                push(
                    TagField::DiscTotal,
                    own(self.first(&[50], &["TOTAL_PARTS"])),
                );
            }
            push(
                TagField::Year,
                own(self.first(&[50, 30], &["DATE_RELEASED"])),
            );
            push(TagField::Genre, own(self.first(&[30, 50], &["GENRE"])));
            push(TagField::Comment, own(self.first(&[30, 50], &["COMMENT"])));
            push(
                TagField::Composer,
                own(self.first(&[30, 50], &["COMPOSER"])),
            );
            push(TagField::Bpm, own(self.first(&[30, 50], &["BPM"])));
            push(TagField::Isrc, own(self.first(&[30, 50], &["ISRC"])));
            push(TagField::Url, own(self.first(&[30, 50], &["URL"])));
            push(
                TagField::Publisher,
                own(self.first(&[50, 30], &["LABEL", "PUBLISHER"])),
            );
            push(
                TagField::InitialKey,
                own(self.first(&[30, 50], &["INITIAL_KEY"])),
            );
            push(
                TagField::CatalogNumber,
                own(self.first(&[50, 30], &["CATALOG_NUMBER"])),
            );
            push(
                TagField::MediaType,
                own(self.first(&[50, 30], &["ORIGINAL_MEDIA_TYPE"])),
            );
        } else {
            known = FIELD_NAMES;
            custom_level = 50;
            // The tags with no target first, then those of the audio track.
            let levels = [50, 30];
            let mut title = own(self.first(&levels, &["TITLE"]));
            if title.is_empty() {
                title.extend(self.info_title.clone());
            }
            push(TagField::Title, title);
            push(TagField::Artist, own(self.first(&levels, &["ARTIST"])));
            push(TagField::Album, own(self.first(&levels, &["ALBUM"])));
            push(
                TagField::AlbumArtist,
                own(self.first(&levels, &["ALBUM_ARTIST"])),
            );
            let part = own(self.first(&levels, &["PART_NUMBER"]));
            push(
                TagField::TrackNumber,
                non_empty(part.iter().map(|v| before(v)).take(1).collect()),
            );
            let mut total: Vec<String> = part.iter().filter_map(|v| after(v)).take(1).collect();
            if total.is_empty() {
                total = own(self.first(&levels, &["TOTAL_PARTS"]));
            }
            push(TagField::TrackTotal, non_empty(total));
            let disc = own(self.first(&levels, &["DISC"]));
            push(
                TagField::DiscNumber,
                non_empty(disc.iter().map(|v| before(v)).take(1).collect()),
            );
            push(
                TagField::DiscTotal,
                non_empty(disc.iter().filter_map(|v| after(v)).take(1).collect()),
            );
            push(
                TagField::Year,
                own(self.first(&levels, &["DATE", "DATE_RELEASED"])),
            );
            push(TagField::Genre, own(self.first(&levels, &["GENRE"])));
            push(TagField::Comment, own(self.first(&levels, &["COMMENT"])));
            push(TagField::Composer, own(self.first(&levels, &["COMPOSER"])));
            push(TagField::Bpm, own(self.first(&levels, &["BPM"])));
            push(TagField::Isrc, own(self.first(&levels, &["ISRC"])));
            push(TagField::Url, own(self.first(&levels, &["URL"])));
            push(
                TagField::Publisher,
                own(self.first(&levels, &["PUBLISHER", "LABEL"])),
            );
            push(
                TagField::InitialKey,
                own(self.first(&levels, &["INITIAL_KEY"])),
            );
            push(
                TagField::CatalogNumber,
                own(self.first(&levels, &["CATALOG_NUMBER"])),
            );
            push(
                TagField::MediaType,
                own(self.first(&levels, &["ORIGINAL_MEDIA_TYPE"])),
            );
        }
        // Every other name at the level of the title is a custom field.
        let mut names: Vec<String> = Vec::new();
        for tag in &self.tags {
            if self.level_of(tag) != Some(custom_level) {
                continue;
            }
            let statistics = tag.statistics_names();
            for simple in &tag.simple {
                let name = &simple.name;
                if name.is_empty()
                    || simple.string.is_none()
                    || known.iter().any(|k| k.eq_ignore_ascii_case(name))
                    || names.iter().any(|n| n.eq_ignore_ascii_case(name))
                    || statistics.iter().any(|n| n.eq_ignore_ascii_case(name))
                {
                    continue;
                }
                names.push(name.clone());
            }
        }
        // A name stated several times joins the way it does in the other
        // formats (#609).
        for name in names {
            let values = self.values(custom_level, &name);
            if !values.is_empty() {
                // The lyrics under their portable name in any case, as in
                // the other formats (#1034).
                let name = if name.eq_ignore_ascii_case(crate::model::LYRICS) {
                    crate::model::LYRICS.to_string()
                } else {
                    name
                };
                push(
                    TagField::Custom(name),
                    vec![values.join(multi_value_separator().as_str())],
                );
            }
        }
        fields
    }

    /// The image attachments, as covers, with the types [`cover_kinds`]
    /// gives them.
    pub fn covers(&self, path: &Path) -> std::io::Result<Vec<CoverArt>> {
        let images: Vec<&Attachment> = self.attachments.iter().filter(|a| a.is_image()).collect();
        if images.is_empty() {
            return Ok(Vec::new());
        }
        let names: Vec<&str> = images.iter().map(|a| a.name.as_str()).collect();
        let kinds = cover_kinds(&names);
        let mut file = File::open(path)?;
        let mut covers = Vec::new();
        for (index, attachment) in images.iter().enumerate() {
            if attachment.data_len > MAX_COVER
                || attachment.data_offset.saturating_add(attachment.data_len) > self.file_len
            {
                continue;
            }
            let mut data = vec![0u8; usize::try_from(attachment.data_len).unwrap_or(0)];
            file.seek(SeekFrom::Start(attachment.data_offset))?;
            file.read_exact(&mut data)?;
            let kind = kinds[index];
            covers.push(CoverArt {
                mime: match attachment.media_type.to_ascii_lowercase().as_str() {
                    "image/jpg" => "image/jpeg".to_string(),
                    other => other.to_string(),
                },
                data,
                kind,
                description: attachment.description.clone(),
            });
        }
        Ok(covers)
    }

    /// Whether the file has an image attachment.
    pub fn has_cover(&self) -> bool {
        self.attachments.iter().any(Attachment::is_image)
    }
}

/// The picture types of the images of a file, from their names in file
/// order (#1023, #1025). The front cover is the image whose name starts with
/// `cover`, else the first image whose name says no type; a file whose
/// images all say a type has none. The others are what their names say.
pub(crate) fn cover_kinds(names: &[&str]) -> Vec<CoverKind> {
    let front = names
        .iter()
        .position(|name| name.to_ascii_lowercase().starts_with("cover"))
        .or_else(|| names.iter().position(|name| named_kind(name).is_none()));
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            if Some(index) == front {
                CoverKind::Front
            } else {
                named_kind(name).unwrap_or(CoverKind::Other)
            }
        })
        .collect()
}

/// The picture type an attachment name says, if it says one.
fn named_kind(name: &str) -> Option<CoverKind> {
    let name = name.to_ascii_lowercase();
    let starts = |prefix: &str| name.starts_with(prefix);
    Some(if starts("back") {
        CoverKind::Back
    } else if starts("disc") || starts("cd") || starts("media") {
        CoverKind::Media
    } else if starts("leaflet") || starts("booklet") {
        CoverKind::Leaflet
    } else if starts("artist") {
        CoverKind::Artist
    } else if starts("logo") {
        CoverKind::Logo
    } else if starts("icon") {
        CoverKind::Icon
    } else if starts("other") {
        CoverKind::Other
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_text_never_grows_past_its_bytes() {
        assert_eq!(lossy_within(b"ab\xFFcd"), "ab\u{FFFD}");
        assert_eq!(lossy_within(&[0xFF; 9]).len(), 9);
        assert_eq!(lossy_within(&[0xFF; 2]), "");
        assert_eq!(lossy_within(&[0xD0, 0xB0, 0xFF]), "\u{430}");
    }

    #[test]
    fn ids_and_sizes_read_as_the_specification_writes_them() {
        assert_eq!(read_id(&[0x1A, 0x45, 0xDF, 0xA3]), Some((EBML, 4)));
        assert_eq!(read_id(&[0xAE]), Some((TRACK_ENTRY, 1)));
        assert_eq!(read_id(&[0xFF]), None);
        assert_eq!(read_id(&[0x00, 0x01]), None);
        assert_eq!(read_size(&[0x81]), Some((Some(1), 1)));
        assert_eq!(read_size(&[0x40, 0x02]), Some((Some(2), 2)));
        assert_eq!(read_size(&[0xFF]), Some((None, 1)));
        assert_eq!(
            read_size(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
            Some((None, 8))
        );
        assert_eq!(read_size(&[0x00]), None);
    }
}
