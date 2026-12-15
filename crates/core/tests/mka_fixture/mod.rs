//! A small EBML writer that builds Matroska audio (MKA) test files from bytes
//! (#1023), so the MKA tests need no encoder. Built from RFC 8794 (EBML) and
//! RFC 9559 (Matroska); the layout of the common encoder's files was checked
//! against what `ffmpeg -metadata` writes into an `.mka`.
//!
//! Shared by the MKA tests of `tagrex-core` and `tagrex-commands`. Each test
//! binary uses a different part of it.
#![allow(dead_code)]

/// Element IDs, with their length marker, as RFC 8794 and RFC 9559 give them.
pub mod id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const EBML_VERSION: u32 = 0x4286;
    pub const EBML_READ_VERSION: u32 = 0x42F7;
    pub const EBML_MAX_ID_LENGTH: u32 = 0x42F2;
    pub const EBML_MAX_SIZE_LENGTH: u32 = 0x42F3;
    pub const DOC_TYPE: u32 = 0x4282;
    pub const DOC_TYPE_VERSION: u32 = 0x4287;
    pub const DOC_TYPE_READ_VERSION: u32 = 0x4285;
    pub const VOID: u32 = 0xEC;
    pub const CRC32: u32 = 0xBF;

    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const SEEK: u32 = 0x4DBB;
    pub const SEEK_ID: u32 = 0x53AB;
    pub const SEEK_POSITION: u32 = 0x53AC;

    pub const INFO: u32 = 0x1549_A966;
    pub const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
    pub const DURATION: u32 = 0x4489;
    pub const TITLE: u32 = 0x7BA9;
    pub const MUXING_APP: u32 = 0x4D80;
    pub const WRITING_APP: u32 = 0x5741;

    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const TRACK_ENTRY: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_UID: u32 = 0x73C5;
    pub const TRACK_TYPE: u32 = 0x83;
    pub const CODEC_ID: u32 = 0x86;
    pub const CODEC_PRIVATE: u32 = 0x63A2;
    pub const AUDIO: u32 = 0xE1;
    pub const SAMPLING_FREQUENCY: u32 = 0xB5;
    pub const CHANNELS: u32 = 0x9F;
    pub const BIT_DEPTH: u32 = 0x6264;

    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const TIMESTAMP: u32 = 0xE7;
    pub const SIMPLE_BLOCK: u32 = 0xA3;

    pub const ATTACHMENTS: u32 = 0x1941_A469;
    pub const ATTACHED_FILE: u32 = 0x61A7;
    pub const FILE_DESCRIPTION: u32 = 0x467E;
    pub const FILE_NAME: u32 = 0x466E;
    pub const FILE_MEDIA_TYPE: u32 = 0x4660;
    pub const FILE_DATA: u32 = 0x465C;
    pub const FILE_UID: u32 = 0x46AE;

    pub const TAGS: u32 = 0x1254_C367;
    pub const TAG: u32 = 0x7373;
    pub const TARGETS: u32 = 0x63C0;
    pub const TARGET_TYPE_VALUE: u32 = 0x68CA;
    pub const TARGET_TYPE: u32 = 0x63CA;
    pub const TAG_TRACK_UID: u32 = 0x63C5;
    pub const TAG_EDITION_UID: u32 = 0x63C9;
    pub const TAG_CHAPTER_UID: u32 = 0x63C4;
    pub const TAG_ATTACHMENT_UID: u32 = 0x63C6;
    pub const SIMPLE_TAG: u32 = 0x67C8;
    pub const TAG_NAME: u32 = 0x45A3;
    pub const TAG_LANGUAGE: u32 = 0x447A;
    pub const TAG_DEFAULT: u32 = 0x4484;
    pub const TAG_STRING: u32 = 0x4487;
    pub const TAG_BINARY: u32 = 0x4485;
}

/// The largest size an 8-byte size field can state: 2^56 - 2 (all ones is the
/// unknown size).
pub const HUGE_SIZE: u64 = (1 << 56) - 2;

/// An unknown size in one byte, and in eight (RFC 8794, section 6.2).
pub const UNKNOWN_SIZE_1: [u8; 1] = [0xFF];
pub const UNKNOWN_SIZE_8: [u8; 8] = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];

/// The bytes of an element ID: the ID's own bytes, without leading zeros.
pub fn id_bytes(id: u32) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let skip = bytes.iter().take_while(|byte| **byte == 0).count();
    bytes[skip..].to_vec()
}

/// A size in the shortest variable-size integer that holds it.
pub fn size_vint(size: u64) -> Vec<u8> {
    for len in 1..=8usize {
        // All ones is reserved for the unknown size, so the largest size of a
        // length is one less than its all-ones value.
        let max = (1u64 << (7 * len)) - 2;
        if size <= max {
            return size_vint_of_len(size, len);
        }
    }
    panic!("size {size} does not fit an EBML size field");
}

/// A size written in exactly `len` bytes, as some muxers write every size.
pub fn size_vint_of_len(size: u64, len: usize) -> Vec<u8> {
    assert!((1..=8).contains(&len));
    let value = (1u64 << (7 * len)) | size;
    value.to_be_bytes()[8 - len..].to_vec()
}

/// An element with `body`, its size in the shortest form.
pub fn el(id: u32, body: &[u8]) -> Vec<u8> {
    el_with_size(id, &size_vint(body.len() as u64), body)
}

/// An element whose size field is given as raw bytes: a wide size, an unknown
/// size, or a size that does not match the body.
pub fn el_with_size(id: u32, size_field: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = id_bytes(id);
    out.extend_from_slice(size_field);
    out.extend_from_slice(body);
    out
}

/// A master element made of `children`.
pub fn master(id: u32, children: &[Vec<u8>]) -> Vec<u8> {
    el(id, &children.concat())
}

/// An unsigned integer element in the fewest bytes (at least one).
pub fn uint(id: u32, value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let skip = bytes.iter().take_while(|byte| **byte == 0).count().min(7);
    el(id, &bytes[skip..])
}

/// An unsigned integer element in exactly `width` bytes, leading zeros kept.
pub fn uint_wide(id: u32, value: u64, width: usize) -> Vec<u8> {
    el(id, &value.to_be_bytes()[8 - width..])
}

pub fn float64(id: u32, value: f64) -> Vec<u8> {
    el(id, &value.to_be_bytes())
}

pub fn float32(id: u32, value: f32) -> Vec<u8> {
    el(id, &value.to_be_bytes())
}

pub fn string(id: u32, value: &str) -> Vec<u8> {
    el(id, value.as_bytes())
}

/// The CRC-32 of RFC 8794, section 11.3.1: IEEE polynomial, stored little-endian.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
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

/// A master element whose first child is a correct `CRC-32` of the rest, as
/// the common muxers write their top-level elements.
pub fn master_with_crc(id: u32, children: &[Vec<u8>]) -> Vec<u8> {
    let rest = children.concat();
    let mut body = el(id::CRC32, &crc32(&rest).to_le_bytes());
    body.extend_from_slice(&rest);
    el(id, &body)
}

/// A `Void` element of exactly `total` bytes: ID, an 8-byte size, zeros.
pub fn void_of_total_len(total: usize) -> Vec<u8> {
    assert!(total >= 9);
    el_with_size(
        id::VOID,
        &size_vint_of_len((total - 9) as u64, 8),
        &vec![0; total - 9],
    )
}

/// The EBML header of a Matroska file.
pub fn ebml_header() -> Vec<u8> {
    master(
        id::EBML,
        &[
            uint(id::EBML_VERSION, 1),
            uint(id::EBML_READ_VERSION, 1),
            uint(id::EBML_MAX_ID_LENGTH, 4),
            uint(id::EBML_MAX_SIZE_LENGTH, 8),
            string(id::DOC_TYPE, "matroska"),
            uint(id::DOC_TYPE_VERSION, 4),
            uint(id::DOC_TYPE_READ_VERSION, 2),
        ],
    )
}

/// A Matroska file: the EBML header and one `Segment` of `children`, with the
/// segment size in 8 bytes, the way the common muxer writes it.
pub fn mka(children: &[Vec<u8>]) -> Vec<u8> {
    let body = children.concat();
    let mut out = ebml_header();
    out.extend(el_with_size(
        id::SEGMENT,
        &size_vint_of_len(body.len() as u64, 8),
        &body,
    ));
    out
}

/// An element with its size in 8 bytes, whatever the size.
pub fn el8(id: u32, body: &[u8]) -> Vec<u8> {
    el_with_size(id, &size_vint_of_len(body.len() as u64, 8), body)
}

/// [`mka`] with `header` in place of the usual EBML header.
pub fn mka_with_header(header: Vec<u8>, children: &[Vec<u8>]) -> Vec<u8> {
    let body = children.concat();
    let mut out = header;
    out.extend(el_with_size(
        id::SEGMENT,
        &size_vint_of_len(body.len() as u64, 8),
        &body,
    ));
    out
}

/// A Matroska file whose `Segment` states an unknown size, as a muxer writing
/// to a pipe does. RFC 9559 allows it.
pub fn mka_unknown_segment_size(children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = ebml_header();
    out.extend(el_with_size(
        id::SEGMENT,
        &UNKNOWN_SIZE_8,
        &children.concat(),
    ));
    out
}

/// A `SeekHead` with one `Seek` per `(id, position)`, each position in 8
/// bytes, so its size does not depend on the positions.
pub fn seek_head(entries: &[(u32, u64)]) -> Vec<u8> {
    let seeks: Vec<Vec<u8>> = entries
        .iter()
        .map(|(target, position)| {
            master(
                id::SEEK,
                &[
                    el(id::SEEK_ID, &id_bytes(*target)),
                    uint_wide(id::SEEK_POSITION, *position, 8),
                ],
            )
        })
        .collect();
    master(id::SEEK_HEAD, &seeks)
}

/// [`mka`] with a `SeekHead` in front of `children` that points at the first
/// child of each ID in `targets`, as a muxer writing a seekable file does.
/// RFC 9559: a `SeekPosition` counts from the start of the segment's data.
pub fn mka_with_seek_head(children: &[Vec<u8>], targets: &[u32]) -> Vec<u8> {
    let head_len = seek_head(&targets.iter().map(|t| (*t, 0)).collect::<Vec<_>>()).len();
    let entries: Vec<(u32, u64)> = targets
        .iter()
        .map(|target| {
            let wanted = id_bytes(*target);
            let mut at = head_len;
            for child in children {
                if child.starts_with(&wanted) {
                    return (*target, at as u64);
                }
                at += child.len();
            }
            panic!("no child {target:#x} to point at");
        })
        .collect();
    let mut all = vec![seek_head(&entries)];
    all.extend(children.iter().cloned());
    mka(&all)
}

/// [`mka`], padded with a `Void` at the end of the segment to exactly `total`
/// bytes.
pub fn mka_of_len(children: &[Vec<u8>], total: usize) -> Vec<u8> {
    let base = mka(children).len();
    let mut padded = children.to_vec();
    padded.push(void_of_total_len(total - base));
    let file = mka(&padded);
    assert_eq!(file.len(), total);
    file
}

/// `Info` with a `TimestampScale` of 1 ms, an optional `Title` and an optional
/// `Duration` (in units of the timestamp scale).
pub fn info(title: Option<&str>, duration: Option<f64>) -> Vec<u8> {
    let mut children = vec![uint(id::TIMESTAMP_SCALE, 1_000_000)];
    if let Some(title) = title {
        children.push(string(id::TITLE, title));
    }
    children.push(string(id::MUXING_APP, "tagrex-test"));
    children.push(string(id::WRITING_APP, "tagrex-test"));
    if let Some(duration) = duration {
        children.push(float64(id::DURATION, duration));
    }
    master(id::INFO, &children)
}

/// An audio `TrackEntry` of 16-bit PCM, its `TrackUID` in 8 bytes.
pub fn audio_track(number: u64, uid: u64, rate: f64, channels: u64) -> Vec<u8> {
    master(
        id::TRACK_ENTRY,
        &[
            uint(id::TRACK_NUMBER, number),
            uint_wide(id::TRACK_UID, uid, 8),
            uint(id::TRACK_TYPE, 2),
            string(id::CODEC_ID, "A_PCM/INT/LIT"),
            master(
                id::AUDIO,
                &[
                    float64(id::SAMPLING_FREQUENCY, rate),
                    uint(id::CHANNELS, channels),
                    uint(id::BIT_DEPTH, 16),
                ],
            ),
        ],
    )
}

/// A subtitle `TrackEntry` (track type 17).
pub fn subtitle_track(number: u64, uid: u64) -> Vec<u8> {
    master(
        id::TRACK_ENTRY,
        &[
            uint(id::TRACK_NUMBER, number),
            uint_wide(id::TRACK_UID, uid, 8),
            uint(id::TRACK_TYPE, 0x11),
            string(id::CODEC_ID, "S_TEXT/UTF8"),
        ],
    )
}

pub fn tracks(entries: &[Vec<u8>]) -> Vec<u8> {
    master(id::TRACKS, entries)
}

/// A `Cluster` with one `SimpleBlock` of `len` bytes of silence for `track`.
pub fn cluster(track: u8, len: usize) -> Vec<u8> {
    let mut block = vec![0x80 | track, 0x00, 0x00, 0x80];
    block.extend(std::iter::repeat_n(0u8, len));
    master(
        id::CLUSTER,
        &[uint(id::TIMESTAMP, 0), el(id::SIMPLE_BLOCK, &block)],
    )
}

/// The UID of the one audio track of [`standard_head`].
pub const AUDIO_UID: u64 = 0x5A17_C0DE_0001_0203;

/// `Info` and `Tracks` of an ordinary file: one stereo 44.1 kHz track.
pub fn standard_head(title: Option<&str>, duration_ms: Option<f64>) -> Vec<Vec<u8>> {
    vec![
        info(title, duration_ms),
        tracks(&[audio_track(1, AUDIO_UID, 44_100.0, 2)]),
    ]
}

/// A `SimpleTag` with a name and a `TagString`.
pub fn simple(name: &str, value: &str) -> Vec<u8> {
    master(
        id::SIMPLE_TAG,
        &[string(id::TAG_NAME, name), string(id::TAG_STRING, value)],
    )
}

/// A `SimpleTag` with a `TagLanguage`.
pub fn simple_lang(name: &str, language: &str, value: &str) -> Vec<u8> {
    master(
        id::SIMPLE_TAG,
        &[
            string(id::TAG_NAME, name),
            string(id::TAG_LANGUAGE, language),
            string(id::TAG_STRING, value),
        ],
    )
}

/// A `SimpleTag` with a `TagBinary` and no `TagString`.
pub fn simple_binary(name: &str, data: &[u8]) -> Vec<u8> {
    master(
        id::SIMPLE_TAG,
        &[string(id::TAG_NAME, name), el(id::TAG_BINARY, data)],
    )
}

/// A `SimpleTag` with a value and `SimpleTag`s nested in it.
pub fn simple_nested(name: &str, value: &str, nested: &[Vec<u8>]) -> Vec<u8> {
    let mut children = vec![string(id::TAG_NAME, name), string(id::TAG_STRING, value)];
    children.extend(nested.iter().cloned());
    master(id::SIMPLE_TAG, &children)
}

/// `Targets` with a `TargetTypeValue`.
pub fn targets_level(level: u64) -> Vec<u8> {
    master(id::TARGETS, &[uint(id::TARGET_TYPE_VALUE, level)])
}

/// `Targets` with a `TargetTypeValue` and its `TargetType` string.
pub fn targets_level_named(level: u64, name: &str) -> Vec<u8> {
    master(
        id::TARGETS,
        &[
            uint(id::TARGET_TYPE_VALUE, level),
            string(id::TARGET_TYPE, name),
        ],
    )
}

/// `Targets` with only a `TargetType` string.
pub fn targets_named(name: &str) -> Vec<u8> {
    master(id::TARGETS, &[string(id::TARGET_TYPE, name)])
}

/// Empty `Targets`, as the common muxer writes for the file's own tags.
pub fn targets_empty() -> Vec<u8> {
    master(id::TARGETS, &[])
}

/// `Targets` limited to one UID element (`TagTrackUID`, `TagChapterUID`...).
pub fn targets_uid(uid_id: u32, uid: u64) -> Vec<u8> {
    master(id::TARGETS, &[uint(uid_id, uid)])
}

/// A `Tag`: its `Targets`, then its `SimpleTag`s.
pub fn tag(targets: Vec<u8>, simples: &[Vec<u8>]) -> Vec<u8> {
    let mut children = vec![targets];
    children.extend(simples.iter().cloned());
    master(id::TAG, &children)
}

pub fn tags(tags: &[Vec<u8>]) -> Vec<u8> {
    master(id::TAGS, tags)
}

/// One `AttachedFile`.
pub fn attached_file(name: &str, media_type: &str, uid: u64, data: &[u8]) -> Vec<u8> {
    master(
        id::ATTACHED_FILE,
        &[
            string(id::FILE_NAME, name),
            string(id::FILE_MEDIA_TYPE, media_type),
            el(id::FILE_DATA, data),
            uint(id::FILE_UID, uid),
        ],
    )
}

pub fn attachments(files: &[Vec<u8>]) -> Vec<u8> {
    master(id::ATTACHMENTS, files)
}

/// A small stand-in for a JPEG image: its markers and a few bytes.
pub fn jpeg_bytes(seed: u8) -> Vec<u8> {
    let mut out = vec![
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00,
    ];
    out.extend((0..40u8).map(|i| i.wrapping_mul(7).wrapping_add(seed)));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

/// A small stand-in for a PNG image: its signature and a few bytes.
pub fn png_bytes(seed: u8) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend((0..40u8).map(|i| i.wrapping_mul(13).wrapping_add(seed)));
    out
}

/// Where the first element with `id` starts in `file`, searched as bytes.
/// The fixtures are small and their IDs do not occur in their values.
pub fn find_id(file: &[u8], id: u32) -> usize {
    let needle = id_bytes(id);
    file.windows(needle.len())
        .position(|window| window == needle.as_slice())
        .unwrap_or_else(|| panic!("no element {id:#x} in the fixture"))
}

/// Where the `n`-th element with `id` starts in `file`.
pub fn find_nth_id(file: &[u8], id: u32, n: usize) -> usize {
    let needle = id_bytes(id);
    file.windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle.as_slice())
        .map(|(at, _)| at)
        .nth(n)
        .unwrap_or_else(|| panic!("no element {id:#x} number {n} in the fixture"))
}

/// A unique path in the temp directory for one fixture.
pub fn temp_path(prefix: &str, name: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("tagrex-{prefix}-{}-{n}-{name}", std::process::id()))
}

/// Write `bytes` to a fresh temp file named `name` and return its path.
pub fn write_temp(prefix: &str, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = temp_path(prefix, name);
    std::fs::write(&path, bytes).unwrap();
    path
}
