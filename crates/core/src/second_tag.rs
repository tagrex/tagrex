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

    /// A chunk with this text, as the tag library writes it: in a RIFF INFO list it ends
    /// with a zero byte.
    pub fn of_text(id: &str, text: &str, kind: TagBlockKind) -> Self {
        let mut value = text.as_bytes().to_vec();
        if kind == TagBlockKind::RiffInfo {
            value.push(0);
        }
        Self::of_value(id, &value, kind)
    }

    fn of_value(id: &str, value: &[u8], kind: TagBlockKind) -> Self {
        let size = bytes_of(value.len() as u32, kind);
        let mut bytes = [id.as_bytes(), &size, value].concat();
        if value.len() % 2 == 1 {
            bytes.push(0);
        }
        Item {
            id: id.to_string(),
            bytes,
            value: 8..8 + value.len(),
            is_binary: false,
        }
    }

    /// The texts in this chunk: one, or in a `COMT` chunk the text of each comment.
    pub fn texts(&self) -> Vec<&[u8]> {
        match self.id.as_str() {
            "COMT" => comments(self.value()).0.iter().map(|it| it.text).collect(),
            _ => vec![self.value()],
        }
    }

    /// This chunk with each text that `read` gives another spelling of, in UTF-8.
    fn with_readable_texts(&self, read: ReadText, kind: TagBlockKind) -> Option<Self> {
        if self.texts().into_iter().all(|text| read(text).is_none()) {
            return None;
        }
        if self.id != "COMT" {
            return Some(Self::of_text(&self.id, &read(self.value())?, kind));
        }
        let (comments, rest) = comments(self.value());
        let texts = comments.iter().map(|comment| match read(comment.text) {
            Some(text) => text,
            None => String::from_utf8_lossy(comment.text).into_owned(),
        });
        let texts: Vec<String> = texts.collect();
        // The length of a comment has two bytes. Annotations, which are the same field,
        // have room for a longer text.
        if texts.iter().any(|text| text.len() > usize::from(u16::MAX)) {
            let notes = texts
                .iter()
                .map(|text| Self::of_text("ANNO", text, kind).bytes);
            let bytes = notes.collect::<Vec<_>>().concat();
            return Some(Self {
                bytes,
                ..self.clone()
            });
        }
        let mut value = self.value()[..2].to_vec();
        for (Comment { head, .. }, text) in comments.iter().zip(&texts) {
            let text = text.as_bytes();
            value.extend_from_slice(head);
            value.extend_from_slice(&(text.len() as u16).to_be_bytes());
            value.extend_from_slice(text);
            if text.len() % 2 == 1 {
                value.push(0);
            }
        }
        value.extend_from_slice(rest);
        Some(Self::of_value(&self.id, &value, kind))
    }
}

/// Gives the text of bytes that are not UTF-8, and `None` for those that are.
pub(crate) type ReadText<'a> = &'a dyn Fn(&[u8]) -> Option<String>;

/// A comment in a `COMT` chunk.
struct Comment<'a> {
    /// The time stamp and the marker.
    head: &'a [u8],
    text: &'a [u8],
}

/// The comments in the value of a `COMT` chunk, and what stands after the last one that is
/// whole.
fn comments(value: &[u8]) -> (Vec<Comment<'_>>, &[u8]) {
    let mut found = Vec::new();
    let Some((count, mut rest)) = value.split_at_checked(2) else {
        return (found, value);
    };
    let number = |bytes: &[u8]| usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
    for _ in 0..number(count) {
        let Some((head, after)) = rest.split_at_checked(8) else {
            break;
        };
        let (head, len) = head.split_at(6);
        let len = number(len);
        let Some((text, after)) = after.split_at_checked(len) else {
            break;
        };
        found.push(Comment { head, text });
        rest = after.get(len % 2..).unwrap_or_default();
    }
    (found, rest)
}

/// The places of `file` where its tag of `kind` has text that is not UTF-8, each with the
/// same chunk in UTF-8 as `read` gives it, and the size of the container that goes with
/// them. Empty for a file that needs no change to be read.
pub(crate) fn readable(
    file: &mut (impl Read + Seek),
    kind: TagBlockKind,
    read: ReadText,
) -> Result<Vec<(Range<u64>, Vec<u8>)>> {
    let mut changes = Vec::new();
    for place in places(file, kind)?.found {
        let bytes = read_at(file, place.start, (place.end - place.start) as usize)?;
        let mut is_changed = false;
        let new = with_items(&bytes, kind, |item| {
            let new = item.with_readable_texts(read, kind);
            is_changed |= new.is_some();
            Some(new.unwrap_or(item))
        });
        if let Some(new) = new.filter(|_| is_changed) {
            changes.push((place, new));
        }
    }
    if !changes.is_empty() {
        let grown = |(place, new): &(Range<u64>, Vec<u8>)| {
            new.len() as i64 - (place.end - place.start) as i64
        };
        let size = i64::from(u32_of(&read_at(file, 4, 4)?, kind));
        let size = size + changes.iter().map(grown).sum::<i64>();
        changes.insert(0, (4..8, bytes_of(size as u32, kind).to_vec()));
    }
    Ok(changes)
}

/// Whether `tag` is more than one RIFF INFO list.
pub(crate) fn has_two_lists(tag: &[u8], kind: TagBlockKind) -> bool {
    kind == TagBlockKind::RiffInfo && whole_chunks(tag, kind).0.len() > 1
}

/// `tag`, a RIFF INFO list or AIFF text, with each item as `change` gives it back, in its
/// place. `None` when no item is left. What stands in a list after its last whole item
/// stays.
pub(crate) fn with_items(
    tag: &[u8],
    kind: TagBlockKind,
    mut change: impl FnMut(Item) -> Option<Item>,
) -> Option<Vec<u8>> {
    let (outer, _) = whole_chunks(tag, kind);
    let mut out = Vec::new();
    for chunk in outer {
        let list = chunk.value().strip_prefix(b"INFO");
        let Some(list) = list.filter(|_| kind == TagBlockKind::RiffInfo) else {
            out.extend(change(chunk).map(|item| item.bytes).unwrap_or_default());
            continue;
        };
        let (items, rest) = whole_chunks(list, kind);
        let new: Vec<Item> = items.iter().cloned().filter_map(&mut change).collect();
        if new == items {
            out.extend(chunk.bytes);
            continue;
        }
        if new.is_empty() && rest.iter().all(|byte| *byte == 0) {
            continue;
        }
        let mut items: Vec<Vec<u8>> = new.into_iter().map(|item| item.bytes).collect();
        // Only the last one can lack its padding byte.
        if let Some(last) = items.last_mut().filter(|it| it.len() % 2 == 1) {
            last.push(0);
        }
        let list = [b"INFO", &items.concat()[..], rest].concat();
        out.extend(Item::of_value("LIST", &list, kind).bytes);
    }
    (!out.is_empty()).then_some(out)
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
        if !is_chunk_id(&head[..4]) || at + 8 + size > len {
            break;
        }
        let end = at + 8 + size;
        let end = match size % 2 {
            0 => end,
            _ => {
                let next = read_at(file, end, (len - end).min(4) as usize)?;
                end + padding(size as usize, &next).min(next.len()) as u64
            }
        };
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

/// Printable ASCII, with spaces only at the end.
fn is_chunk_id(bytes: &[u8]) -> bool {
    let name = bytes.trim_ascii_end();
    bytes.len() == 4 && !name.is_empty() && name.iter().all(u8::is_ascii_graphic)
}

/// How many padding bytes stand after a chunk of `size` bytes, before `next`. A chunk of
/// an odd size has one, but some programs leave it out.
fn padding(size: usize, next: &[u8]) -> usize {
    let is_left_out = next.get(..4).is_some_and(is_chunk_id);
    usize::from(size % 2 == 1 && !is_left_out)
}

/// The chunks in `bytes`, or `None` when these are not chunks up to the end.
fn chunks(bytes: &[u8], kind: TagBlockKind) -> Option<Vec<Item>> {
    let (items, rest) = whole_chunks(bytes, kind);
    rest.is_empty().then_some(items)
}

/// The chunks at the start of `bytes`, and what stands after the last one.
fn whole_chunks(bytes: &[u8], kind: TagBlockKind) -> (Vec<Item>, &[u8]) {
    let mut items = Vec::new();
    let mut rest = bytes;
    while let Some((head, after)) = rest.split_at_checked(8) {
        let size = u32_of(&head[4..], kind) as usize;
        if !is_chunk_id(&head[..4]) || after.len() < size {
            break;
        }
        let next = &after[size..];
        let padding = padding(size, next);
        let mut whole = rest[..8 + size].to_vec();
        if padding == 1 {
            whole.push(next.first().copied().unwrap_or(0));
        }
        items.push(Item {
            id: head[..4].iter().map(|byte| char::from(*byte)).collect(),
            bytes: whole,
            value: 8..8 + size,
            is_binary: false,
        });
        rest = next.get(padding..).unwrap_or_default();
    }
    (items, rest)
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

    /// Text that is not UTF-8 is read in other places of the file, and the rest stays.
    #[test]
    fn a_list_in_a_code_page_is_read_and_changed_item_by_item() {
        let kind = TagBlockKind::RiffInfo;
        let read: ReadText = &|bytes| match std::str::from_utf8(bytes) {
            Ok(_) => None,
            Err(_) => Some("Wörter".to_string()),
        };
        // An item without its padding byte, one that no program knows, and a rest.
        let list = b"INFOIART\x03\0\0\0AbcINAM\x03\0\0\0W\xF6\0\0XYZW\x02\0\0\0\xFF\xFE\0\0";
        let list = Item::of_value("LIST", list, kind).bytes;
        let audio = Item::of_value("data", &[7; 5], kind).bytes;
        let body = [b"WAVE", &audio[..], &list, &audio].concat();
        let file = Item::of_value("RIFF", &body, kind).bytes;

        let changes = readable(&mut std::io::Cursor::new(&file), kind, read).unwrap();
        let mut utf8 = file.clone();
        for (place, bytes) in changes.into_iter().rev() {
            utf8.splice(place.start as usize..place.end as usize, bytes);
        }
        assert_eq!(utf8.len() - 8, u32_of(&utf8[4..], kind) as usize);
        assert!(utf8.ends_with(&audio));
        let text = String::from_utf8(utf8[12 + audio.len()..utf8.len() - audio.len()].to_vec());
        assert_eq!(text.unwrap().matches("Wörter").count(), 2);
        assert!(readable(&mut std::io::Cursor::new(&utf8), kind, read)
            .unwrap()
            .is_empty());

        assert_eq!(with_items(&list, kind, Some), Some(list.clone()));
        assert_eq!(with_items(&list, kind, |_| None), None);
        // A list without a whole item, alone and after an item that goes away.
        let rest = b"IXYZ\xFF\0\0\0KEEP";
        let broken = Item::of_value("LIST", &[b"INFO", &rest[..]].concat(), kind).bytes;
        assert_eq!(with_items(&broken, kind, Some), Some(broken.clone()));
        let item = Item::of_text("INAM", "Old", kind).bytes;
        let both = [b"INFO", &item[..], rest].concat();
        let both = Item::of_value("LIST", &both, kind).bytes;
        assert_eq!(with_items(&both, kind, |_| None), Some(broken));
        let new = with_items(&list, kind, |item| match item.id.as_str() {
            "IART" => None,
            "INAM" => Some(Item::of_text("INAM", "New", kind)),
            _ => Some(item),
        });
        let own = b"INFOINAM\x04\0\0\0New\0XYZW\x02\0\0\0\xFF\xFE\0\0";
        assert_eq!(new, Some(Item::of_value("LIST", own, kind).bytes));
    }

    #[test]
    fn comments_in_a_code_page_keep_their_time_and_marker() {
        let kind = TagBlockKind::AiffText;
        let read: ReadText = &|bytes| (!bytes.is_ascii()).then(|| "Wörter".to_string());
        let chunk = b"\0\x02TIMEmm\0\x03W\xF6r\0timeMM\0\x02ok";
        let chunk = Item::of_value("COMT", chunk, kind);
        assert_eq!(chunk.texts(), [&b"W\xF6r"[..], b"ok"]);
        let new = chunk.with_readable_texts(read, kind).unwrap();
        let own = "\0\x02TIMEmm\0\x07Wörter\0timeMM\0\x02ok";
        assert_eq!(new, Item::of_value("COMT", own.as_bytes(), kind));
    }
}
