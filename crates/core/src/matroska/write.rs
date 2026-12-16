//! Writing the tags (#1024) and covers (#1025) of Matroska audio files.
//!
//! A write changes only the `Tags` element, the `Title` of `Info`, or the
//! `Attachments` element, and the `SeekHead` entries and `Segment` size that
//! have to follow them. Every other byte stays where it is: the audio and the
//! cues are never moved, so no position in the file goes stale. A cover write
//! keeps the bytes of each attachment that is not a cover.
//!
//! The new elements go where the old ones were, padded with `Void` when they
//! are smaller. A `Tags` element that has outgrown its place moves into free
//! `Void` space, or to the end of the segment, and its old place becomes a
//! `Void`. The file is changed through a handle on the file itself, as every
//! other format's write does it (#620): it keeps its mode, owner and links.
//!
//! Everything is decided before the first byte is written. A file whose
//! structure is not fully understood is not written at all. After the write
//! the structure is read again; if it does not hold, the changed bytes are put
//! back.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::{
    cover_kinds, level_for, read, unknown_size_end, Header, Matroska, MkTag, SimpleTag, Walk,
    ATTACHED_FILE, ATTACHMENTS, CHAPTERS, CLUSTER, CUES, EBML, FILE_DATA, FILE_DESCRIPTION,
    FILE_MEDIA_TYPE, FILE_NAME, FILE_UID, INFO, MAX_COVER, SEEK, SEEK_HEAD, SEEK_ID, SEEK_POSITION,
    SEGMENT, SIMPLE_TAG, TAG, TAGS, TAG_ATTACHMENT_UID, TAG_CHAPTER_UID, TAG_EDITION_UID,
    TAG_LANGUAGE, TAG_LANGUAGE_BCP47, TAG_NAME, TAG_STRING, TAG_TRACK_UID, TARGETS, TARGET_TYPE,
    TARGET_TYPE_VALUE, TITLE, TRACKS,
};
use crate::model::{
    matroska_tag_map, split_multi_value, CoverArt, CoverKind, TagField, TagIoError, TagMap,
};

const VOID: u32 = 0xEC;
const MUXING_APP: u32 = 0x4D80;
const CRC32: u32 = 0xBF;

/// The largest `Tags` or `Info` element a write holds in memory.
const MAX_ELEMENT: u64 = 64 << 20;

/// The error of a file this writer does not change.
fn refuse(path: &Path, why: &str) -> TagIoError {
    TagIoError::UnsupportedFormat(format!(
        "{} cannot be written: {why}. The file is not changed",
        path.display()
    ))
}

// ---------------------------------------------------------------------------
// EBML encoding
// ---------------------------------------------------------------------------

/// The bytes of an element ID, as the specification writes it.
fn id_bytes(id: u32) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count().min(3);
    bytes[skip..].to_vec()
}

/// The shortest length of a size field for `value`.
fn size_len(value: u64) -> usize {
    (1..=8)
        .find(|len| value < (1u64 << (7 * len)) - 1)
        .unwrap_or(8)
}

/// A size field for `value` in exactly `len` bytes, if it fits.
fn size_bytes(value: u64, len: usize) -> Option<Vec<u8>> {
    if !(1..=8).contains(&len) || value >= (1u64 << (7 * len)) - 1 {
        return None;
    }
    let marked = value | (1u64 << (7 * len));
    Some(marked.to_be_bytes()[8 - len..].to_vec())
}

/// An element with the shortest size field.
fn element(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = id_bytes(id);
    out.extend(
        size_bytes(payload.len() as u64, size_len(payload.len() as u64)).unwrap_or_default(),
    );
    out.extend_from_slice(payload);
    out
}

/// A `Void` element of exactly `len` bytes, for `len` of 2 or more.
fn void(len: u64) -> Option<Vec<u8>> {
    if len < 2 {
        return None;
    }
    for size_field in 1..=8usize {
        let payload = len.checked_sub(1 + size_field as u64)?;
        if let Some(size) = size_bytes(payload, size_field) {
            let mut out = vec![0xEC];
            out.extend(size);
            out.resize(usize::try_from(len).ok()?, 0);
            return Some(out);
        }
    }
    None
}

/// A `Void` node that the serializer writes as exactly `len` bytes, if one
/// can be: with the shortest size field, some lengths cannot be made.
fn void_leaf(len: u64) -> Option<Node> {
    (1..=8u64).find_map(|size_field| {
        let data = len.checked_sub(1 + size_field)?;
        if size_len(data) as u64 != size_field {
            return None;
        }
        Some(Node::leaf(VOID, vec![0u8; usize::try_from(data).ok()?]))
    })
}

/// The element `id` with `payload`, followed by a `Void` so that the two
/// take exactly `room` bytes. `None` when it does not fit.
fn fit(id: u32, payload: &[u8], room: u64) -> Option<Vec<u8>> {
    let id_len = id_bytes(id).len() as u64;
    for size_field in size_len(payload.len() as u64)..=8 {
        let total = id_len + size_field as u64 + payload.len() as u64;
        if total > room {
            return None;
        }
        let rest = room - total;
        if rest == 1 {
            continue;
        }
        let mut out = id_bytes(id);
        out.extend(size_bytes(payload.len() as u64, size_field)?);
        out.extend_from_slice(payload);
        if rest > 0 {
            out.extend(void(rest)?);
        }
        return Some(out);
    }
    None
}

/// CRC-32 as EBML uses it (ISO HDLC, the one of zlib).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

// ---------------------------------------------------------------------------
// An element tree in memory
// ---------------------------------------------------------------------------

/// One element of a `Tags`, `Info` or `SeekHead` element held in memory.
/// Only the masters this writer changes are opened; every other element is
/// kept as its bytes.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Leaf {
        id: u32,
        data: Vec<u8>,
    },
    Master {
        id: u32,
        children: Vec<Node>,
    },
    /// A whole element kept as the file holds it, header and all.
    Raw {
        id: u32,
        bytes: Vec<u8>,
    },
}

impl Node {
    fn id(&self) -> u32 {
        match self {
            Node::Leaf { id, .. } | Node::Master { id, .. } | Node::Raw { id, .. } => *id,
        }
    }

    fn leaf(id: u32, data: impl Into<Vec<u8>>) -> Node {
        Node::Leaf {
            id,
            data: data.into(),
        }
    }

    /// The bytes of the element, with the CRC-32 of a master that has one
    /// made right for what the master now holds.
    fn encode(&self) -> Vec<u8> {
        match self {
            Node::Leaf { id, data } => element(*id, data),
            Node::Master { id, .. } => element(*id, &self.payload()),
            Node::Raw { bytes, .. } => bytes.clone(),
        }
    }

    fn payload(&self) -> Vec<u8> {
        match self {
            Node::Leaf { data, .. } => data.clone(),
            Node::Raw { bytes, .. } => {
                payload_of(bytes).map_or_else(Vec::new, |(_, data)| data.to_vec())
            }
            Node::Master { children, .. } => {
                let has_crc = children.first().is_some_and(|c| c.id() == CRC32);
                let rest: Vec<u8> = children
                    .iter()
                    .skip(usize::from(has_crc))
                    .flat_map(Node::encode)
                    .collect();
                let mut payload = Vec::with_capacity(rest.len() + 6);
                if has_crc {
                    payload.extend(element(CRC32, &crc32(&rest).to_le_bytes()));
                }
                payload.extend(rest);
                payload
            }
        }
    }

    fn children(&self) -> &[Node] {
        match self {
            Node::Master { children, .. } => children,
            Node::Leaf { .. } | Node::Raw { .. } => &[],
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<Node>> {
        match self {
            Node::Master { children, .. } => Some(children),
            Node::Leaf { .. } | Node::Raw { .. } => None,
        }
    }

    fn leaf_data(&self, id: u32) -> Option<&[u8]> {
        self.children().iter().find_map(|child| match child {
            Node::Leaf { id: leaf, data } if *leaf == id => Some(data.as_slice()),
            _ => None,
        })
    }
}

/// The elements `data` holds, one after another, each with its payload.
/// Every element must fit exactly; an unknown size or a bad ID is an error.
fn split(data: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let (id, id_len) = super::read_id(&data[pos..])?;
        let (size, size_len) = super::read_size(&data[pos + id_len..])?;
        let start = pos + id_len + size_len;
        let end = start.checked_add(usize::try_from(size?).ok()?)?;
        out.push((id, data.get(start..end)?));
        pos = end;
    }
    Some(out)
}

/// The whole elements `data` holds, header and all, one after another.
fn split_raw(data: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for (id, payload) in split(data)? {
        let end = payload.as_ptr() as usize - data.as_ptr() as usize + payload.len();
        out.push((id, data.get(pos..end)?));
        pos = end;
    }
    Some(out)
}

/// Parse the payload of a master into nodes, opening the masters `open`
/// says to open, at any depth below.
fn parse(id: u32, payload: &[u8], open: &dyn Fn(u32, u32) -> bool) -> Option<Node> {
    let mut children = Vec::new();
    for (child, data) in split(payload)? {
        if open(id, child) {
            children.push(parse(child, data, open)?);
        } else {
            children.push(Node::leaf(child, data));
        }
    }
    Some(Node::Master { id, children })
}

fn uint(data: &[u8]) -> Option<u64> {
    (data.len() <= 8).then(|| data.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b)))
}

fn uint_bytes(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count().min(7);
    bytes[skip..].to_vec()
}

/// Text as the reader decodes it.
fn text(data: &[u8]) -> String {
    let text = match std::str::from_utf8(data) {
        Ok(text) => text.to_string(),
        Err(_) => super::lossy_within(data),
    };
    text.trim_end_matches('\0').to_string()
}

// ---------------------------------------------------------------------------
// The structure of the file
// ---------------------------------------------------------------------------

/// The parts of a file a write needs, found by a walk that understood all of
/// it.
struct Layout {
    file_len: u64,
    segment: Header,
    /// Where the size field of the `Segment` is, and how long it is.
    segment_size_at: u64,
    segment_size_len: usize,
    /// Every child of the `Segment`, in file order.
    children: Vec<Header>,
}

impl Layout {
    fn find(&self, id: u32) -> Vec<&Header> {
        self.children.iter().filter(|h| h.id == id).collect()
    }

    /// The end of the run of `Void` elements that starts at `from`.
    fn voids_from(&self, from: u64) -> u64 {
        let mut end = from;
        for child in &self.children {
            if child.start == end && child.id == VOID {
                end = child.end;
            }
        }
        end
    }
}

/// Walk the whole file. `Err` for anything a write could not keep right:
/// damage, an element of unknown size other than a `Cluster`, a `Tags`
/// element inside a cluster, more than one `Tags` element, a second
/// `Segment` or other data after the segment.
fn layout(path: &Path) -> Result<Layout, TagIoError> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut walk = Walk {
        file: BufReader::new(file),
        at: None,
        fields: false,
        elements: 0,
        damaged: false,
    };
    let not_understood = |why: &str| refuse(path, why);
    let ebml = walk
        .header(0, len)
        .filter(|h| h.id == EBML && !h.unknown_size)
        .ok_or_else(|| not_understood("it has no EBML header"))?;
    let segment = walk
        .header(ebml.end, len)
        .filter(|h| h.id == SEGMENT)
        .ok_or_else(|| not_understood("its segment is damaged"))?;
    let mut children = Vec::new();
    let mut pos = segment.data;
    while let Some(child) = walk.header(pos, segment.end) {
        let end = if child.unknown_size {
            if child.id != CLUSTER {
                return Err(not_understood("an element has no stated size"));
            }
            unknown_size_end(&mut walk, &child, segment.end)
        } else {
            child.end
        };
        if child.id == CLUSTER {
            // A cluster holds blocks only. Tags inside one are left out
            // by players, and a write could not keep them right. Blocks are
            // not counted against the walk's limit: a long file has more of
            // them than one walk may read, and each one moves the walk on
            // through the file (#1024).
            let mut inner = child.data;
            while let Some(block) = {
                walk.elements = 0;
                walk.header(inner, end)
            } {
                if super::SEGMENT_CHILDREN.contains(&block.id) || block.unknown_size {
                    return Err(not_understood("a cluster holds tags or other elements"));
                }
                inner = block.end;
            }
            if inner != end {
                return Err(not_understood("a cluster is damaged"));
            }
        }
        if child.id == CRC32 && pos == segment.data {
            return Err(not_understood("its segment has a checksum"));
        }
        children.push(Header { end, ..child });
        if end <= pos {
            return Err(not_understood("an element is damaged"));
        }
        pos = end;
    }
    if pos != segment.end || walk.damaged {
        return Err(not_understood("its structure is damaged"));
    }
    // After the segment, only Void may follow, or the Tags or Attachments of
    // a write that was cut off before it changed the segment size. Nothing
    // reads them; the next write that grows the segment writes over them.
    let mut after = segment.end;
    while let Some(trailing) = walk.header(after, len) {
        if !matches!(trailing.id, VOID | TAGS | ATTACHMENTS) || trailing.unknown_size {
            return Err(not_understood("it holds data after its segment"));
        }
        after = trailing.end;
    }
    if after != len || walk.damaged {
        return Err(not_understood("it holds data after its segment"));
    }
    if children.iter().filter(|h| h.id == TAGS).count() > 1 {
        return Err(not_understood("it holds more than one Tags element"));
    }
    if children.iter().filter(|h| h.id == INFO).count() > 1 {
        return Err(not_understood("it holds more than one Info element"));
    }
    let segment_size_at = segment.start + 4;
    let segment_size_len = usize::try_from(segment.data - segment_size_at).unwrap_or(0);
    Ok(Layout {
        file_len: len,
        segment,
        segment_size_at,
        segment_size_len,
        children,
    })
}

/// The bytes of `element` from the file.
fn element_bytes(path: &Path, element: &Header) -> Result<Vec<u8>, TagIoError> {
    let len = element.end - element.start;
    if len > MAX_ELEMENT {
        return Err(refuse(path, "an element is too large"));
    }
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(element.start))?;
    let mut bytes = vec![0u8; usize::try_from(len).unwrap_or(0)];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The payload of a whole element, as `bytes` holds it.
fn payload_of(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (id, data) = *split(bytes)?.first()?;
    Some((id, data))
}

/// The structure of the file and what it reads as, when a write understands
/// all of it: the walk of the segment holds, the reader found no damage, and
/// every element inside `Tags` and `Info` fits in its parent.
fn checked(path: &Path) -> Result<(Layout, Matroska), TagIoError> {
    let layout = layout(path)?;
    let file = read(path)?;
    if file.damaged {
        return Err(refuse(path, "its structure is damaged"));
    }
    for (id, open) in [
        (TAGS, &open_all_tags as &dyn Fn(u32, u32) -> bool),
        (INFO, &open_nothing),
    ] {
        for header in layout.find(id) {
            let bytes = element_bytes(path, header)?;
            payload_of(&bytes)
                .and_then(|(_, payload)| parse(id, payload, open))
                .ok_or_else(|| refuse(path, "its tags are damaged"))?;
        }
    }
    Ok((layout, file))
}

/// Every master inside a `Tags` element, for a check of its sizes.
fn open_all_tags(parent: u32, child: u32) -> bool {
    matches!(
        (parent, child),
        (TAGS, TAG) | (TAG, TARGETS) | (TAG, SIMPLE_TAG) | (SIMPLE_TAG, SIMPLE_TAG)
    )
}

/// What an element holds, for a message.
fn what(id: u32) -> &'static str {
    if id == TAGS {
        "tags"
    } else {
        "covers"
    }
}

/// The attached files of an `Attachments` element.
fn open_attachments(parent: u32, child: u32) -> bool {
    parent == ATTACHMENTS && child == ATTACHED_FILE
}

/// Which masters of a `Tags` element are opened: the tags, and their simple
/// tags at the top.
fn open_tags(parent: u32, child: u32) -> bool {
    matches!((parent, child), (TAGS, TAG) | (TAG, SIMPLE_TAG))
}

fn open_seek_head(parent: u32, child: u32) -> bool {
    parent == SEEK_HEAD && child == SEEK
}

fn open_nothing(_: u32, _: u32) -> bool {
    false
}

// ---------------------------------------------------------------------------
// The change to make
// ---------------------------------------------------------------------------

/// What a write puts into the file. `None` leaves that part as it is.
#[derive(Default)]
struct Change {
    /// The element to put in place, `Tags` or `Attachments`, with its new
    /// payload, or `None` for no such element.
    element: Option<(u32, Option<Vec<u8>>)>,
    /// The new `Info` `Title`, or `Some(None)` for none.
    title: Option<Option<String>>,
    /// An undo puts back what the file had: its tags may go past the
    /// clusters without a `SeekHead`, as they were before.
    restoring: bool,
}

/// One rewrite of bytes in place, the same length as before. Patches are
/// written in the order of their `step`, with a sync after each step (#1024):
/// first the new tags and the segment size, then the old tags become `Void`,
/// then the `SeekHead` and `Info`. A write cut off between two steps leaves
/// a file that reads with the old or the new tags.
struct Patch {
    step: u8,
    at: u64,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// Free space for an element: where it starts and how many bytes it may
/// take. `open_end`: it ends the file, and the file grows or shrinks with
/// what goes there.
#[derive(Clone, Copy)]
struct Room {
    start: u64,
    end: u64,
    open_end: bool,
}

/// The title does not fit into `Info`.
struct TitleDoesNotFit;

/// Put `change` into the file.
fn apply(path: &Path, change: Change) -> Result<Result<(), TitleDoesNotFit>, TagIoError> {
    let layout = layout(path)?;
    // Each byte range of the segment that is rewritten. A range is claimed
    // once, so no two parts of the change overlap.
    let mut claimed: Vec<(u64, u64)> = Vec::new();
    let mut writes: Vec<(u8, u64, Vec<u8>)> = Vec::new();
    // The new end of the file, when the tags end it: from where, and what.
    let mut tail: Option<(u64, Vec<u8>)> = None;

    // Info, with its Title changed, where it is.
    if let Some(title) = &change.title {
        let Some(info) = layout.find(INFO).first().copied().copied() else {
            if title.is_some() {
                return Ok(Err(TitleDoesNotFit));
            }
            return Err(refuse(path, "it has no Info element"));
        };
        let bytes = element_bytes(path, &info)?;
        let (_, payload) = payload_of(&bytes).ok_or_else(|| refuse(path, "its Info is damaged"))?;
        let mut node = parse(INFO, payload, &open_nothing)
            .ok_or_else(|| refuse(path, "its Info is damaged"))?;
        let children = node.children_mut().unwrap_or_else(|| unreachable!());
        children.retain(|c| c.id() != VOID);
        // A new Title goes before the MuxingApp, where the common encoder
        // puts it.
        let place = children
            .iter()
            .position(|c| c.id() == TITLE)
            .or_else(|| children.iter().position(|c| c.id() == MUXING_APP));
        children.retain(|c| c.id() != TITLE);
        let at = place.unwrap_or(children.len()).min(children.len());
        let mut at = if children.first().is_some_and(|c| c.id() == CRC32) {
            at.max(1)
        } else {
            at
        };
        if let Some(title) = title {
            children.insert(at, Node::leaf(TITLE, title.as_bytes()));
            at += 1;
        }
        // Info that got smaller keeps its size: a Void inside it takes the
        // place of what the Title gave up. Info that grows takes the Void
        // elements after it.
        let size_width = info.data - info.start - id_bytes(INFO).len() as u64;
        let room_inside = info.end - info.data;
        let payload_len = node.payload().len() as u64;
        let inside = (payload_len + 2 <= room_inside)
            .then(|| void_leaf(room_inside - payload_len))
            .flatten()
            .and_then(|filler| {
                node.children_mut()?.insert(at, filler);
                let payload = node.payload();
                let mut bytes = id_bytes(INFO);
                bytes.extend(size_bytes(
                    payload.len() as u64,
                    usize::try_from(size_width).ok()?,
                )?);
                bytes.extend(payload);
                (bytes.len() as u64 == info.end - info.start).then_some(bytes)
            });
        if let Some(new) = inside {
            claimed.push((info.start, info.end));
            writes.push((2, info.start, new));
        } else {
            node.children_mut()
                .unwrap_or_else(|| unreachable!())
                .retain(|c| c.id() != VOID);
            let end = layout.voids_from(info.end);
            let Some(new) = fit(INFO, &node.payload(), end - info.start) else {
                return Ok(Err(TitleDoesNotFit));
            };
            claimed.push((info.start, end));
            writes.push((2, info.start, new));
        }
    }

    // The element, and the SeekHead entries that point at it. The comments
    // say Tags; Attachments go the same way (#1025).
    if let Some((id, new)) = &change.element {
        let id = *id;
        let old = layout.find(id).first().copied().copied();
        let old_start = old.map(|h| h.start);
        let mut new_start = None;
        if let Some(payload) = &new {
            // In its own place first: the old Tags and the Void after them.
            // Tags that end the file go back into free space before the
            // audio when they fit there, and the end of the file is cut: so
            // a file does not keep growing over edits.
            let own = old.map(|h| {
                let end = layout.voids_from(h.end);
                Room {
                    start: h.start,
                    end,
                    open_end: end == layout.segment.end,
                }
            });
            let first_cluster = layout
                .find(CLUSTER)
                .first()
                .map_or(layout.segment.end, |h| h.start);
            let stays = |r: &Room| !r.open_end;
            let mut rooms: Vec<Room> = own.into_iter().filter(stays).collect();
            let mut later: Vec<Room> = own.into_iter().filter(|r| !stays(r)).collect();
            // Then a run of Void that is no one's room: not the one after a
            // SeekHead, which it may need to grow into. The one after Info is
            // free unless the Title change above took it.
            let reserved: Vec<u64> = layout
                .children
                .iter()
                .filter(|h| h.id == SEEK_HEAD)
                .map(|h| h.end)
                .collect();
            for (start, end) in void_runs(&layout) {
                if !reserved.contains(&start) {
                    let room = Room {
                        start,
                        end,
                        open_end: end == layout.segment.end,
                    };
                    if end <= first_cluster {
                        rooms.push(room);
                    } else {
                        later.push(room);
                    }
                }
            }
            rooms.extend(later);
            for room in rooms {
                if claimed
                    .iter()
                    .any(|(s, e)| room.start < *e && *s < room.end)
                {
                    continue;
                }
                // Tags that end the file take exactly their size: the file
                // grows or shrinks with them.
                if room.open_end && room.end - room.start <= MAX_ELEMENT {
                    claimed.push((room.start, room.end));
                    tail = Some((room.start, element(id, payload)));
                    new_start = Some(room.start);
                    break;
                }
                if let Some(bytes) = fit(id, payload, room.end - room.start) {
                    claimed.push((room.start, room.end));
                    writes.push((0, room.start, bytes));
                    new_start = Some(room.start);
                    break;
                }
            }
            // Else at the end of the segment: it ends the file, or only Void
            // and stray Tags follow it, and it grows over them.
            if new_start.is_none() {
                new_start = Some(layout.segment.end);
                tail = Some((layout.segment.end, element(id, payload)));
            }
        }
        // The old Tags become Void when they moved or went; when they ended
        // the file, the file ends before them.
        if let Some(old) = old {
            if new_start != Some(old.start) {
                if claimed.iter().any(|(s, e)| old.start < *e && *s < old.end) {
                    return Err(refuse(path, "its tags overlap another change"));
                }
                claimed.push((old.start, old.end));
                if tail.is_none() && layout.voids_from(old.end) == layout.segment.end {
                    tail = Some((old.start, Vec::new()));
                } else {
                    writes.push((
                        1,
                        old.start,
                        void(old.end - old.start)
                            .ok_or_else(|| refuse(path, "its tags are damaged"))?,
                    ));
                }
            }
        }
        if new_start != old_start {
            seek_head_change(
                path,
                &layout,
                id,
                (old_start, new_start),
                change.restoring,
                &mut claimed,
                &mut writes,
            )?;
        }
    }

    // The Segment size, when the segment grows or shrinks.
    if let Some((from, bytes)) = tail.as_ref().filter(|_| !layout.segment.unknown_size) {
        let size = from + bytes.len() as u64 - layout.segment.data;
        let field = size_bytes(size, layout.segment_size_len)
            .ok_or_else(|| refuse(path, "its segment size field is too short"))?;
        writes.push((0, layout.segment_size_at, field));
    }

    let mut patches = Vec::new();
    {
        let mut file = File::open(path)?;
        for (step, at, new) in writes {
            let mut old = vec![0u8; new.len()];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut old)?;
            if old != new {
                patches.push(Patch { step, at, old, new });
            }
        }
    }
    commit(
        path,
        &layout,
        patches,
        tail,
        change.element.as_ref().map(|(id, _)| *id),
    )?;
    Ok(Ok(()))
}

/// Point the `SeekHead` entries for `Tags` at `new_start`, or drop them when
/// there are no tags. A file whose tags moved past its clusters needs an
/// entry: one is added to the first `SeekHead`.
fn seek_head_change(
    path: &Path,
    layout: &Layout,
    id: u32,
    (old_start, new_start): (Option<u64>, Option<u64>),
    restoring: bool,
    claimed: &mut Vec<(u64, u64)>,
    writes: &mut Vec<(u8, u64, Vec<u8>)>,
) -> Result<(), TagIoError> {
    let position = new_start.map(|start| start - layout.segment.data);
    let heads: Vec<Header> = layout.find(SEEK_HEAD).into_iter().copied().collect();
    let first_cluster = layout
        .find(CLUSTER)
        .first()
        .map_or(layout.segment.end, |h| h.start);
    let mut found = false;
    let mut parsed = Vec::new();
    for head in &heads {
        let bytes = element_bytes(path, head)?;
        let (_, payload) =
            payload_of(&bytes).ok_or_else(|| refuse(path, "its SeekHead is damaged"))?;
        let node = parse(SEEK_HEAD, payload, &open_seek_head)
            .ok_or_else(|| refuse(path, "its SeekHead is damaged"))?;
        found |= node.children().iter().any(|seek| seek_names(seek, id));
        parsed.push((*head, node));
    }
    for (index, (head, mut node)) in parsed.into_iter().enumerate() {
        let names_tags = node.children().iter().any(|seek| seek_names(seek, id));
        let add_here = !found && index == 0 && position.is_some();
        // A new entry for tags before the clusters is a help, not a need:
        // without room for it, the SeekHead stays as it is.
        let optional = add_here && !names_tags && !new_start.is_some_and(|s| s > first_cluster);
        if !names_tags && !add_here {
            continue;
        }
        let children = node.children_mut().unwrap_or_else(|| unreachable!());
        // The first entry for the tags keeps its place in the list; others
        // for them go.
        let first = children.iter().position(|seek| seek_names(seek, id));
        let mut index = 0;
        children.retain(|seek| {
            let keep = !seek_names(seek, id) || (Some(index) == first && position.is_some());
            index += 1;
            keep
        });
        let kept = first.filter(|_| position.is_some()).and_then(|_| {
            children
                .iter_mut()
                .find(|seek| seek_names(seek, id))
                .and_then(Node::children_mut)
        });
        if let (Some(entry), Some(position)) = (kept, position) {
            entry.retain(|leaf| leaf.id() != SEEK_POSITION);
            entry.push(Node::leaf(SEEK_POSITION, uint_bytes(position)));
        } else if let Some(position) = position {
            children.push(Node::Master {
                id: SEEK,
                children: vec![
                    Node::leaf(SEEK_ID, id_bytes(id)),
                    Node::leaf(SEEK_POSITION, uint_bytes(position)),
                ],
            });
        }
        let end = layout.voids_from(head.end);
        if claimed.iter().any(|(s, e)| head.start < *e && *s < end) {
            return Err(refuse(path, "its SeekHead overlaps another change"));
        }
        let Some(new) = fit(SEEK_HEAD, &node.payload(), end - head.start) else {
            if optional {
                continue;
            }
            return Err(refuse(
                path,
                &format!("its SeekHead has no room for the {}", what(id)),
            ));
        };
        claimed.push((head.start, end));
        writes.push((2, head.start, new));
        found = true;
    }
    // Tags past the clusters are found through a SeekHead. Without one, they
    // may move there only from there: a reader that found them before finds
    // them the same way after.
    let past = |start: Option<u64>| start.is_some_and(|start| start > first_cluster);
    if !found && past(new_start) && !past(old_start) && !restoring {
        return Err(refuse(
            path,
            &format!("it has no SeekHead to find its {} by", what(id)),
        ));
    }
    Ok(())
}

/// The runs of `Void` among the children of the segment: where each starts
/// and where the last one of it ends.
fn void_runs(layout: &Layout) -> Vec<(u64, u64)> {
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for child in &layout.children {
        if child.id != VOID {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.1 == child.start => run.1 = child.end,
            _ => runs.push((child.start, child.end)),
        }
    }
    runs
}

/// Whether `seek` is an entry for the element `id`.
fn seek_names(seek: &Node, id: u32) -> bool {
    seek.id() == SEEK && seek.leaf_data(SEEK_ID) == Some(id_bytes(id).as_slice())
}

/// Write `patches` and the new end of the file, `tail`, check the result,
/// and put the old bytes back if it does not hold.
fn commit(
    path: &Path,
    before: &Layout,
    patches: Vec<Patch>,
    tail: Option<(u64, Vec<u8>)>,
    changed: Option<u32>,
) -> Result<(), TagIoError> {
    if patches.is_empty() && tail.is_none() {
        return Ok(());
    }
    // What the tail replaces, to put back.
    let old_tail = match &tail {
        Some((from, _)) => {
            let mut file = File::open(path)?;
            file.seek(SeekFrom::Start(*from))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Some((*from, bytes))
        }
        None => None,
    };
    let mut file = OpenOptions::new().write(true).open(path)?;
    let undo = |file: &mut File, patches: &[Patch]| -> std::io::Result<()> {
        for patch in patches.iter().rev() {
            file.seek(SeekFrom::Start(patch.at))?;
            file.write_all(&patch.old)?;
        }
        if let Some((from, bytes)) = &old_tail {
            file.seek(SeekFrom::Start(*from))?;
            file.write_all(bytes)?;
        }
        file.set_len(before.file_len)?;
        file.sync_all()
    };
    let written = (|| -> std::io::Result<()> {
        // The new tags first, then the bytes that point at them.
        if let Some((from, bytes)) = &tail {
            file.seek(SeekFrom::Start(*from))?;
            file.write_all(bytes)?;
            file.set_len(from + bytes.len() as u64)?;
            file.sync_all()?;
        }
        for step in 0..=2 {
            let mut any = false;
            for patch in patches.iter().filter(|patch| patch.step == step) {
                file.seek(SeekFrom::Start(patch.at))?;
                file.write_all(&patch.new)?;
                any = true;
            }
            if any {
                file.sync_all()?;
            }
        }
        Ok(())
    })();
    let checked = written.map_err(TagIoError::from).and_then(|()| {
        let after = layout(path)?;
        let clusters = |layout: &Layout| -> Vec<(u64, u64)> {
            layout
                .children
                .iter()
                .filter(|h| matches!(h.id, CLUSTER | CUES | TRACKS | CHAPTERS | ATTACHMENTS))
                .filter(|h| Some(h.id) != changed)
                .map(|h| (h.start, h.end))
                .collect()
        };
        if clusters(&after) != clusters(before) {
            return Err(refuse(path, "the write moved its audio"));
        }
        // The element written reads.
        let open: &dyn Fn(u32, u32) -> bool = if changed == Some(TAGS) {
            &open_all_tags
        } else {
            &open_attachments
        };
        if let Some(id) = changed {
            if let Some(element) = after.find(id).first() {
                let bytes = element_bytes(path, element)?;
                payload_of(&bytes)
                    .and_then(|(_, payload)| parse(id, payload, open))
                    .ok_or_else(|| {
                        refuse(path, &format!("the written {} do not read", what(id)))
                    })?;
            }
        }
        Ok(())
    });
    if let Err(error) = checked {
        undo(&mut file, &patches)?;
        return Err(error);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Fields
// ---------------------------------------------------------------------------

/// Which of the two tag layouts of #1023 a file is in.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    Standard,
    Common,
}

/// What a `Tag` element says about itself.
fn tag_info(tag: &Node) -> MkTag {
    let mut info = MkTag {
        level: 50,
        ..MkTag::default()
    };
    let Some(targets) = tag.leaf_data(TARGETS) else {
        return info;
    };
    for (id, data) in split(targets).unwrap_or_default() {
        match id {
            TARGET_TYPE_VALUE => info.level = uint(data).unwrap_or(50),
            TARGET_TYPE => info.target_type = Some(text(data)),
            TAG_TRACK_UID => {
                if let Some(uid) = uint(data).filter(|uid| *uid != 0) {
                    info.track_uids.push(uid);
                }
            }
            TAG_EDITION_UID | TAG_CHAPTER_UID | TAG_ATTACHMENT_UID => {
                info.other_uids |= uint(data).is_some_and(|uid| uid != 0);
            }
            _ => {}
        }
    }
    info
}

/// The name of a `SimpleTag`, whether it holds a string, and whether its
/// language is the undetermined one.
fn simple_info(simple: &Node) -> (String, bool, bool) {
    let name = simple.leaf_data(TAG_NAME).map(text).unwrap_or_default();
    let has_string = simple.leaf_data(TAG_STRING).is_some();
    let language = simple
        .leaf_data(TAG_LANGUAGE_BCP47)
        .or_else(|| simple.leaf_data(TAG_LANGUAGE))
        .map(text);
    let plain = language.is_none_or(|l| l.is_empty() || l.eq_ignore_ascii_case("und"));
    (name, has_string, plain)
}

fn new_simple(name: &str, value: &str) -> Node {
    Node::Master {
        id: SIMPLE_TAG,
        children: vec![
            Node::leaf(TAG_NAME, name.as_bytes()),
            Node::leaf(TAG_STRING, value.as_bytes()),
        ],
    }
}

/// The `Tags` element being edited, with what a lookup needs.
struct Tags {
    root: Node,
    audio: Option<u64>,
    style: Style,
}

impl Tags {
    fn tags(&self) -> &[Node] {
        self.root.children()
    }

    fn level(&self, index: usize) -> Option<u64> {
        let tag = &self.tags()[index];
        (tag.id() == TAG)
            .then(|| level_for(&tag_info(tag), self.audio))
            .flatten()
    }

    /// The indices of the tags at `level`.
    fn at_level(&self, level: u64) -> Vec<usize> {
        (0..self.tags().len())
            .filter(|i| self.level(*i) == Some(level))
            .collect()
    }

    /// Whether a tag at `level` holds `name` with a string.
    fn holds(&self, level: u64, name: &str) -> bool {
        self.at_level(level).into_iter().any(|i| {
            self.tags()[i].children().iter().any(|s| {
                let (n, has_string, _) = simple_info(s);
                s.id() == SIMPLE_TAG && has_string && n.eq_ignore_ascii_case(name)
            })
        })
    }

    /// Remove every undetermined-language `SimpleTag` named `name` with a
    /// string from the tags at `level`.
    fn clear(&mut self, level: u64, name: &str) {
        for i in self.at_level(level) {
            let children = self.root.children_mut().unwrap_or_else(|| unreachable!())[i]
                .children_mut()
                .unwrap_or_else(|| unreachable!());
            // The ones in another language stay (#1024).
            children.retain(|s| {
                let (n, has_string, plain) = simple_info(s);
                !(s.id() == SIMPLE_TAG && has_string && plain && n.eq_ignore_ascii_case(name))
            });
        }
    }

    /// Put `values` under `name` at `level`, where the name already is: each
    /// undetermined-language `SimpleTag` of that name gets the next value,
    /// the ones left over go, and more values follow the last one. Returns
    /// whether the name was there.
    fn replace(&mut self, level: u64, name: &str, values: &[String]) -> bool {
        let mut matched: Vec<(usize, usize)> = Vec::new();
        let mut any: Option<(usize, usize)> = None;
        for i in self.at_level(level) {
            for (j, s) in self.tags()[i].children().iter().enumerate() {
                let (n, has_string, plain) = simple_info(s);
                if s.id() == SIMPLE_TAG && has_string && n.eq_ignore_ascii_case(name) {
                    any.get_or_insert((i, j));
                    if plain {
                        matched.push((i, j));
                    }
                }
            }
        }
        let Some(first) = any else {
            return false;
        };
        let spelled = self.tags()[first.0].children()[first.1]
            .leaf_data(TAG_NAME)
            .map(text)
            .unwrap_or_else(|| name.to_string());
        let tags = self.root.children_mut().unwrap_or_else(|| unreachable!());
        // Rewrite in place, from the back so the indices stay right.
        let last = matched.last().copied().unwrap_or(first);
        let mut removed = Vec::new();
        for (k, (i, j)) in matched.iter().enumerate() {
            let simple = &mut tags[*i].children_mut().unwrap_or_else(|| unreachable!())[*j];
            if let Some(value) = values.get(k) {
                let children = simple.children_mut().unwrap_or_else(|| unreachable!());
                for child in children.iter_mut() {
                    if let Node::Leaf {
                        id: TAG_STRING,
                        data,
                    } = child
                    {
                        *data = value.as_bytes().to_vec();
                        break;
                    }
                }
            } else {
                removed.push((*i, *j));
            }
        }
        if values.len() > matched.len() {
            let extra: Vec<Node> = values[matched.len()..]
                .iter()
                .map(|v| new_simple(&spelled, v))
                .collect();
            let children = tags[last.0]
                .children_mut()
                .unwrap_or_else(|| unreachable!());
            let at = (last.1 + 1).min(children.len());
            children.splice(at..at, extra);
        }
        for (i, j) in removed.into_iter().rev() {
            tags[i]
                .children_mut()
                .unwrap_or_else(|| unreachable!())
                .remove(j);
        }
        true
    }

    /// The index of the tag new values at `level` go into, made when there
    /// is none. A tag limited to no UID is taken first.
    fn tag_for(&mut self, level: u64) -> usize {
        let candidates = self.at_level(level);
        if let Some(i) = candidates
            .iter()
            .copied()
            .find(|i| tag_info(&self.tags()[*i]).track_uids.is_empty())
            .or_else(|| candidates.first().copied())
        {
            return i;
        }
        let targets = match (self.style, level) {
            (Style::Common, 50) => Vec::new(),
            _ => {
                let name = match level {
                    50 => "ALBUM",
                    40 => "PART",
                    _ => "TRACK",
                };
                let mut payload = element(TARGET_TYPE_VALUE, &uint_bytes(level));
                payload.extend(element(TARGET_TYPE, name.as_bytes()));
                payload
            }
        };
        let tag = Node::Master {
            id: TAG,
            children: vec![Node::leaf(TARGETS, targets)],
        };
        // Album before part before track.
        let at = (0..self.tags().len())
            .find(|i| self.level(*i).is_some_and(|l| l < level))
            .unwrap_or_else(|| self.tags().len());
        let at = if self.tags().first().is_some_and(|c| c.id() == CRC32) {
            at.max(1)
        } else {
            at
        };
        self.root
            .children_mut()
            .unwrap_or_else(|| unreachable!())
            .insert(at, tag);
        at
    }

    /// Append new `SimpleTag`s to the tag for `level`.
    fn add(&mut self, level: u64, name: &str, values: &[String]) {
        if values.is_empty() {
            return;
        }
        let i = self.tag_for(level);
        let children = self.root.children_mut().unwrap_or_else(|| unreachable!())[i]
            .children_mut()
            .unwrap_or_else(|| unreachable!());
        children.extend(values.iter().map(|v| new_simple(name, v)));
    }

    /// Set a field read from the first of `names` at the first of `levels`
    /// that holds one. Where it is, it is rewritten there; else it goes under
    /// `names[0]` at `levels[0]`. No values clear the field at every level.
    fn set(&mut self, levels: &[u64], names: &[&str], values: &[String]) {
        if values.is_empty() {
            for level in levels {
                for name in names {
                    self.clear(*level, name);
                }
            }
            return;
        }
        for level in levels {
            for name in names {
                if self.holds(*level, name) {
                    self.replace(*level, name, values);
                    return;
                }
            }
        }
        self.add(levels[0], names[0], values);
    }
}

/// The values a field is stored as: none for an empty one; in the standard
/// layout, one `SimpleTag` per value of a field that holds several, as the
/// specification has it; else one, the way the common encoder writes several
/// values and the common players read them.
fn values_of(field: &TagField, value: Option<&String>, style: Style) -> Vec<String> {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        return Vec::new();
    };
    let several = field.is_multi_value() || matches!(field, TagField::Custom(_));
    if several && style == Style::Standard {
        split_multi_value(value)
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect()
    } else {
        vec![value.clone()]
    }
}

/// Where a plain field is read from: the levels and the names, in the order
/// the reader looks (#1023).
fn spot(field: &TagField, style: Style) -> Option<(&'static [u64], &'static [&'static str])> {
    use TagField as F;
    Some(match (style, field) {
        (Style::Standard, F::Artist) => (&[30], &["ARTIST"]),
        (Style::Standard, F::Album) => (&[50], &["TITLE"]),
        (Style::Standard, F::AlbumArtist) => (&[50], &["ARTIST"]),
        (Style::Standard, F::Year) => (&[50, 30], &["DATE_RELEASED"]),
        (Style::Standard, F::Publisher) => (&[50, 30], &["LABEL", "PUBLISHER"]),
        (Style::Standard, F::CatalogNumber) => (&[50, 30], &["CATALOG_NUMBER"]),
        (Style::Standard, F::MediaType) => (&[50, 30], &["ORIGINAL_MEDIA_TYPE"]),
        (Style::Standard, F::Genre) => (&[30, 50], &["GENRE"]),
        (Style::Standard, F::Comment) => (&[30, 50], &["COMMENT"]),
        (Style::Standard, F::Composer) => (&[30, 50], &["COMPOSER"]),
        (Style::Standard, F::Bpm) => (&[30, 50], &["BPM"]),
        (Style::Standard, F::Isrc) => (&[30, 50], &["ISRC"]),
        (Style::Standard, F::Url) => (&[30, 50], &["URL"]),
        (Style::Standard, F::InitialKey) => (&[30, 50], &["INITIAL_KEY"]),
        (Style::Standard, F::Title) => (&[30], &["TITLE"]),
        (Style::Common, F::Artist) => (&[50, 30], &["ARTIST"]),
        (Style::Common, F::Album) => (&[50, 30], &["ALBUM"]),
        (Style::Common, F::AlbumArtist) => (&[50, 30], &["ALBUM_ARTIST"]),
        (Style::Common, F::Year) => (&[50, 30], &["DATE", "DATE_RELEASED"]),
        (Style::Common, F::Publisher) => (&[50, 30], &["PUBLISHER", "LABEL"]),
        (Style::Common, F::CatalogNumber) => (&[50, 30], &["CATALOG_NUMBER"]),
        (Style::Common, F::MediaType) => (&[50, 30], &["ORIGINAL_MEDIA_TYPE"]),
        (Style::Common, F::Genre) => (&[50, 30], &["GENRE"]),
        (Style::Common, F::Comment) => (&[50, 30], &["COMMENT"]),
        (Style::Common, F::Composer) => (&[50, 30], &["COMPOSER"]),
        (Style::Common, F::Bpm) => (&[50, 30], &["BPM"]),
        (Style::Common, F::Isrc) => (&[50, 30], &["ISRC"]),
        (Style::Common, F::Url) => (&[50, 30], &["URL"]),
        (Style::Common, F::InitialKey) => (&[50, 30], &["INITIAL_KEY"]),
        _ => return None,
    })
}

/// `number/total`, or the one of them there is.
fn pair(number: &str, total: &str) -> Option<String> {
    match (number.is_empty(), total.is_empty()) {
        (true, true) => None,
        (false, true) => Some(number.to_string()),
        _ => Some(format!("{number}/{total}")),
    }
}

/// Write the fields `wanted` into the Matroska file at `path`. Only the
/// fields that differ from what the file reads as are touched.
pub fn write_fields(path: &Path, wanted: &TagMap) -> Result<(), TagIoError> {
    let current = matroska_tag_map(&read(path)?);
    let fields: BTreeSet<&TagField> = current.keys().chain(wanted.keys()).collect();
    let changed: Vec<TagField> = fields
        .into_iter()
        .filter(|f| {
            current.get(*f).filter(|v| !v.is_empty()) != wanted.get(*f).filter(|v| !v.is_empty())
        })
        .cloned()
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let (layout, file) = checked(path)?;
    let tags = match layout.find(TAGS).first() {
        Some(header) => {
            let bytes = element_bytes(path, header)?;
            let (_, payload) =
                payload_of(&bytes).ok_or_else(|| refuse(path, "its tags are damaged"))?;
            parse(TAGS, payload, &open_tags).ok_or_else(|| refuse(path, "its tags are damaged"))?
        }
        None => Node::Master {
            id: TAGS,
            children: Vec::new(),
        },
    };
    // A nested or binary-only SimpleTag stays as it is: only the top-level
    // simple tags with a string are opened above.
    let style = if file.standard_layout() {
        Style::Standard
    } else {
        Style::Common
    };
    let original = tags.clone();
    let mut edit = Tags {
        root: tags,
        audio: file.audio.as_ref().map(|a| a.uid),
        style,
    };
    let get = |field: &TagField| {
        wanted
            .get(field)
            .map(|v| v.trim().to_string())
            .unwrap_or_default()
    };
    let mut title_change: Option<Option<String>> = None;
    let mut numbers = false;
    for field in &changed {
        let values = values_of(field, wanted.get(field), style);
        match field {
            TagField::TrackNumber
            | TagField::TrackTotal
            | TagField::DiscNumber
            | TagField::DiscTotal => numbers = true,
            TagField::Title if style == Style::Common => {
                let title = values.first().cloned();
                let in_tag = edit.holds(50, "TITLE") || edit.holds(30, "TITLE");
                match &title {
                    None => {
                        edit.set(&[50, 30], &["TITLE"], &[]);
                        if file.info_title.is_some() {
                            title_change = Some(None);
                        }
                    }
                    Some(title) if in_tag => {
                        edit.set(&[50, 30], &["TITLE"], std::slice::from_ref(title));
                        if file.info_title.is_some() {
                            title_change = Some(Some(title.clone()));
                        }
                    }
                    Some(title) if file.info_title.is_some() => {
                        title_change = Some(Some(title.clone()));
                    }
                    Some(title) => edit.add(50, "TITLE", std::slice::from_ref(title)),
                }
            }
            TagField::Custom(name) => {
                let level = if style == Style::Standard { 30 } else { 50 };
                edit.set(&[level], &[name.as_str()], &values);
            }
            other => {
                if let Some((levels, names)) = spot(other, style) {
                    edit.set(levels, names, &values);
                }
            }
        }
    }
    if numbers {
        let (number, total) = (get(&TagField::TrackNumber), get(&TagField::TrackTotal));
        let (disc, discs) = (get(&TagField::DiscNumber), get(&TagField::DiscTotal));
        let one = |v: &str| -> Vec<String> {
            if v.is_empty() {
                Vec::new()
            } else {
                vec![v.to_string()]
            }
        };
        match style {
            Style::Standard => {
                edit.set(&[30], &["PART_NUMBER"], &one(&number));
                if !disc.is_empty() || !discs.is_empty() || !edit.at_level(40).is_empty() {
                    // The disc total is read as one only next to a level 40
                    // tag: without one it would read as the track total.
                    edit.tag_for(40);
                    edit.set(&[40], &["PART_NUMBER"], &one(&disc));
                    edit.set(&[40], &["TOTAL_PARTS"], &one(&total));
                    edit.set(&[50], &["TOTAL_PARTS"], &one(&discs));
                } else {
                    edit.set(&[50], &["TOTAL_PARTS"], &one(&total));
                }
            }
            Style::Common => {
                let levels = [50, 30];
                // A file that states the total on its own keeps it that way.
                let part = current_value(&file, &levels, "PART_NUMBER");
                let separate = part.as_deref().is_some_and(|p| !p.contains('/'))
                    && current_value(&file, &levels, "TOTAL_PARTS").is_some();
                if separate {
                    edit.set(&levels, &["PART_NUMBER"], &one(&number));
                    edit.set(&levels, &["TOTAL_PARTS"], &one(&total));
                } else {
                    edit.set(&levels, &["TOTAL_PARTS"], &[]);
                    edit.set(
                        &levels,
                        &["PART_NUMBER"],
                        &pair(&number, &total).into_iter().collect::<Vec<_>>(),
                    );
                }
                let disc_value = if disc.is_empty() && !discs.is_empty() {
                    Some(format!("/{discs}"))
                } else {
                    pair(&disc, &discs)
                };
                edit.set(
                    &levels,
                    &["DISC"],
                    &disc_value.into_iter().collect::<Vec<_>>(),
                );
            }
        }
    }
    // Standard layout: the track artist is read from the album tag when the
    // track has none. A new album artist must not become the track artist.
    if style == Style::Standard
        && changed.contains(&TagField::AlbumArtist)
        && !changed.contains(&TagField::Artist)
        && !edit.holds(30, "ARTIST")
    {
        let artist = values_of(&TagField::Artist, wanted.get(&TagField::Artist), style);
        edit.add(30, "ARTIST", &artist);
    }
    let check =
        |root: &Node, title: &Option<Option<String>>| reads_back(path, &file, root, title, wanted);
    // Tags that did not change are not written again.
    let new_tags = (edit.root != original).then(|| Some(edit.root.clone()));
    check(&edit.root, &title_change)?;
    match apply(
        path,
        Change {
            element: new_tags.map(|tags| (TAGS, tags.map(|root| root.payload()))),
            title: title_change.clone(),
            restoring: false,
        },
    )? {
        Ok(()) => Ok(()),
        // The title does not fit into Info: it goes into the tag, and Info
        // loses its Title.
        Err(TitleDoesNotFit) => {
            let Some(Some(title)) = title_change else {
                return Err(refuse(path, "its Info has no room"));
            };
            if !(edit.holds(50, "TITLE") || edit.holds(30, "TITLE")) {
                edit.add(50, "TITLE", std::slice::from_ref(&title));
            }
            check(&edit.root, &Some(None))?;
            match apply(
                path,
                Change {
                    element: Some((TAGS, Some(edit.root.payload()))),
                    title: Some(None),
                    restoring: false,
                },
            )? {
                Ok(()) => Ok(()),
                Err(TitleDoesNotFit) => Err(refuse(path, "its Info has no room")),
            }
        }
    }
}

/// The tags of `root` as the reader would find them.
fn read_tags_of(root: &Node) -> Vec<MkTag> {
    root.children()
        .iter()
        .filter(|tag| tag.id() == TAG)
        .map(|tag| {
            let mut info = tag_info(tag);
            info.simple = tag
                .children()
                .iter()
                .filter(|simple| simple.id() == SIMPLE_TAG)
                .map(|simple| {
                    let bcp47 = simple.leaf_data(TAG_LANGUAGE_BCP47).map(text);
                    SimpleTag {
                        name: simple.leaf_data(TAG_NAME).map(text).unwrap_or_default(),
                        language: bcp47.or_else(|| simple.leaf_data(TAG_LANGUAGE).map(text)),
                        // The reader keeps the start of a value that is too
                        // long, and so does this.
                        string: simple.leaf_data(TAG_STRING).map(|data| {
                            let limit = usize::try_from(super::MAX_TEXT).unwrap_or(usize::MAX);
                            text(&data[..data.len().min(limit)])
                        }),
                    }
                })
                .collect();
            info
        })
        .collect()
}

/// A value as a list to compare: the values of a field that holds several,
/// else the value; none for an empty one.
fn compared(field: &TagField, value: Option<&String>) -> Vec<String> {
    let Some(value) = value.map(|v| v.trim()).filter(|v| !v.is_empty()) else {
        return Vec::new();
    };
    if field.is_multi_value() || matches!(field, TagField::Custom(_)) {
        let mut values: Vec<String> = split_multi_value(value)
            .into_iter()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
        if *field == TagField::Genre {
            let mut seen: Vec<String> = Vec::new();
            values.retain(|v| {
                let new = !seen.iter().any(|s| s.eq_ignore_ascii_case(v));
                seen.push(v.clone());
                new
            });
        }
        values
    } else {
        vec![value.to_string()]
    }
}

/// Refuse a write whose tags would read back other than `wanted`: the file
/// must read as the preview showed it (#1024). It covers what the tags of
/// the file cannot say, such as a value only in another language, or a field
/// the album tag gives the track.
fn reads_back(
    path: &Path,
    file: &Matroska,
    root: &Node,
    title: &Option<Option<String>>,
    wanted: &TagMap,
) -> Result<(), TagIoError> {
    let mut after = file.clone();
    after.tags = read_tags_of(root);
    after.has_tags_element = !after.tags.is_empty();
    if let Some(title) = title {
        after.info_title = title.clone();
    }
    let read = matroska_tag_map(&after);
    let fields: BTreeSet<&TagField> = read.keys().chain(wanted.keys()).collect();
    let differ: Vec<String> = fields
        .into_iter()
        .filter(|f| compared(f, read.get(*f)) != compared(f, wanted.get(*f)))
        .map(|f| match f {
            TagField::Custom(name) => name.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    if differ.is_empty() {
        Ok(())
    } else {
        Err(refuse(
            path,
            &format!(
                "its tags cannot hold these values as entered: {}",
                differ.join(", ")
            ),
        ))
    }
}

/// The value of `name` the reader sees at the first of `levels`.
fn current_value(file: &Matroska, levels: &[u64], name: &str) -> Option<String> {
    let audio = file.audio.as_ref().map(|a| a.uid);
    levels.iter().find_map(|level| {
        file.tags
            .iter()
            .filter(|tag| level_for(tag, audio) == Some(*level))
            .flat_map(|tag| &tag.simple)
            .find(|s| s.name.eq_ignore_ascii_case(name) && s.string.is_some())
            .and_then(|s| s.string.clone())
    })
}

/// Remove the Matroska tag block: the `Tags` element and the `Info` `Title`.
pub fn remove(path: &Path) -> Result<(), TagIoError> {
    let (layout, file) = checked(path)?;
    let change = Change {
        element: (!layout.find(TAGS).is_empty()).then_some((TAGS, None)),
        title: file.info_title.is_some().then_some(None),
        restoring: false,
    };
    match apply(path, change)? {
        Ok(()) => Ok(()),
        Err(TitleDoesNotFit) => Err(refuse(path, "its Info has no room")),
    }
}

/// The tag block of the file at `path` as bytes, for an undo to put back:
/// its `Info` `Title` element and its `Tags` element, as the file holds them.
/// `None` for a file with neither.
pub fn dump(path: &Path) -> Result<Option<Vec<u8>>, TagIoError> {
    let (layout, file) = checked(path)?;
    let mut out = Vec::new();
    if let Some(title) = &file.info_title {
        out.extend(element(TITLE, title.as_bytes()));
    }
    if let Some(tags) = layout.find(TAGS).first() {
        out.extend(element_bytes(path, tags)?);
    }
    Ok((!out.is_empty()).then_some(out))
}

/// Put back a tag block that [`dump`] took.
pub fn restore(path: &Path, bytes: &[u8]) -> Result<(), TagIoError> {
    let bad = || TagIoError::Malformed("the saved Matroska tags do not read".to_string());
    let mut title = None;
    let mut tags = None;
    for (id, data) in split(bytes).ok_or_else(bad)? {
        match id {
            TITLE => title = Some(text(data)),
            TAGS => tags = Some(parse(TAGS, data, &open_tags).ok_or_else(bad)?),
            _ => return Err(bad()),
        }
    }
    let (_, file) = checked(path)?;
    let change = Change {
        element: Some((TAGS, tags.map(|root| root.payload()))),
        title: (title.is_some() || file.info_title.is_some()).then_some(title),
        restoring: true,
    };
    match apply(path, change)? {
        Ok(()) => Ok(()),
        Err(TitleDoesNotFit) => Err(refuse(path, "its Info has no room for its title")),
    }
}

// ---------------------------------------------------------------------------
// Covers (#1025)
// ---------------------------------------------------------------------------

/// The attached files of an `Attachments` node.
fn attached_files(node: &Node) -> Vec<Attached> {
    node.children()
        .iter()
        .filter(|c| c.id() == ATTACHED_FILE)
        .map(Attached::of)
        .collect()
}

/// The `Attachments` that hold `wanted` as their covers: `old` with its
/// covers replaced, each other attachment kept as `raw` holds it. A cover
/// that stays may keep its own attachment. `None` when no such set reads
/// back as `wanted`.
fn rebuild(old: &Node, raw: &[Node], wanted: &[CoverArt]) -> Option<Node> {
    let files = attached_files(old);
    // The old covers, with the type each one reads as.
    let old_covers: Vec<(usize, CoverArt)> = {
        let read = covers_of(&files);
        let mut index = 0;
        old.children()
            .iter()
            .enumerate()
            .filter(|(_, c)| c.id() == ATTACHED_FILE && Attached::of(c).is_cover())
            .filter_map(|(position, _)| {
                let cover = read.get(index).cloned();
                index += 1;
                cover.map(|cover| (position, cover))
            })
            .collect()
    };
    let cover_positions: Vec<usize> = old_covers.iter().map(|(p, _)| *p).collect();
    let build = |reuse: bool| -> Node {
        let kept: Vec<Node> = old
            .children()
            .iter()
            .enumerate()
            .filter(|(position, c)| c.id() != VOID && !cover_positions.contains(position))
            .map(|(position, _)| raw[position].clone())
            .collect();
        let mut taken_names: Vec<String> = kept
            .iter()
            .filter(|c| c.id() == ATTACHED_FILE)
            .map(|c| Attached::of(c).name)
            .collect();
        let mut taken_uids: Vec<u64> = old
            .children()
            .iter()
            .filter_map(|c| c.leaf_data(FILE_UID).and_then(uint))
            .collect();
        let mut used = vec![false; old_covers.len()];
        let mut new_files = Vec::new();
        for cover in wanted {
            let same = reuse
                .then(|| {
                    old_covers
                        .iter()
                        .enumerate()
                        .position(|(i, (_, old))| !used[i] && old == cover)
                })
                .flatten();
            if let Some(i) = same {
                used[i] = true;
                let node = raw[old_covers[i].0].clone();
                taken_names.push(Attached::of(&node).name);
                new_files.push(node);
            } else {
                let name = cover_name(cover.kind, &cover.mime, &mut taken_names);
                let uid = new_uid(&mut taken_uids);
                new_files.push(new_attached_file(cover, name, uid));
            }
        }
        // The covers go where the first old one was, else at the end.
        let mut children = kept;
        let before = cover_positions.first().map_or(children.len(), |first| {
            old.children()[..*first]
                .iter()
                .enumerate()
                .filter(|(position, c)| c.id() != VOID && !cover_positions.contains(position))
                .count()
        });
        let at = if children.first().is_some_and(|c| c.id() == CRC32) {
            before.max(1)
        } else {
            before
        };
        children.splice(at..at, new_files);
        Node::Master {
            id: ATTACHMENTS,
            children,
        }
    };
    let reads_as_wanted = |node: &Node| {
        let files: Vec<Attached> = node
            .children()
            .iter()
            .filter(|c| c.id() == ATTACHED_FILE)
            .map(Attached::of)
            .collect();
        covers_of(&files) == wanted
    };
    [build(true), build(false)]
        .into_iter()
        .find(|node| reads_as_wanted(node))
}

/// Make sure that an undo of a cover write can put the covers back where
/// they were, before the audio (#1025). The covers an undo writes are built
/// again, with names and `FileUID`s of their own, so they can take more
/// room than the old ones. They go back into the place of the old
/// `Attachments`, or into a run of `Void` before the audio: this write
/// leaves each of those rooms at least as large as it finds it. Without such
/// a room, only a `SeekHead` entry lets players find them after the audio. A
/// write that an undo could not reverse is refused.
fn undo_fits(
    path: &Path,
    layout: &Layout,
    new: &Node,
    current: &[CoverArt],
) -> Result<(), TagIoError> {
    let Some(old) = layout.find(ATTACHMENTS).first().copied().copied() else {
        // The undo removes the attachments this write adds.
        return Ok(());
    };
    let first_cluster = layout
        .find(CLUSTER)
        .first()
        .map_or(layout.segment.end, |h| h.start);
    if old.start >= first_cluster {
        return Ok(());
    }
    for head in layout.find(SEEK_HEAD) {
        let bytes = element_bytes(path, head)?;
        let names = payload_of(&bytes)
            .and_then(|(_, payload)| parse(SEEK_HEAD, payload, &open_seek_head))
            .is_some_and(|node| {
                node.children()
                    .iter()
                    .any(|seek| seek_names(seek, ATTACHMENTS))
            });
        if names {
            return Ok(());
        }
    }
    // The room of the old Attachments: their place and the Voids after it.
    let mut room_end = old.end;
    for child in layout.children.iter().filter(|h| h.start >= old.end) {
        if child.start != room_end || child.id != VOID {
            break;
        }
        room_end = child.end;
    }
    let reserved: Vec<u64> = layout
        .children
        .iter()
        .filter(|h| h.id == SEEK_HEAD)
        .map(|h| h.end)
        .collect();
    let room = void_runs(layout)
        .into_iter()
        .filter(|(start, end)| !reserved.contains(start) && *end <= first_cluster)
        .map(|(start, end)| end - start)
        .fold(room_end - old.start, u64::max);
    // The Attachments after this write, as the undo would read them.
    let payload = new.payload();
    let undo_len = split_raw(&payload)
        .zip(parse(ATTACHMENTS, &payload, &open_attachments))
        .and_then(|(raw, node)| {
            let raw: Vec<Node> = raw
                .into_iter()
                .map(|(id, bytes)| Node::Raw {
                    id,
                    bytes: bytes.to_vec(),
                })
                .collect();
            rebuild(&node, &raw, current)
        })
        .map(|node| element(ATTACHMENTS, &node.payload()).len() as u64);
    match undo_len {
        Some(len) if len <= room => Ok(()),
        _ => Err(refuse(
            path,
            "an undo could not put its covers back before the audio, and it has no \
             SeekHead entry to find them by",
        )),
    }
}

/// What an `AttachedFile` says about itself.
struct Attached {
    name: String,
    media_type: String,
    description: String,
    data: Vec<u8>,
}

impl Attached {
    fn of(node: &Node) -> Attached {
        if let Node::Raw { bytes, .. } = node {
            let parsed = payload_of(bytes).and_then(|(id, data)| parse(id, data, &open_nothing));
            return parsed.as_ref().map_or_else(
                || Attached {
                    name: String::new(),
                    media_type: String::new(),
                    description: String::new(),
                    data: Vec::new(),
                },
                Attached::of,
            );
        }
        // The reader keeps the start of a text that is too long, and so
        // does this.
        let limit = usize::try_from(super::MAX_TEXT).unwrap_or(usize::MAX);
        let read = |id| {
            node.leaf_data(id)
                .map(|data| text(&data[..data.len().min(limit)]))
        };
        Attached {
            name: read(FILE_NAME).unwrap_or_default(),
            media_type: read(FILE_MEDIA_TYPE).unwrap_or_default(),
            description: read(FILE_DESCRIPTION).unwrap_or_default(),
            data: node
                .leaf_data(FILE_DATA)
                .map(<[u8]>::to_vec)
                .unwrap_or_default(),
        }
    }

    /// Whether the reader takes it as a picture (#1023).
    fn is_image(&self) -> bool {
        super::Attachment {
            name: String::new(),
            media_type: self.media_type.clone(),
            description: String::new(),
            data_offset: 0,
            data_len: self.data.len() as u64,
        }
        .is_image()
    }

    /// Whether the reader shows it as a cover: a picture it can read.
    fn is_cover(&self) -> bool {
        self.is_image() && self.data.len() as u64 <= MAX_COVER
    }
}

/// The covers the reader would show for these attached files, in order.
fn covers_of(files: &[Attached]) -> Vec<CoverArt> {
    let images: Vec<&Attached> = files.iter().filter(|f| f.is_image()).collect();
    let names: Vec<&str> = images.iter().map(|f| f.name.as_str()).collect();
    let kinds = cover_kinds(&names);
    images
        .iter()
        .zip(kinds)
        .filter(|(file, _)| file.is_cover())
        .map(|(file, kind)| CoverArt {
            mime: plain_mime(&file.media_type),
            data: file.data.clone(),
            kind,
            description: file.description.clone(),
        })
        .collect()
}

fn plain_mime(mime: &str) -> String {
    match mime.to_ascii_lowercase().as_str() {
        "image/jpg" => "image/jpeg".to_string(),
        other => other.to_string(),
    }
}

/// The name a written cover of `kind` gets: the name of its type, and a
/// number when a name of that type is taken, whatever its extension.
fn cover_name(kind: CoverKind, mime: &str, taken: &mut Vec<String>) -> String {
    let stem = match kind {
        CoverKind::Front => "cover",
        CoverKind::Back => "back",
        CoverKind::Media => "media",
        CoverKind::Leaflet => "leaflet",
        CoverKind::Artist => "artist",
        CoverKind::Logo => "logo",
        CoverKind::Icon => "icon",
        CoverKind::Other => "other",
    };
    let extension = if mime == "image/png" { "png" } else { "jpg" };
    let mut number = 1;
    loop {
        let name = if number == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}-{number}.{extension}")
        };
        let stem_of = |name: &str| {
            name.rsplit_once('.')
                .map_or(name, |(stem, _)| stem)
                .to_string()
        };
        if !taken
            .iter()
            .any(|t| stem_of(t).eq_ignore_ascii_case(&stem_of(&name)))
        {
            taken.push(name.clone());
            return name;
        }
        number += 1;
    }
}

/// A random `FileUID` that is not in `taken`. Its top bit is set, so it
/// always takes 8 bytes and an undo can tell its size in advance.
fn new_uid(taken: &mut Vec<u64>) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut counter = 0u64;
    loop {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(counter);
        if let Ok(time) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            hasher.write_u128(time.as_nanos());
        }
        let uid = hasher.finish() | (1 << 63);
        counter += 1;
        if uid != 0 && !taken.contains(&uid) {
            taken.push(uid);
            return uid;
        }
    }
}

fn new_attached_file(cover: &CoverArt, name: String, uid: u64) -> Node {
    let mut children = Vec::new();
    if !cover.description.is_empty() {
        children.push(Node::leaf(FILE_DESCRIPTION, cover.description.as_bytes()));
    }
    children.push(Node::leaf(FILE_NAME, name.into_bytes()));
    children.push(Node::leaf(FILE_MEDIA_TYPE, cover.mime.as_bytes()));
    children.push(Node::leaf(FILE_DATA, cover.data.clone()));
    children.push(Node::leaf(FILE_UID, uint_bytes(uid)));
    Node::Master {
        id: ATTACHED_FILE,
        children,
    }
}

/// Replace the covers of the Matroska file at `path` with `covers`. Other
/// attachments stay as they are; an `Attachments` element left with no
/// attached file goes.
pub fn write_covers(path: &Path, covers: &[CoverArt]) -> Result<(), TagIoError> {
    put_covers(path, covers, false)
}

/// Give the Matroska file at `path` back the covers it had before a cover
/// write, for an undo. A cover write made sure that this fits.
pub fn restore_covers(path: &Path, covers: &[CoverArt]) -> Result<(), TagIoError> {
    put_covers(path, covers, true)
}

fn put_covers(path: &Path, covers: &[CoverArt], undo: bool) -> Result<(), TagIoError> {
    let wanted: Vec<CoverArt> = covers
        .iter()
        .map(|cover| CoverArt {
            mime: plain_mime(&cover.mime),
            ..cover.clone()
        })
        .collect();
    if let Some(other) = wanted
        .iter()
        .find(|cover| !matches!(cover.mime.as_str(), "image/jpeg" | "image/png"))
    {
        return Err(refuse(
            path,
            &format!("it holds only JPEG and PNG covers, not {}", other.mime),
        ));
    }
    let (layout, _) = checked(path)?;
    if layout.find(ATTACHMENTS).len() > 1 {
        return Err(refuse(path, "it holds more than one Attachments element"));
    }
    // The attachments as parsed, and each one as the file holds it: an
    // attachment that stays keeps its bytes.
    let (old, raw) = match layout.find(ATTACHMENTS).first() {
        Some(header) => {
            let bytes = element_bytes(path, header)?;
            let damaged = || refuse(path, "its attachments are damaged");
            let (_, payload) = payload_of(&bytes).ok_or_else(damaged)?;
            let node = parse(ATTACHMENTS, payload, &open_attachments).ok_or_else(damaged)?;
            let raw: Vec<Node> = split_raw(payload)
                .ok_or_else(damaged)?
                .into_iter()
                .map(|(id, bytes)| Node::Raw {
                    id,
                    bytes: bytes.to_vec(),
                })
                .collect();
            (node, raw)
        }
        None => (
            Node::Master {
                id: ATTACHMENTS,
                children: Vec::new(),
            },
            Vec::new(),
        ),
    };
    let current = covers_of(&attached_files(&old));
    if current == wanted {
        return Ok(());
    }
    let new = rebuild(&old, &raw, &wanted).ok_or_else(|| {
        refuse(
            path,
            "its covers cannot read back as entered: it holds one front cover, and \
             each picture is a JPEG or PNG of 64 MiB or less",
        )
    })?;
    if !undo {
        undo_fits(path, &layout, &new, &current)?;
    }
    let element = new
        .children()
        .iter()
        .any(|c| c.id() == ATTACHED_FILE)
        .then(|| new.payload());
    if element.is_none() && layout.find(ATTACHMENTS).is_empty() {
        return Ok(());
    }
    match apply(
        path,
        Change {
            element: Some((ATTACHMENTS, element)),
            title: None,
            restoring: false,
        },
    )? {
        Ok(()) => Ok(()),
        Err(TitleDoesNotFit) => Err(refuse(path, "its Info has no room")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_voids_take_exactly_their_room() {
        assert_eq!(size_bytes(5, 1), Some(vec![0x85]));
        assert_eq!(size_bytes(127, 1), None);
        assert_eq!(size_bytes(127, 2), Some(vec![0x40, 0x7F]));
        for len in 2..300u64 {
            let bytes = void(len).unwrap();
            assert_eq!(bytes.len() as u64, len);
            assert_eq!(split(&bytes).unwrap()[0].0, VOID);
        }
        // A two-byte ID, a size byte and three bytes: six at the least.
        for room in 6..40u64 {
            let bytes = fit(TITLE, b"abc", room).unwrap();
            assert_eq!(bytes.len() as u64, room);
            let parts = split(&bytes).unwrap();
            assert_eq!(parts[0], (TITLE, &b"abc"[..]));
        }
        assert!(fit(TITLE, b"abc", 5).is_none());
    }

    #[test]
    fn crc32_is_the_zlib_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
