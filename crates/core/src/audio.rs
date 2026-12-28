//! Where the audio is in a file, apart from its tags.
//!
//! An undo has to know if the file at a path is the file of its batch, or a
//! different one that was saved there (#1082, #1083). Tags say nothing about it:
//! another program can edit them, and two files can have equal ones. The audio
//! stays the same through every edit of the tags, so it is what is compared.
//!
//! The container is told by the bytes of the file, not by its name. Everything that a
//! tag editor may change is left out: tag blocks at both ends, metadata blocks and
//! chunks, and the numbers and checksums that a container keeps around the audio.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Result, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

/// How much of a file is read at once.
const READ_BYTES: u64 = 256 * 1024;

/// A fingerprint of the audio of the file at `path`, or `None` when no audio is
/// found in it. All of the audio is read, so take it right after a write of the file:
/// the write has read the file as a whole, and the system still holds it in memory.
pub(crate) fn digest(path: &Path) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    let Some(mut audio) = Audio::open(path)? else {
        return Ok(None);
    };
    let mut hasher = Sha256::new();
    hasher.update(audio.format.as_bytes());
    hasher.update([0]);
    let mut at = 0;
    while at < audio.len {
        hasher.update(audio.read(at, READ_BYTES)?);
        at += READ_BYTES;
    }
    let digest = hasher.finalize();
    Ok(Some(
        digest.iter().map(|byte| format!("{byte:02x}")).collect(),
    ))
}

/// Whether two files hold the same audio, all of it compared. Files in which no audio
/// is found are compared as a whole.
pub(crate) fn is_same(a: &Path, b: &Path) -> Result<bool> {
    let (mut a, mut b) = match (Audio::open(a)?, Audio::open(b)?) {
        (Some(a), Some(b)) => (a, b),
        _ => (Audio::whole(a)?, Audio::whole(b)?),
    };
    if a.format != b.format || a.len != b.len {
        return Ok(false);
    }
    let mut at = 0;
    while at < a.len {
        if a.read(at, READ_BYTES)? != b.read(at, READ_BYTES)? {
            return Ok(false);
        }
        at += READ_BYTES;
    }
    Ok(true)
}

/// The audio of an open file: the parts of the file that hold it, read as one piece.
struct Audio {
    file: File,
    /// Two formats can hold the same bytes, and are not the same audio.
    format: &'static str,
    /// Each part with the place of its first byte in the audio. None is empty.
    parts: Vec<(u64, Range<u64>)>,
    len: u64,
}

impl Audio {
    /// The audio of the file at `path`, or `None` when there is none, or the file is
    /// too damaged to tell where it is.
    fn open(path: &Path) -> Result<Option<Self>> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut source = Source {
            file: BufReader::new(file),
            len,
        };
        let found = match find(&mut source, path) {
            Ok(found) => found,
            // A structure that runs past the end of the file.
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => None,
            Err(error) => return Err(error),
        };
        let (format, parts) = found.unwrap_or_default();
        let audio = Self::of(source.file.into_inner(), format, parts);
        Ok(Some(audio).filter(|audio| audio.len > 0))
    }

    fn whole(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self::of(file, "", one(0..len)))
    }

    fn of(file: File, format: &'static str, ranges: Vec<Range<u64>>) -> Self {
        let mut len = 0;
        let mut parts = Vec::with_capacity(ranges.len());
        for range in ranges.into_iter().filter(|range| !range.is_empty()) {
            let size = range.end - range.start;
            parts.push((len, range));
            len += size;
        }
        Self {
            file,
            format,
            parts,
            len,
        }
    }

    /// Up to `len` bytes of the audio from `at` on, fewer at its end.
    fn read(&mut self, at: u64, len: u64) -> Result<Vec<u8>> {
        let end = at.saturating_add(len).min(self.len);
        let mut bytes = Vec::new();
        let mut at = at;
        let mut part = self.parts.partition_point(|(from, _)| *from <= at);
        part = part.saturating_sub(1);
        while at < end {
            let (from, range) = &self.parts[part];
            let start = range.start + (at - from);
            let take = (range.end - start).min(end - at);
            self.file.seek(SeekFrom::Start(start))?;
            let read = (&mut self.file).take(take).read_to_end(&mut bytes)?;
            if (read as u64) < take {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            at += take;
            part += 1;
        }
        Ok(bytes)
    }
}

/// An open file that [`find`] looks through.
struct Source {
    file: BufReader<File>,
    len: u64,
}

impl Source {
    /// The `N` bytes at `at`. A file that ends before them gives `UnexpectedEof`.
    fn bytes<const N: usize>(&mut self, at: u64) -> Result<[u8; N]> {
        let mut bytes = [0u8; N];
        self.seek(at)?;
        self.file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn holds(&mut self, at: u64, bytes: &[u8]) -> Result<bool> {
        if at.saturating_add(bytes.len() as u64) > self.len {
            return Ok(false);
        }
        self.seek(at)?;
        let mut found = vec![0u8; bytes.len()];
        self.file.read_exact(&mut found)?;
        Ok(found == bytes)
    }

    /// Keep what is in the buffer: the structures are read in small steps forward.
    fn seek(&mut self, to: u64) -> Result<()> {
        let now = self.file.stream_position()?;
        match i64::try_from(i128::from(to) - i128::from(now)) {
            Ok(step) => self.file.seek_relative(step),
            Err(_) => self.file.seek(SeekFrom::Start(to)).map(|_| ()),
        }
    }
}

/// The name of the format and the parts of the file that hold the audio.
type Found = Result<Option<(&'static str, Vec<Range<u64>>)>>;

fn find(source: &mut Source, path: &Path) -> Found {
    let start = after_leading_tags(source)?;
    let magic: [u8; 12] = source.bytes(start)?;
    match &magic {
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E']
        | [b'R' | b'B', b'F' | b'W', b'6', b'4', _, _, _, _, b'W', b'A', b'V', b'E'] => Ok(Some((
            "wave",
            chunks(source, start, b"data", u32::from_le_bytes)?,
        ))),
        [b'F', b'O', b'R', b'M', _, _, _, _, b'A', b'I', b'F', b'F' | b'C'] => Ok(Some((
            "aiff",
            chunks(source, start, b"SSND", u32::from_be_bytes)?,
        ))),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => mp4(source, start),
        [b'O', b'g', b'g', b'S', ..] => ogg(source, start),
        [0x1A, 0x45, 0xDF, 0xA3, ..] => {
            let found = crate::matroska::audio_ranges(path)?;
            Ok(found.map(|found| ("matroska", found)))
        }
        [b'f', b'L', b'a', b'C', ..] => {
            let from = after_flac_metadata(source, start)?;
            let end = before_trailing_tags(source, from)?;
            Ok(Some(("flac", one(from..end))))
        }
        // The formats that are nothing but audio between tags: MP3, AAC, Musepack,
        // Monkey's Audio, WavPack.
        _ => {
            let end = before_trailing_tags(source, start)?;
            Ok(Some(("frames", one(start..end))))
        }
    }
}

/// Where the file goes on after the ID3v2 and APE tags at its start, and the zero
/// bytes that some programs leave after them. These bytes stay when a program removes
/// the tag, so they never count, also with no tag before them. An MP4 file starts with
/// zero bytes of its own, in the size of its first atom.
fn after_leading_tags(source: &mut Source) -> Result<u64> {
    let mut at = 0;
    loop {
        if source.holds(at, b"ID3")? {
            let header: [u8; 10] = source.bytes(at)?;
            if header[3] == 0xFF || header[6..].iter().any(|byte| *byte >= 0x80) {
                return Ok(at);
            }
            let size = header[6..]
                .iter()
                .fold(0u64, |size, byte| (size << 7) | u64::from(*byte));
            let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
            at += 10 + size + footer;
        } else if source.holds(at, b"APETAGEX")? {
            let header: [u8; 16] = source.bytes(at)?;
            at += 32 + u64::from(le32(&header[12..]));
        } else {
            let from = after_zero_bytes(source, at)?;
            // The size of the first atom has up to three of them.
            for start in from.saturating_sub(3).max(at)..from {
                if source.holds(start + 4, b"ftyp")? {
                    return Ok(start);
                }
            }
            if from == at || from == source.len {
                return Ok(from);
            }
            at = from;
        }
    }
}

/// The first byte from `at` on that is not zero, or the end of the file.
fn after_zero_bytes(source: &mut Source, mut at: u64) -> Result<u64> {
    source.seek(at)?;
    let mut bytes = vec![0; 64 * 1024];
    loop {
        let read = source.file.read(&mut bytes)?;
        if read == 0 {
            return Ok(at);
        }
        if let Some(first) = bytes[..read].iter().position(|byte| *byte != 0) {
            return Ok(at + first as u64);
        }
        at += read as u64;
    }
}

/// Where the ID3v1, APE and Lyrics3 tags at the end of the file start, in any order
/// and number, but not before `start`.
fn before_trailing_tags(source: &mut Source, start: u64) -> Result<u64> {
    let mut end = source.len;
    // How far before `end` the bytes are, while they are in the audio part.
    let back = |end: u64, size: u64| end.checked_sub(size).filter(|at| *at >= start);
    loop {
        // An APE tag first: the last bytes of one can look like an ID3v1 tag (#614).
        if let Some(footer) = back(end, 32) {
            if source.holds(footer, b"APETAGEX")? {
                let footer: [u8; 32] = source.bytes(footer)?;
                let header = if footer[23] & 0x80 != 0 { 32 } else { 0 };
                let size = u64::from(le32(&footer[12..])).max(32) + header;
                if let Some(at) = back(end, size) {
                    end = at;
                    continue;
                }
            }
        }
        if let Some(at) = back(end, 128) {
            if source.holds(at, b"TAG")? {
                end = at;
                if let Some(at) = back(end, 227) {
                    if source.holds(at, b"TAG+")? {
                        end = at;
                    }
                }
                continue;
            }
        }
        if let Some(at) = before_lyrics3(source, start, end)? {
            end = at;
            continue;
        }
        return Ok(end);
    }
}

/// The start of a Lyrics3 block that ends at `end`.
fn before_lyrics3(source: &mut Source, start: u64, end: u64) -> Result<Option<u64>> {
    const BEGIN: &[u8] = b"LYRICSBEGIN";
    let Some(marker) = end.checked_sub(9).filter(|at| *at >= start) else {
        return Ok(None);
    };
    if source.holds(marker, b"LYRICS200")? {
        let Some(size_at) = marker.checked_sub(6) else {
            return Ok(None);
        };
        let digits: [u8; 6] = source.bytes(size_at)?;
        let size = std::str::from_utf8(&digits).ok();
        let at = size
            .and_then(|size| size.parse::<u64>().ok())
            .and_then(|size| size_at.checked_sub(size))
            .filter(|at| *at >= start);
        return match at {
            Some(at) if source.holds(at, BEGIN)? => Ok(Some(at)),
            _ => Ok(None),
        };
    }
    if source.holds(marker, b"LYRICSEND")? {
        // The first version has no size, but a limit of 5100 characters.
        let from = marker.saturating_sub(5100 + BEGIN.len() as u64).max(start);
        source.seek(from)?;
        let mut text = Vec::new();
        (&mut source.file)
            .take(marker - from)
            .read_to_end(&mut text)?;
        let found = text.windows(BEGIN.len()).rposition(|part| part == BEGIN);
        return Ok(found.map(|at| from + at as u64));
    }
    Ok(None)
}

fn after_flac_metadata(source: &mut Source, start: u64) -> Result<u64> {
    let mut at = start + 4;
    loop {
        let header: [u8; 4] = source.bytes(at)?;
        let size = u32::from_be_bytes([0, header[1], header[2], header[3]]);
        at += 4 + u64::from(size);
        if header[0] & 0x80 != 0 {
            return Ok(at);
        }
    }
}

/// The body of every chunk `wanted` of a RIFF or IFF file.
fn chunks(
    source: &mut Source,
    start: u64,
    wanted: &[u8],
    size_of: fn([u8; 4]) -> u32,
) -> Result<Vec<Range<u64>>> {
    let mut found = Vec::new();
    // The size of the audio in a file over 4 GB, where the chunk cannot state it.
    let mut large = None;
    let mut at = start + 12;
    while at.saturating_add(8) <= source.len {
        let header: [u8; 8] = source.bytes(at)?;
        let (id, size) = header.split_at(4);
        let stated = size_of([size[0], size[1], size[2], size[3]]);
        let from = at + 8;
        if id == b"ds64" {
            let sizes: [u8; 16] = source.bytes(from)?;
            large = sizes[8..].try_into().ok().map(u64::from_le_bytes);
        }
        let mut size = u64::from(stated);
        if id == wanted {
            if stated == u32::MAX {
                size = large.unwrap_or(size);
            }
            // A recorder that was stopped states a size past the end of the file.
            found.push(from..from.saturating_add(size).min(source.len));
        }
        at = from.saturating_add(size).saturating_add(size % 2);
    }
    Ok(found)
}

/// The body of every media data atom.
fn mp4(source: &mut Source, start: u64) -> Found {
    let mut found = Vec::new();
    let mut at = start;
    while at.saturating_add(8) <= source.len {
        let header: [u8; 8] = source.bytes(at)?;
        let stated = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let (head, size) = match stated {
            0 => (8, source.len - at),
            1 => (16, u64::from_be_bytes(source.bytes(at + 8)?)),
            size => (8, u64::from(size)),
        };
        if size < head {
            return Ok(None);
        }
        let end = at.saturating_add(size).min(source.len);
        if header[4..] == *b"mdat" {
            found.push(at + head..end);
        }
        at = end;
    }
    Ok(Some(("mp4", found)))
}

/// The packets of an Ogg stream after its header packets. A longer comment packet
/// takes more pages, so the pages after it get other numbers and checksums, but keep
/// what they hold.
fn ogg(source: &mut Source, start: u64) -> Found {
    let mut found = Vec::new();
    let mut format = "";
    // How many header packets each stream in the file still has.
    let mut headers: HashMap<[u8; 4], u32> = HashMap::new();
    let mut at = start;
    while source.holds(at, b"OggS")? {
        let page: [u8; 27] = source.bytes(at)?;
        let serial = [page[14], page[15], page[16], page[17]];
        let mut sizes = vec![0u8; usize::from(page[26])];
        source.seek(at + 27)?;
        source.file.read_exact(&mut sizes)?;
        let body = at + 27 + sizes.len() as u64;
        let end = body + sizes.iter().map(|size| u64::from(*size)).sum::<u64>();
        if end > source.len {
            return Ok(None);
        }
        // The first page of a stream.
        if page[5] & 2 != 0 {
            let Some((codec, count)) = ogg_headers(source, body)? else {
                return Ok(None);
            };
            format = codec;
            headers.insert(serial, count);
        }
        let Some(left) = headers.get_mut(&serial) else {
            return Ok(None);
        };
        let mut from = body;
        for size in &sizes {
            if *left == 0 {
                break;
            }
            from += u64::from(*size);
            if *size < 255 {
                *left -= 1;
            }
        }
        if *left == 0 {
            found.push(from..end);
        }
        at = end;
    }
    // Bytes after the last page are not audio. With a page after them the file is
    // damaged.
    let mut rest = Vec::new();
    source.seek(at)?;
    source.file.read_to_end(&mut rest)?;
    let damaged = rest.windows(4).any(|bytes| bytes == b"OggS");
    Ok((!damaged).then_some((format, found)))
}

/// The codec of a stream whose first packet is at `at`, and how many header packets
/// it has.
fn ogg_headers(source: &mut Source, at: u64) -> Result<Option<(&'static str, u32)>> {
    if source.holds(at, b"\x01vorbis")? {
        return Ok(Some(("vorbis", 3)));
    }
    if source.holds(at, b"OpusHead")? {
        return Ok(Some(("opus", 2)));
    }
    if source.holds(at, b"Speex   ")? {
        // The header states how many more there are after the comments.
        let extra = u32::from_le_bytes(source.bytes(at + 68)?);
        return Ok(extra.checked_add(2).map(|count| ("speex", count)));
    }
    Ok(None)
}

fn one(range: Range<u64>) -> Vec<Range<u64>> {
    std::iter::once(range).collect()
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The audio that is found in a file with `parts`, and whether there is any.
    fn audio_of(parts: &[&[u8]]) -> Option<Vec<u8>> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "tagrex-audio-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, parts.concat()).unwrap();
        let audio = Audio::open(&path).unwrap();
        let bytes = audio.map(|mut audio| audio.read(0, u64::MAX).unwrap());
        std::fs::remove_file(&path).unwrap();
        bytes
    }

    fn mpeg() -> Vec<u8> {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
        frame.resize(417, 0x55);
        frame.repeat(3)
    }

    fn id3v2(size: u8) -> Vec<u8> {
        let mut tag = b"ID3\x04\0\0\0\0\0".to_vec();
        tag.push(size);
        tag.resize(10 + usize::from(size), 1);
        tag
    }

    fn id3v1() -> Vec<u8> {
        let mut tag = b"TAG".to_vec();
        tag.resize(128, b' ');
        tag
    }

    /// An APE tag with a header, whose one item holds `value`.
    fn ape(value: &[u8]) -> Vec<u8> {
        let item = [
            &(value.len() as u32).to_le_bytes()[..],
            &[0; 4],
            b"Title\0",
            value,
        ]
        .concat();
        let marker = |flags: u32| {
            let size = item.len() as u32 + 32;
            let mut marker = b"APETAGEX".to_vec();
            for number in [2000, size, 1, flags, 0, 0] {
                marker.extend(number.to_le_bytes());
            }
            marker
        };
        [marker(0xA000_0000), item.clone(), marker(0x8000_0000)].concat()
    }

    #[test]
    fn tags_at_both_ends_are_not_audio() {
        let audio = mpeg();
        let lyrics1 = b"LYRICSBEGINa line of textLYRICSEND".to_vec();
        let lyrics2 = b"LYRICSBEGINLYR00005Hello000024LYRICS200".to_vec();
        let mut enhanced = b"TAG+".to_vec();
        enhanced.resize(227, 0);
        // The marker in its header is where an ID3v1 tag is looked for (#614).
        let misread = ape(&[b'x'; 53]);
        assert_eq!(&misread[misread.len() - 128..][..3], b"TAG");
        let tails: [&[Vec<u8>]; 9] = [
            &[],
            &[id3v1()],
            &[ape(b"Song")],
            &[ape(b"Song"), id3v1()],
            &[lyrics1.clone(), id3v1()],
            &[lyrics2.clone(), id3v1()],
            &[ape(b"Song"), lyrics2, id3v1()],
            &[enhanced, id3v1()],
            &[misread],
        ];
        for tail in tails {
            let zeros = vec![0; 40];
            let padded = [id3v2(20), zeros.clone()].concat();
            for head in [vec![], id3v2(20), padded, zeros] {
                let found = audio_of(&[&head, &audio, &tail.concat()]);
                assert!(found.as_deref() == Some(&audio), "{head:?} {tail:?}");
            }
        }
        assert_eq!(audio_of(&[&id3v2(20), &id3v1()]), None);
        assert_eq!(audio_of(&[]), None);
        // A stopped download can leave a large file of zero bytes. One at a time, these
        // took a minute.
        let start = std::time::Instant::now();
        assert_eq!(audio_of(&[&vec![0; 40 << 20]]), None);
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn a_size_that_does_not_fit_is_not_a_tag() {
        let audio = mpeg();
        let mut tag = ape(b"Song");
        let at = tag.len() - 32 + 12;
        tag[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let found = audio_of(&[&audio, &tag]).unwrap();
        assert_eq!(found.len(), audio.len() + tag.len());
        let lyrics = b"LYRICSBEGIN999999LYRICS200";
        let found = audio_of(&[&audio, lyrics]).unwrap();
        assert_eq!(found.len(), audio.len() + lyrics.len());
        // A tag that says it is longer than the file.
        assert_eq!(audio_of(&[b"ID3\x04\0\0\x7F\x7F\x7F\x7F", &audio]), None);
    }

    #[test]
    fn chunks_and_atoms_around_the_audio_are_not_audio() {
        let riff = |size: u32, magic: &[u8], chunks: &[&[u8]]| {
            [magic, &size.to_le_bytes(), b"WAVE", &chunks.concat()].concat()
        };
        let list = b"LIST\x05\0\0\0INFOx\0";
        let data = b"data\x03\0\0\0abc\0";
        let wave = riff(0, b"RIFF", &[list, data, list]);
        assert_eq!(audio_of(&[&wave]).as_deref(), Some(&b"abc"[..]));
        let cut = riff(0, b"RIFF", &[b"data\xF0\0\0\0abc"]);
        assert_eq!(audio_of(&[&cut]).as_deref(), Some(&b"abc"[..]));
        let mut ds64 = b"ds64\x10\0\0\0\0\0\0\0\0\0\0\0".to_vec();
        ds64.extend(3u64.to_le_bytes());
        let open = b"data\xFF\xFF\xFF\xFFabc\0";
        let large = riff(u32::MAX, b"RF64", &[&ds64, open, list]);
        assert_eq!(audio_of(&[&large]).as_deref(), Some(&b"abc"[..]));

        let aiff = b"FORM\0\0\0\0AIFCNAME\0\0\0\x01x\0SSND\0\0\0\x03abc\0ID3 \0\0\0\x01x\0";
        assert_eq!(audio_of(&[aiff]).as_deref(), Some(&b"abc"[..]));

        let ftyp = b"\0\0\0\x0CftypM4A ";
        let free = b"\0\0\0\x0Afreexx";
        let short = b"\0\0\0\x0Bmdatabc";
        let long = b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x13def";
        let mp4 = audio_of(&[ftyp, short, free, long]);
        assert_eq!(mp4.as_deref(), Some(&b"abcdef"[..]));
        let mp4 = audio_of(&[&id3v2(20), &[0; 40], ftyp, short]);
        assert_eq!(mp4.as_deref(), Some(&b"abc"[..]));

        let flac = b"fLaC\0\0\0\x02xx\x84\0\0\x01x";
        assert_eq!(
            audio_of(&[flac, b"abc", &id3v1()]).as_deref(),
            Some(&b"abc"[..])
        );
    }

    /// One Ogg page of the stream 7 with `packets`; the last one goes on when `open`.
    fn page(flags: u8, number: u8, packets: &[&[u8]], open: bool) -> Vec<u8> {
        let mut sizes = Vec::new();
        for (index, packet) in packets.iter().enumerate() {
            sizes.extend(vec![255u8; packet.len() / 255]);
            if !(open && index + 1 == packets.len()) {
                sizes.push((packet.len() % 255) as u8);
            }
        }
        let mut page = b"OggS\0".to_vec();
        page.push(flags);
        page.extend([0; 8]);
        page.extend([7, 0, 0, 0, number, 0, 0, 0, number, 0, 0, 0]);
        page.push(sizes.len() as u8);
        page.extend(sizes);
        page.extend(packets.concat());
        page
    }

    #[test]
    fn the_header_packets_of_a_stream_are_not_audio() {
        let sound: &[u8] = &[9; 300];
        let last = [page(0, 3, &[sound], false), page(4, 4, &[b"end"], false)].concat();
        let expected = [sound, b"end"].concat();
        let opus = page(2, 0, &[b"OpusHead"], false);
        for comments in [vec![1; 20], vec![1; 254], vec![1; 255 * 3 + 9]] {
            let tags = match comments.len() {
                len if len > 700 => {
                    let (first, rest) = comments.split_at(510);
                    [page(0, 1, &[first], true), page(1, 2, &[rest], false)].concat()
                }
                _ => page(0, 1, &[&comments], false),
            };
            let found = audio_of(&[&opus, &tags, &last]);
            assert!(found.as_deref() == Some(&expected), "{}", comments.len());
        }
        // The audio can start on the page of the last header packet.
        let vorbis = [
            page(2, 0, &[b"\x01vorbis"], false),
            page(0, 1, &[b"\x03vorbis", b"\x05vorbis", b"first"], false),
        ]
        .concat();
        let found = audio_of(&[&vorbis, &last]);
        assert_eq!(found, Some([b"first", &expected[..]].concat()));
        // A byte after the stream is nothing, a page after a gap is damage.
        assert!(audio_of(&[&vorbis, &last, &[0]]) == Some([b"first", &expected[..]].concat()));
        assert_eq!(audio_of(&[&vorbis, &[0], &last]), None);
    }

    /// Both look at every byte.
    #[test]
    fn one_other_byte_is_other_audio() {
        let dir = std::env::temp_dir().join(format!("tagrex-audio-same-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.mp3"), dir.join("b.mp3"));
        let mut audio = mpeg().repeat(300);
        std::fs::write(&a, [id3v2(100), audio.clone(), id3v1()].concat()).unwrap();
        std::fs::write(&b, &audio).unwrap();
        assert!(is_same(&a, &b).unwrap());
        assert_eq!(digest(&a).unwrap(), digest(&b).unwrap());
        audio[70_000] ^= 1;
        std::fs::write(&b, &audio).unwrap();
        assert!(!is_same(&a, &b).unwrap());
        assert_ne!(digest(&a).unwrap(), digest(&b).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
