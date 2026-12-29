//! The bytes of the tag that a file written as ID3v2 can have beside it (#1088): the APE
//! tag of an MP3, the RIFF INFO list of a WAV, the text chunks of an AIFF.
//!
//! The tag library reads and writes these by value, and a write of it can change the
//! order, the spelling and the header. An undo puts back what was there, so this reads
//! the tag as it is and puts it back byte for byte.
//!
//! A tag is handled as one piece of bytes: the APE tag with its header and footer, or all
//! the chunks one after the other, each with its header and its padding byte.

use std::io::{Read, Result, Seek, SeekFrom};
use std::ops::Range;

use crate::model::TagBlockKind;

const APE_MARK: &[u8] = b"APETAGEX";

/// One item of a tag: a chunk, or an APE item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    pub id: String,
    /// The whole item, with its header and padding.
    bytes: Vec<u8>,
    value: Range<usize>,
    /// An APE item that is not text, such as a picture.
    pub is_binary: bool,
}

impl Item {
    pub fn value(&self) -> &[u8] {
        &self.bytes[self.value.clone()]
    }
}

/// The tag of `kind` in `file`, or `None` when it has none.
pub(crate) fn read(file: &mut (impl Read + Seek), kind: TagBlockKind) -> Result<Option<Vec<u8>>> {
    let mut tag = Vec::new();
    for place in places(file, kind)?.found {
        let mut bytes = read_at(file, place.start, (place.end - place.start) as usize)?;
        // The padding byte that the last chunk of a file can lack.
        if kind != TagBlockKind::Ape && bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        tag.extend(bytes);
    }
    Ok((!tag.is_empty()).then_some(tag))
}

/// `raw`, the bytes of a file, with `tag` in the place of its tag of `kind`.
pub(crate) fn replaced(raw: &[u8], kind: TagBlockKind, tag: Option<&[u8]>) -> Result<Vec<u8>> {
    let places = places(&mut std::io::Cursor::new(raw), kind)?;
    let at = places.found.first().map_or(places.end, |place| place.start) as usize;
    let mut out = raw[..at].to_vec();
    if kind != TagBlockKind::Ape && out.len() % 2 == 1 {
        out.push(0);
    }
    out.extend_from_slice(tag.unwrap_or_default());
    let mut from = at;
    for place in &places.found {
        out.extend_from_slice(&raw[from..place.start as usize]);
        from = place.end as usize;
    }
    out.extend_from_slice(&raw[from..]);
    if kind != TagBlockKind::Ape && raw.len() >= 8 {
        let size = u32_of(&raw[4..8], kind);
        let size = i64::from(size) + out.len() as i64 - raw.len() as i64;
        out[4..8].copy_from_slice(&bytes_of(size as u32, kind));
    }
    Ok(out)
}

/// The items of `tag`, or `None` when it is damaged.
pub(crate) fn items(tag: &[u8], kind: TagBlockKind) -> Option<Vec<Item>> {
    match kind {
        TagBlockKind::Ape => ape_items(tag),
        TagBlockKind::RiffInfo => {
            let mut items = Vec::new();
            for list in chunks(tag, kind)? {
                items.extend(chunks(list.value().strip_prefix(b"INFO")?, kind)?);
            }
            Some(items)
        }
        _ => chunks(tag, kind),
    }
}

/// A tag of `items`, laid out as `like`, or `None` when there are no items.
pub(crate) fn build(like: &[u8], kind: TagBlockKind, items: &[&Item]) -> Option<Vec<u8>> {
    if items.is_empty() {
        return None;
    }
    let body: Vec<u8> = items.iter().flat_map(|item| item.bytes.clone()).collect();
    Some(match kind {
        TagBlockKind::Ape => {
            let mark = |mut mark: Vec<u8>| {
                mark[12..16].copy_from_slice(&(body.len() as u32 + 32).to_le_bytes());
                mark[16..20].copy_from_slice(&(items.len() as u32).to_le_bytes());
                mark
            };
            let header = match like.starts_with(APE_MARK) && like.len() >= 64 {
                true => mark(like[..32].to_vec()),
                false => Vec::new(),
            };
            let footer = mark(like.get(like.len().checked_sub(32)?..)?.to_vec());
            [header, body, footer].concat()
        }
        TagBlockKind::RiffInfo => {
            let size = bytes_of(body.len() as u32 + 4, kind);
            [b"LIST".as_slice(), &size, b"INFO", &body].concat()
        }
        _ => body,
    })
}

/// What a picture in a tag starts with that [`without_pictures`] took out.
const PICTURE_MARK: &[u8] = b"\0TagRex picture\0";

/// `tag` with a short mark in the place of each picture. An APE tag can hold large ones,
/// and no write of a field changes them.
pub(crate) fn without_pictures(tag: &[u8], kind: TagBlockKind) -> Vec<u8> {
    let whole = || tag.to_vec();
    let Some(mut items) = items(tag, kind).filter(|_| kind == TagBlockKind::Ape) else {
        return whole();
    };
    // Only a tag that can be put together again as it was.
    if build(tag, kind, &items.iter().collect::<Vec<_>>()).as_deref() != Some(tag) {
        return whole();
    }
    let pictures = items.iter_mut().filter(|item| item.is_binary);
    for item in pictures.filter(|item| item.value.len() > 128) {
        let mark = picture_mark(item.value());
        item.bytes.truncate(item.value.start);
        item.bytes[..4].copy_from_slice(&(mark.len() as u32).to_le_bytes());
        item.bytes.extend(&mark);
        item.value.end = item.bytes.len();
    }
    build(tag, kind, &items.iter().collect::<Vec<_>>()).unwrap_or_else(whole)
}

fn picture_mark(value: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    [PICTURE_MARK, &Sha256::digest(value)].concat()
}

/// `tag` from [`without_pictures`] with the pictures that `now`, the tag in the file, has:
/// the same one, or the one that another program put in its place under the same key. One
/// that is not there any more is left out. `None` when no item is left.
pub(crate) fn with_pictures(tag: &[u8], now: &[u8], kind: TagBlockKind) -> Option<Vec<u8>> {
    let is_mark = |item: &Item| item.is_binary && item.value().starts_with(PICTURE_MARK);
    let own = items(tag, kind).unwrap_or_default();
    if !own.iter().any(is_mark) {
        return Some(tag.to_vec());
    }
    let now = items(now, kind).unwrap_or_default();
    let mut pictures: Vec<&Item> = now.iter().filter(|now| now.is_binary).collect();
    // A damaged tag can have several pictures under one key, so each is used once.
    let mut take = |fits: &dyn Fn(&Item) -> bool| {
        let at = pictures.iter().position(|picture| fits(picture))?;
        Some(pictures.remove(at))
    };
    let has_key = |picture: &Item, own: &Item| picture.id.eq_ignore_ascii_case(&own.id);
    let mut filled: Vec<Option<&Item>> = Vec::new();
    for item in &own {
        filled.push(match is_mark(item) {
            true => take(&|it| has_key(it, item) && picture_mark(it.value()) == item.value()),
            false => Some(item),
        });
    }
    for (item, found) in own.iter().zip(&mut filled) {
        if found.is_none() {
            *found = take(&|picture| has_key(picture, item));
        }
    }
    let filled: Vec<&Item> = filled.into_iter().flatten().collect();
    build(tag, kind, &filled)
}

fn u32_of(bytes: &[u8], kind: TagBlockKind) -> u32 {
    let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
    match kind {
        TagBlockKind::AiffText => u32::from_be_bytes(bytes),
        _ => u32::from_le_bytes(bytes),
    }
}

fn bytes_of(number: u32, kind: TagBlockKind) -> [u8; 4] {
    match kind {
        TagBlockKind::AiffText => number.to_be_bytes(),
        _ => number.to_le_bytes(),
    }
}

fn read_at(file: &mut (impl Read + Seek), at: u64, len: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Where the tag is in a file, and where one goes that is not there.
struct Places {
    found: Vec<Range<u64>>,
    end: u64,
}

fn places(file: &mut (impl Read + Seek), kind: TagBlockKind) -> Result<Places> {
    let len = file.seek(SeekFrom::End(0))?;
    match kind {
        TagBlockKind::Ape => ape_places(file, len),
        _ => chunk_places(file, len, kind),
    }
}

/// Walked by seeking, so the audio is not read. What stands after a chunk that is not
/// well-formed is left alone.
fn chunk_places(file: &mut (impl Read + Seek), len: u64, kind: TagBlockKind) -> Result<Places> {
    let mut places = Places {
        found: Vec::new(),
        end: len,
    };
    let head = match len {
        12.. => read_at(file, 0, 12)?,
        _ => return Ok(places),
    };
    let is_own = match kind {
        TagBlockKind::RiffInfo => head.starts_with(b"RIFF") && head.ends_with(b"WAVE"),
        TagBlockKind::AiffText => {
            head.starts_with(b"FORM") && (head.ends_with(b"AIFF") || head.ends_with(b"AIFC"))
        }
        _ => false,
    };
    if !is_own {
        return Ok(places);
    }
    let mut at = 12;
    while at + 8 <= len {
        let head = read_at(file, at, 8)?;
        let size = u64::from(u32_of(&head[4..], kind));
        let is_id = |byte: &u8| byte.is_ascii_graphic() || *byte == b' ';
        if !head[..4].iter().all(is_id) || at + 8 + size > len {
            break;
        }
        let end = (at + 8 + size + size % 2).min(len);
        let is_text = match kind {
            TagBlockKind::RiffInfo => {
                &head[..4] == b"LIST" && size >= 4 && read_at(file, at + 8, 4)? == b"INFO"
            }
            _ => [b"NAME", b"AUTH", b"(c) ", b"ANNO", b"COMT"]
                .iter()
                .any(|id| head[..4] == **id),
        };
        if is_text {
            places.found.push(at..end);
        }
        at = end;
        places.end = end;
    }
    Ok(places)
}

/// The chunks in `bytes`, or `None` when these are not chunks up to the end.
fn chunks(bytes: &[u8], kind: TagBlockKind) -> Option<Vec<Item>> {
    let mut items = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let head = bytes.get(at..at + 8)?;
        let size = u32_of(&head[4..], kind) as usize;
        let end = at.checked_add(8)?.checked_add(size)?;
        let mut whole = bytes.get(at..end)?.to_vec();
        if size % 2 == 1 {
            whole.push(bytes.get(end).copied().unwrap_or(0));
        }
        items.push(Item {
            id: head[..4].iter().map(|byte| char::from(*byte)).collect(),
            bytes: whole,
            value: 8..8 + size,
            is_binary: false,
        });
        at = end + size % 2;
    }
    Some(items)
}

/// Where the tag library looks for an APE tag: at the end of the file, before an ID3v1
/// tag and a Lyrics3 block there, or right after a leading ID3v2 tag.
fn ape_places(file: &mut (impl Read + Seek), len: u64) -> Result<Places> {
    let mut end = len;
    if let Some(place) = ape_tag_before(file, end)? {
        let found = vec![place];
        return Ok(Places { found, end });
    }
    if end >= 128 && read_at(file, end - 128, 3)? == b"TAG" {
        end -= 128;
        if let Some(place) = ape_tag_before(file, end)? {
            let found = vec![place];
            return Ok(Places { found, end });
        }
    }
    // A Lyrics3 block belongs right before the ID3v1 tag, or the end of the file.
    if let Some(start) = lyrics3_start(file, end)? {
        end = start;
        if let Some(place) = ape_tag_before(file, end)? {
            let found = vec![place];
            return Ok(Places { found, end });
        }
    }
    let mut at = 0;
    if len >= 10 {
        let head = read_at(file, 0, 10)?;
        if head.starts_with(b"ID3") {
            let size = head[6..]
                .iter()
                .fold(0, |size, byte| size << 7 | u64::from(*byte & 0x7F));
            at = 10 + size + if head[5] & 0x10 != 0 { 10 } else { 0 };
        }
    }
    let mut found = Vec::new();
    if at + 32 <= len {
        let header = read_at(file, at, 32)?;
        let size = u64::from(u32_of(&header[12..], TagBlockKind::Ape));
        if header.starts_with(APE_MARK) && size >= 32 && at + 32 + size <= len {
            found.push(at..at + 32 + size);
        }
    }
    Ok(Places { found, end })
}

/// The APE tag that ends at `end`.
fn ape_tag_before(file: &mut (impl Read + Seek), end: u64) -> Result<Option<Range<u64>>> {
    if end < 32 {
        return Ok(None);
    }
    let footer = read_at(file, end - 32, 32)?;
    let size = u64::from(u32_of(&footer[12..], TagBlockKind::Ape));
    if !footer.starts_with(APE_MARK) || size < 32 || size > end {
        return Ok(None);
    }
    let start = end - size;
    let has_header = start >= 32 && read_at(file, start - 32, 8)? == APE_MARK;
    Ok(Some(if has_header { start - 32 } else { start }..end))
}

/// Where the Lyrics3 block that ends at `end` starts. The first version has no size.
fn lyrics3_start(file: &mut (impl Read + Seek), end: u64) -> Result<Option<u64>> {
    const BEGIN: &[u8] = b"LYRICSBEGIN";
    if end >= 26 {
        let tail = read_at(file, end - 15, 15)?;
        if tail.ends_with(b"LYRICS200") {
            let size = std::str::from_utf8(&tail[..6]).ok();
            let size = size.and_then(|size| size.parse::<u64>().ok());
            let start = size.and_then(|size| end.checked_sub(size + 15));
            return Ok(match start {
                Some(start) if read_at(file, start, BEGIN.len())? == BEGIN => Some(start),
                _ => None,
            });
        }
        if tail.ends_with(b"LYRICSEND") {
            let len = end.min(5120);
            let block = read_at(file, end - len, len as usize)?;
            let start = block.windows(BEGIN.len()).rposition(|bytes| bytes == BEGIN);
            return Ok(start.map(|start| end - len + start as u64));
        }
    }
    Ok(None)
}

fn ape_items(tag: &[u8]) -> Option<Vec<Item>> {
    let footer = tag.get(tag.len().checked_sub(32)?..)?;
    let count = u32_of(&footer[16..], TagBlockKind::Ape);
    let mut at: usize = match tag.starts_with(APE_MARK) && tag.len() >= 64 {
        true => 32,
        false => 0,
    };
    let body = &tag[..tag.len() - 32];
    let mut items = Vec::new();
    for _ in 0..count {
        let head = body.get(at..at.checked_add(8)?)?;
        let size = u32_of(head, TagBlockKind::Ape) as usize;
        let flags = u32_of(&head[4..], TagBlockKind::Ape);
        let key_len = body[at + 8..].iter().position(|byte| *byte == 0)?;
        let value = 8 + key_len + 1;
        let end = at.checked_add(value)?.checked_add(size)?;
        items.push(Item {
            id: String::from_utf8_lossy(&body[at + 8..at + 8 + key_len]).into_owned(),
            bytes: body.get(at..end)?.to_vec(),
            value: value..value + size,
            is_binary: flags >> 1 & 3 == 1,
        });
        at = end;
    }
    (at == body.len()).then_some(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use TagBlockKind::{AiffText, Ape, RiffInfo};

    fn chunk(id: &[u8; 4], value: &[u8], kind: TagBlockKind) -> Vec<u8> {
        let mut bytes = [id.as_slice(), &bytes_of(value.len() as u32, kind), value].concat();
        if value.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    fn container(kind: TagBlockKind, chunks: &[Vec<u8>]) -> Vec<u8> {
        let (id, form) = match kind {
            AiffText => (b"FORM", b"AIFF"),
            _ => (b"RIFF", b"WAVE"),
        };
        chunk(id, &[form.as_slice(), &chunks.concat()].concat(), kind)
    }

    fn ape(with_header: bool, items: &[(&str, &[u8])]) -> Vec<u8> {
        let item = |(key, value): &(&str, &[u8])| {
            let size = (value.len() as u32).to_le_bytes();
            [&size, [0; 4].as_slice(), key.as_bytes(), &[0], value].concat()
        };
        let body: Vec<u8> = items.iter().flat_map(item).collect();
        let mark = |flags: u32| {
            let numbers = [2000, body.len() as u32 + 32, items.len() as u32, flags];
            [APE_MARK, &numbers.map(u32::to_le_bytes).concat(), &[0; 8]].concat()
        };
        let header = if with_header {
            mark(0xA000_0000)
        } else {
            Vec::new()
        };
        [header, body.clone(), mark(0x8000_0000)].concat()
    }

    fn read_bytes(raw: &[u8], kind: TagBlockKind) -> Option<Vec<u8>> {
        read(&mut std::io::Cursor::new(raw), kind).unwrap()
    }

    fn info(items: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let items = items.iter().map(|(id, value)| chunk(id, value, RiffInfo));
        let items = items.collect::<Vec<_>>().concat();
        chunk(b"LIST", &[b"INFO".as_slice(), &items].concat(), RiffInfo)
    }

    #[test]
    fn a_tag_goes_out_and_back_in_byte_for_byte() {
        let audio = |kind| match kind {
            AiffText => chunk(b"SSND", &[7; 21], kind),
            _ => chunk(b"data", &[7; 21], kind),
        };
        let list = info(&[(b"INAM", b"Odd\0\0"), (b"INAM", b"Two "), (b"ISFT", b"x")]);
        let text = [
            chunk(b"NAME", b"Odd", AiffText),
            chunk(b"ANNO", b"One", AiffText),
            chunk(b"ANNO", b"Two!", AiffText),
        ]
        .concat();
        for (kind, tag, other) in [
            (RiffInfo, list, info(&[(b"IART", b"Another")])),
            (AiffText, text, chunk(b"AUTH", b"Another", AiffText)),
        ] {
            let with = |tag: &[u8]| container(kind, &[tag.to_vec(), audio(kind)]);
            let raw = with(&tag);
            assert_eq!(read_bytes(&raw, kind).as_ref(), Some(&tag));
            assert_eq!(replaced(&raw, kind, Some(&other)).unwrap(), with(&other));
            assert_eq!(replaced(&with(&other), kind, Some(&tag)).unwrap(), raw);
            let without = container(kind, &[audio(kind)]);
            assert_eq!(replaced(&raw, kind, None).unwrap(), without);
            assert_eq!(read_bytes(&without, kind), None);
            let at_end = container(kind, &[audio(kind), tag.clone()]);
            assert_eq!(replaced(&without, kind, Some(&tag)).unwrap(), at_end);
            let items = items(&tag, kind).unwrap();
            assert_eq!(items.len(), 3);
            assert_eq!(
                build(&tag, kind, &items.iter().collect::<Vec<_>>()),
                Some(tag)
            );
        }
    }

    #[test]
    fn an_ape_tag_is_found_before_the_other_tags_at_the_end() {
        let mut id3v1 = [0; 128];
        id3v1[..3].copy_from_slice(b"TAG");
        let lyrics2 = b"LYRICSBEGINLYR00005Hello000024LYRICS200".to_vec();
        let lyrics1 = b"LYRICSBEGINa lineLYRICSEND".to_vec();
        let audio = vec![7; 300];
        for with_header in [true, false] {
            let tag = ape(with_header, &[("Title", b"Old"), ("Artist", b"A\0B")]);
            for tail in [
                Vec::new(),
                id3v1.to_vec(),
                [lyrics2.clone(), id3v1.to_vec()].concat(),
                [lyrics1.clone(), id3v1.to_vec()].concat(),
            ] {
                let raw = [audio.clone(), tag.clone(), tail.clone()].concat();
                assert_eq!(read_bytes(&raw, Ape).as_ref(), Some(&tag));
                let without = [audio.clone(), tail].concat();
                assert_eq!(replaced(&raw, Ape, None).unwrap(), without);
                assert_eq!(read_bytes(&without, Ape), None);
                assert_eq!(replaced(&without, Ape, Some(&tag)).unwrap(), raw);
            }
            let items = items(&tag, Ape).unwrap();
            assert_eq!(items[1].value(), b"A\0B");
            let one = build(&tag, Ape, &[&items[0]]).unwrap();
            assert_eq!(one, ape(with_header, &[("Title", b"Old")]));
        }
    }

    #[test]
    fn a_leading_ape_tag_is_replaced_where_it_is() {
        let tag = ape(true, &[("Title", b"Old")]);
        let other = ape(true, &[("Title", b"Another")]);
        let id3v2 = b"ID3\x04\0\0\0\0\0\x05abcde".to_vec();
        let with = |tag: &[u8]| [id3v2.clone(), tag.to_vec(), vec![7; 300]].concat();
        assert_eq!(read_bytes(&with(&tag), Ape).as_ref(), Some(&tag));
        assert_eq!(
            replaced(&with(&tag), Ape, Some(&other)).unwrap(),
            with(&other)
        );
    }

    #[test]
    fn a_picture_is_taken_out_and_comes_back_from_the_file() {
        let picture = [b"cover.jpg\0".as_slice(), &[9; 5000]].concat();
        let mut tag = ape(
            true,
            &[("Title", b"Old"), ("Cover", &picture), ("Year", b"1987")],
        );
        // The flags of a binary item.
        let at = tag.windows(5).position(|bytes| bytes == b"Cover").unwrap();
        tag[at - 4] = 2;
        let short = without_pictures(&tag, Ape);
        assert!(short.len() < 300, "{}", short.len());
        assert_eq!(with_pictures(&short, &tag, Ape), Some(tag.clone()));
        assert_eq!(without_pictures(&short, Ape), short);
        let without = ape(true, &[("Title", b"New")]);
        let left_out = ape(true, &[("Title", b"Old"), ("Year", b"1987")]);
        assert_eq!(with_pictures(&short, &without, Ape), Some(left_out));
        // Two under one key: each goes to its own place, and a new one to the place left.
        let double = |one: u8, other: u8| {
            let (one, other) = (vec![one; 5000], vec![other; 5000]);
            let mut tag = ape(
                true,
                &[("Cover", &one), ("Title", b"Old"), ("Cover", &other)],
            );
            for at in (4..tag.len())
                .filter(|at| tag[*at..].starts_with(b"Cover\0"))
                .collect::<Vec<_>>()
            {
                tag[at - 4] = 2;
            }
            tag
        };
        for (was, now) in [
            ((1, 2), (1, 2)),
            ((1, 1), (1, 1)),
            ((1, 2), (3, 2)),
            ((1, 2), (1, 3)),
        ] {
            let (was, now) = (double(was.0, was.1), double(now.0, now.1));
            assert_eq!(
                with_pictures(&without_pictures(&was, Ape), &now, Ape),
                Some(now)
            );
        }
        let plain = ape(false, &[("Title", b"Old")]);
        assert_eq!(without_pictures(&plain, Ape), plain);
        assert_eq!(with_pictures(&plain, &tag, Ape), Some(plain));
    }

    #[test]
    fn damaged_bytes_are_no_items() {
        let tag = ape(true, &[("Title", b"Old")]);
        assert_eq!(items(&tag[..40], Ape), None);
        assert_eq!(items(b"NAME\0\0\0\x09abc", AiffText), None);
        assert_eq!(items(b"LIST\x04\0\0\0abcd", RiffInfo), None);
        assert_eq!(read_bytes(b"RIFF", RiffInfo), None);
        assert_eq!(read_bytes(b"", Ape), None);
    }
}
