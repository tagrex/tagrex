//! The check a Matroska file passes before the player reads it (#1026).
//!
//! The Matroska reader of the player allocates what the file states before
//! it reads it: the data of an element at the size its header states, and a
//! frame of a laced block at the size its lacing states. A damaged file can
//! state sizes of exabytes, and an allocation that large closes the app
//! (#956).
//!
//! This walk goes over the file as the reader does, and refuses it unless
//! every size it meets fits: an element in its parent and in the file, the
//! frames of a block in the block, the Vorbis headers of a track in its codec
//! data. The reader also jumps to the positions that the `SeekHead` and the
//! `Cues` of the file state; each of them must be the start of an element of
//! the segment. Then no read of the reader asks for more than the file holds.
//!
//! The reader does not keep to the elements' bounds as this walk does: it
//! reads a master of no size as one of unknown size, on past its end. That
//! does not take it anywhere unchecked. From the start of an element it goes
//! to the start of its data, for a master, or past its end, and both are the
//! start of an element this walk checked, or the end of the file.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const CODEC_DELAY: u32 = 0x56AA;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const CLUSTER: u32 = 0x1F43_B675;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK: u32 = 0xA1;
const CUES: u32 = 0x1C53_BB6B;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const ATTACHMENTS: u32 = 0x1941_A469;
const CHAPTERS: u32 = 0x1043_A770;
const TAGS: u32 = 0x1254_C367;

/// The master elements of the reader. It reads the children of each of them,
/// wherever it meets one.
const MASTERS: [u32; 30] = [
    EBML,
    SEGMENT,
    SEEK_HEAD,
    SEEK,
    INFO,
    CLUSTER,
    0xA0,   // BlockGroup
    0x75A1, // BlockAdditions
    0xA6,   // BlockMore
    TRACKS,
    TRACK_ENTRY,
    0xE0,   // Video
    0xE1,   // Audio
    0x6D80, // ContentEncodings
    0x6240, // ContentEncoding
    0x5035, // ContentEncryption
    0x47E7, // ContentEncAesSettings
    0x55B0, // Colour
    0x55D0, // MasteringMetadata
    CUES,
    0xBB, // CuePoint
    0xB7, // CueTrackPositions
    CHAPTERS,
    0x45B9, // EditionEntry
    0xB6,   // ChapterAtom
    0x80,   // ChapterDisplay
    TAGS,
    0x7373, // Tag
    0x63C0, // Targets
    0x67C8, // SimpleTag
];

/// The elements of the segment level. One of them ends a Cluster whose size
/// is unknown.
const SEGMENT_LEVEL: [u32; 8] = [
    SEEK_HEAD,
    INFO,
    CLUSTER,
    TRACKS,
    CUES,
    ATTACHMENTS,
    CHAPTERS,
    TAGS,
];

/// The SeekHead entries the reader follows.
const SOUGHT: [u32; 4] = [TRACKS, INFO, TAGS, CUES];

/// More elements than any real file has: a ten-hour file has about a
/// million. The walk stops there instead of running for minutes.
const MAX_ELEMENTS: u64 = 20_000_000;
/// The most elements of the segment level, and the most positions to jump
/// to, that the walk keeps.
const MAX_POSITIONS: usize = 1 << 20;
/// How deep masters may sit inside masters.
const MAX_DEPTH: usize = 64;
/// The bytes of a laced block read first for its lacing. Most lacings are a
/// few bytes long; a longer one is read whole.
const LACING_HEAD: u64 = 64 * 1024;

const DAMAGED: &str = "the file is damaged: an element of its Matroska structure does not read";
const PAST: &str = "the file is damaged: an element runs past what holds it";

/// One element as found in the file.
#[derive(Clone, Copy)]
struct Element {
    id: u32,
    start: u64,
    data: u64,
    end: u64,
    /// Whether its size is unknown. It then ends where its parent ends.
    open: bool,
}

struct Walk {
    file: BufReader<File>,
    /// Where the next read starts, when known. A move relative to it keeps
    /// what the buffer holds.
    at: Option<u64>,
    elements: u64,
    /// Where the data of the segment starts: the positions in its SeekHead
    /// and Cues count from there.
    segment_data: u64,
    /// The starts of the elements of the segment, in file order.
    starts: Vec<u64>,
    /// The positions the reader may jump to.
    targets: Vec<u64>,
    /// The size of the largest block.
    largest_block: u64,
    /// The codec delay of each track that states one, in nanoseconds.
    delays: Vec<(u64, u64)>,
}

/// What the reader needs to know about a file that it does not read itself.
pub(crate) struct Checked {
    /// The size of the largest block.
    pub(crate) largest_block: u64,
    /// The codec delay of each track that states one, by track number, in
    /// nanoseconds: the time its blocks' timestamps count before its first
    /// sample.
    pub(crate) delays: Vec<(u64, u64)>,
}

/// Check the Matroska file at `path` before the player reads it. The error
/// says why it is refused.
pub(crate) fn check(path: &Path) -> Result<Checked, String> {
    let file = File::open(path).map_err(|err| err.to_string())?;
    let len = file.metadata().map_err(|err| err.to_string())?.len();
    let mut walk = Walk {
        file: BufReader::with_capacity(512, file),
        at: None,
        elements: 0,
        segment_data: 0,
        starts: Vec::new(),
        targets: Vec::new(),
        largest_block: 0,
        delays: Vec::new(),
    };
    walk.file(len).map_err(str::to_string)?;
    Ok(Checked {
        largest_block: walk.largest_block,
        delays: walk.delays,
    })
}

impl Walk {
    fn file(&mut self, len: u64) -> Result<(), &'static str> {
        let ebml = self.element(0, len)?;
        if ebml.id != EBML || ebml.open {
            return Err("it is not a Matroska file");
        }
        self.master(&ebml, 0)?;
        if ebml.end >= len {
            return Err("the file is damaged: it has no segment");
        }
        let segment = self.element(ebml.end, len)?;
        if segment.id != SEGMENT {
            return Err("the file is damaged: it has no segment");
        }
        self.segment_data = segment.data;
        self.segment(&segment)?;
        // The reader goes on past the segment, to the end of the file.
        let mut pos = segment.end;
        while pos < len {
            let element = self.element(pos, len)?;
            self.inside(&element, 1)?;
            pos = element.end;
        }
        let starts = &self.starts;
        if self
            .targets
            .iter()
            .any(|target| starts.binary_search(target).is_err())
        {
            return Err("the file is damaged: its index points into the middle of an element");
        }
        Ok(())
    }

    fn read_at(&mut self, pos: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let delta = self
            .at
            .and_then(|at| i64::try_from(i128::from(pos) - i128::from(at)).ok());
        let moved = match delta {
            Some(delta) => self.file.seek_relative(delta),
            None => self.file.seek(SeekFrom::Start(pos)).map(|_| ()),
        };
        self.at = None;
        moved
            .and_then(|()| self.file.read_exact(buf))
            .map_err(|_| DAMAGED)?;
        self.at = Some(pos + buf.len() as u64);
        Ok(())
    }

    /// The element whose header starts at `pos`, inside a parent that ends
    /// at `end`.
    fn element(&mut self, pos: u64, end: u64) -> Result<Element, &'static str> {
        self.elements += 1;
        if self.elements > MAX_ELEMENTS {
            return Err("the file has more Matroska elements than the player reads");
        }
        let mut buf = [0u8; 12];
        let want = usize::try_from(end.saturating_sub(pos).min(12)).unwrap_or(12);
        self.read_at(pos, &mut buf[..want])?;
        let (id, id_len) = read_id(&buf[..want]).ok_or(DAMAGED)?;
        let (mut size, size_len) = read_size(&buf[id_len..want]).ok_or(DAMAGED)?;
        // The reader does not use the size of the segment: it reads on to
        // the end of the file. So a segment of unknown size passes in any
        // length of its size field, as RFC 8794 writes it (#1032).
        if id == SEGMENT && size == Some(u64::MAX >> (64 - 7 * size_len)) {
            size = None;
        }
        let data = pos + (id_len + size_len) as u64;
        let (element_end, open) = match size {
            Some(size) => (
                data.checked_add(size)
                    .filter(|element_end| *element_end <= end)
                    .ok_or(PAST)?,
                false,
            ),
            None => (end, true),
        };
        Ok(Element {
            id,
            start: pos,
            data,
            end: element_end,
            open,
        })
    }

    /// The segment: its elements, the SeekHeads the reader follows, and the
    /// Cues it may seek by.
    fn segment(&mut self, segment: &Element) -> Result<(), &'static str> {
        let mut pos = segment.data;
        let mut cluster_seen = false;
        while pos < segment.end {
            let mut child = self.element(pos, segment.end)?;
            if child.open && child.id == CLUSTER {
                child.end = self.open_cluster_end(&child, segment.end)?;
                child.open = false;
            }
            if self.starts.len() >= MAX_POSITIONS {
                return Err("the file has more Matroska elements than the player reads");
            }
            self.starts.push(child.start);
            self.inside(&child, 1)?;
            match child.id {
                // The reader reads the SeekHeads before the first Cluster.
                SEEK_HEAD if !cluster_seen => self.positions(&child, SEEK_HEAD)?,
                CUES => self.positions(&child, CUES)?,
                CLUSTER => cluster_seen = true,
                _ => {}
            }
            pos = child.end;
        }
        Ok(())
    }

    /// Where a Cluster of unknown size ends: at the next element of the
    /// segment level, or with the segment.
    fn open_cluster_end(&mut self, cluster: &Element, end: u64) -> Result<u64, &'static str> {
        let mut pos = cluster.data;
        while pos < end {
            let child = self.element(pos, end)?;
            if SEGMENT_LEVEL.contains(&child.id) {
                return Ok(pos);
            }
            if child.open {
                return Err(DAMAGED);
            }
            pos = child.end;
        }
        Ok(end)
    }

    /// Check an element that sits inside a master, and what it holds.
    fn inside(&mut self, element: &Element, depth: usize) -> Result<(), &'static str> {
        if element.open {
            return Err("the file is damaged: an element of unknown size sits where the player cannot end it");
        }
        if MASTERS.contains(&element.id) {
            self.master(element, depth + 1)?;
        } else if element.id == SIMPLE_BLOCK || element.id == BLOCK {
            self.block(element)?;
        }
        Ok(())
    }

    /// The children of the master `parent`, and theirs.
    fn master(&mut self, parent: &Element, depth: usize) -> Result<(), &'static str> {
        if depth > MAX_DEPTH {
            return Err("the file is damaged: its Matroska elements sit too deep");
        }
        let mut pos = parent.data;
        let mut codec = None;
        let mut private = None;
        let mut number = None;
        let mut delay = None;
        while pos < parent.end {
            let child = self.element(pos, parent.end)?;
            self.inside(&child, depth)?;
            if parent.id == TRACK_ENTRY {
                match child.id {
                    CODEC_ID => codec = Some(self.bytes(&child, 64)?),
                    CODEC_PRIVATE => private = Some(child),
                    // The reader does not read the codec delay: one it
                    // could not read either is passed over.
                    TRACK_NUMBER => number = self.uint(&child).ok(),
                    CODEC_DELAY => delay = self.uint(&child).ok(),
                    _ => {}
                }
            }
            pos = child.end;
        }
        if let (Some(codec), Some(private)) = (codec, private) {
            self.codec_private(&codec, &private)?;
        }
        if let (Some(number), Some(delay)) = (number, delay) {
            if self.delays.len() < MAX_POSITIONS {
                self.delays.push((number, delay));
            }
        }
        Ok(())
    }

    fn bytes(&mut self, element: &Element, limit: u64) -> Result<Vec<u8>, &'static str> {
        let len = (element.end - element.data).min(limit);
        let mut data = vec![0u8; usize::try_from(len).map_err(|_| DAMAGED)?];
        self.read_at(element.data, &mut data)?;
        Ok(data)
    }

    /// An unsigned integer as the reader reads it: at most 8 bytes.
    fn uint(&mut self, element: &Element) -> Result<u64, &'static str> {
        if element.end - element.data > 8 {
            return Err(DAMAGED);
        }
        let bytes = self.bytes(element, 8)?;
        Ok(bytes.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b)))
    }

    /// The positions a SeekHead or the Cues state, as positions in the file.
    fn positions(&mut self, element: &Element, kind: u32) -> Result<(), &'static str> {
        let mut pos = element.data;
        while pos < element.end {
            let child = self.element(pos, element.end)?;
            pos = child.end;
            if kind == SEEK_HEAD && child.id == SEEK {
                // The reader takes the last ID and the last position of a Seek.
                let mut id = None;
                let mut position = None;
                let mut at = child.data;
                while at < child.end {
                    let field = self.element(at, child.end)?;
                    match field.id {
                        SEEK_ID => id = Some(self.uint(&field)?),
                        SEEK_POSITION => position = Some(self.uint(&field)?),
                        _ => {}
                    }
                    at = field.end;
                }
                if let (Some(id), Some(position)) = (id, position) {
                    // The reader keeps the low 32 bits of the ID.
                    if SOUGHT.contains(&(id as u32)) {
                        self.target(position)?;
                    }
                }
            } else if kind == CUES {
                self.cue_positions(&child)?;
            }
        }
        Ok(())
    }

    /// Every CueClusterPosition inside `element`.
    fn cue_positions(&mut self, element: &Element) -> Result<(), &'static str> {
        if element.id == CUE_CLUSTER_POSITION {
            let position = self.uint(element)?;
            return self.target(position);
        }
        if !MASTERS.contains(&element.id) {
            return Ok(());
        }
        let mut pos = element.data;
        while pos < element.end {
            let child = self.element(pos, element.end)?;
            self.cue_positions(&child)?;
            pos = child.end;
        }
        Ok(())
    }

    fn target(&mut self, position: u64) -> Result<(), &'static str> {
        if self.targets.len() >= MAX_POSITIONS {
            return Err("the file has more Matroska elements than the player reads");
        }
        let target = self
            .segment_data
            .checked_add(position)
            .ok_or("the file is damaged: its index points past its end")?;
        self.targets.push(target);
        Ok(())
    }

    /// The codec data of a track: the reader splits the Vorbis headers by
    /// the sizes it states, and looks for the FLAC stream information.
    fn codec_private(&mut self, codec: &[u8], private: &Element) -> Result<(), &'static str> {
        // The reader takes the ID up to its first zero byte.
        let codec = codec.split(|b| *b == 0).next().unwrap_or(codec);
        match codec {
            b"A_VORBIS" => {
                let data = self.bytes(private, private.end - private.data)?;
                let count = usize::from(*data.first().ok_or(DAMAGED)?);
                let mut at = 1;
                let mut total = 0u64;
                for _ in 0..count {
                    total += xiph_size(&data, &mut at).ok_or(DAMAGED)?;
                }
                if total > (data.len() - at) as u64 {
                    return Err(
                        "the file is damaged: its Vorbis headers state more than they hold",
                    );
                }
            }
            b"A_FLAC" => {
                // Past a first block that is not the stream information, the
                // reader skips the same block again and again, forever when
                // it is empty.
                let head = self.bytes(private, 5)?;
                if head.len() == 5 && head.starts_with(b"fLaC") && head[4] & 0x7F != 0 {
                    return Err("the file is damaged: its FLAC track does not start with the stream information");
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A block: the frames its lacing states fit in it.
    fn block(&mut self, block: &Element) -> Result<(), &'static str> {
        let len = block.end - block.data;
        self.largest_block = self.largest_block.max(len);
        let head = self.bytes(block, LACING_HEAD)?;
        let lacing = match lacing(&head, len) {
            Lacing::Short if (head.len() as u64) < len => lacing(&self.bytes(block, len)?, len),
            lacing => lacing,
        };
        match lacing {
            Lacing::Fits => Ok(()),
            Lacing::TooLarge => {
                Err("the file is damaged: a block states frames larger than itself")
            }
            Lacing::Short => Err(DAMAGED),
        }
    }
}

enum Lacing {
    Fits,
    TooLarge,
    /// The data ends before the lacing does.
    Short,
}

/// Whether the frames that the lacing of a block states fit in it. `data` is
/// the block, or its start; the block is `len` bytes long.
fn lacing(data: &[u8], len: u64) -> Lacing {
    // The track number, a 16-bit timestamp, the flags.
    let Some((_, track_len)) = vint(data) else {
        return Lacing::Short;
    };
    let Some(flags) = data.get(track_len + 2) else {
        return Lacing::Short;
    };
    let mut at = track_len + 3;
    let kind = (flags >> 1) & 3;
    // No lacing, or frames that share the rest of the block evenly.
    if kind == 0 || kind == 2 {
        return Lacing::Fits;
    }
    let Some(stored) = data.get(at).map(|count| usize::from(*count)) else {
        return Lacing::Short;
    };
    at += 1;
    let mut total: i128 = 0;
    let mut last: i128 = 0;
    for index in 0..stored {
        let size = if kind == 1 {
            match xiph_size(data, &mut at) {
                Some(size) => i128::from(size),
                None => return Lacing::Short,
            }
        } else {
            let Some((value, used)) = data.get(at..).and_then(vint) else {
                return Lacing::Short;
            };
            at += used;
            if index == 0 {
                i128::from(value)
            } else {
                // A signed difference to the size before, as the reader
                // takes it: the value as a signed number, less half its range.
                let half = (1i128 << (7 * used - 1)) - 1;
                last + i128::from(value as i64) - half
            }
        };
        if size < 0 {
            return Lacing::TooLarge;
        }
        last = size;
        total += size;
        if total > i128::from(len) {
            return Lacing::TooLarge;
        }
    }
    if total > i128::from(len) - at as i128 {
        return Lacing::TooLarge;
    }
    Lacing::Fits
}

/// A Xiph lacing size at `at`: a run of 255s and the byte that ends it.
fn xiph_size(data: &[u8], at: &mut usize) -> Option<u64> {
    let mut size = 0u64;
    loop {
        let byte = *data.get(*at)?;
        *at += 1;
        size += u64::from(byte);
        if byte != 255 {
            return Some(size);
        }
    }
}

/// An element ID at the start of `data`, with its length. The reader takes
/// a first byte below 0x10 for damage and looks for the next element, which
/// this walk cannot follow.
fn read_id(data: &[u8]) -> Option<(u32, usize)> {
    let first = *data.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return None;
    }
    let bytes = data.get(..len)?;
    Some((bytes.iter().fold(0, |id, b| (id << 8) | u32::from(*b)), len))
}

/// An element size at the start of `data`, with its length. `None` inside
/// for the unknown size, which the reader knows only in its one-byte form:
/// it reads a longer one as a size of all ones. Only the segment's is taken
/// as unknown in any form (#1032), in `Walk::element`.
fn read_size(data: &[u8]) -> Option<(Option<u64>, usize)> {
    if *data.first()? == 0xFF {
        return Some((None, 1));
    }
    vint(data).map(|(size, len)| (Some(size), len))
}

/// A variable-size integer as the reader reads it, with its length: a first
/// byte of 0xFF is the largest value. `None` for a first byte of zero, which
/// the reader cannot read.
fn vint(data: &[u8]) -> Option<(u64, usize)> {
    let first = *data.first()?;
    if first == 0xFF {
        return Some((u64::MAX, 1));
    }
    let width = first.leading_zeros() as usize;
    if width > 7 {
        return None;
    }
    let bytes = data.get(..=width)?;
    let value = bytes[1..]
        .iter()
        .fold(u64::from(first) ^ (1 << (7 - width)), |n, b| {
            (n << 8) | u64::from(*b)
        });
    Some((value, width + 1))
}
