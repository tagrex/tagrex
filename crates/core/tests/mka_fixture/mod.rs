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

    pub const CUES: u32 = 0x1C53_BB6B;
    pub const CUE_POINT: u32 = 0xBB;
    pub const CUE_TIME: u32 = 0xB3;
    pub const CUE_TRACK_POSITIONS: u32 = 0xB7;
    pub const CUE_TRACK: u32 = 0xF7;
    pub const CUE_CLUSTER_POSITION: u32 = 0xF1;

    pub const CHAPTERS: u32 = 0x1043_A770;
    pub const EDITION_ENTRY: u32 = 0x45B9;
    pub const EDITION_UID: u32 = 0x45BC;
    pub const CHAPTER_ATOM: u32 = 0xB6;
    pub const CHAPTER_UID: u32 = 0x73C4;
    pub const CHAPTER_TIME_START: u32 = 0x91;
    pub const CHAPTER_DISPLAY: u32 = 0x80;
    pub const CHAP_STRING: u32 = 0x85;
    pub const CHAP_LANGUAGE: u32 = 0x437C;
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

/// One `AttachedFile` with a `FileDescription` (#1025).
pub fn attached_file_described(
    name: &str,
    media_type: &str,
    uid: u64,
    data: &[u8],
    description: &str,
) -> Vec<u8> {
    master(
        id::ATTACHED_FILE,
        &[
            string(id::FILE_DESCRIPTION, description),
            string(id::FILE_NAME, name),
            string(id::FILE_MEDIA_TYPE, media_type),
            el(id::FILE_DATA, data),
            uint(id::FILE_UID, uid),
        ],
    )
}

/// A stand-in for a JPEG image of exactly `len` bytes: its start and end
/// markers around bytes that differ with `seed`.
pub fn jpeg_of_len(seed: u8, len: usize) -> Vec<u8> {
    assert!(len >= 4);
    let mut out = vec![0xFF, 0xD8];
    out.extend((0..len - 4).map(|i| (i as u8).wrapping_mul(29).wrapping_add(seed)));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

/// A stand-in for a PNG image of exactly `len` bytes: its signature, then
/// bytes that differ with `seed`.
pub fn png_of_len(seed: u8, len: usize) -> Vec<u8> {
    assert!(len >= 8);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend((0..len - 8).map(|i| (i as u8).wrapping_mul(17).wrapping_add(seed)));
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

// ---------------------------------------------------------------------------
// More building blocks, for the write tests (#1024)
// ---------------------------------------------------------------------------

/// A `Cluster` with a `CRC-32`, as the common muxer writes it: its timestamp
/// and one `SimpleBlock` of `payload` for `track`.
pub fn cluster_with(track: u8, timestamp: u64, payload: &[u8]) -> Vec<u8> {
    let mut block = vec![0x80 | track, 0x00, 0x00, 0x80];
    block.extend_from_slice(payload);
    master_with_crc(
        id::CLUSTER,
        &[uint(id::TIMESTAMP, timestamp), el(id::SIMPLE_BLOCK, &block)],
    )
}

/// `n` bytes that differ from one cluster to the next, so that a cluster
/// moved into the place of another one shows.
pub fn audio_bytes(seed: u8, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// `Cues` with one `CuePoint` per `(time, cluster position)`, each position
/// in 8 bytes so the size does not depend on the positions. A position
/// counts from the start of the segment's data (RFC 9559).
pub fn cues(points: &[(u64, u64)]) -> Vec<u8> {
    let points: Vec<Vec<u8>> = points
        .iter()
        .map(|(time, position)| {
            master(
                id::CUE_POINT,
                &[
                    uint(id::CUE_TIME, *time),
                    master(
                        id::CUE_TRACK_POSITIONS,
                        &[
                            uint(id::CUE_TRACK, 1),
                            uint_wide(id::CUE_CLUSTER_POSITION, *position, 8),
                        ],
                    ),
                ],
            )
        })
        .collect();
    master_with_crc(id::CUES, &points)
}

/// `Chapters` with one edition of one chapter whose UID is `chapter_uid`.
pub fn chapters(edition_uid: u64, chapter_uid: u64, name: &str) -> Vec<u8> {
    master_with_crc(
        id::CHAPTERS,
        &[master(
            id::EDITION_ENTRY,
            &[
                uint(id::EDITION_UID, edition_uid),
                master(
                    id::CHAPTER_ATOM,
                    &[
                        uint(id::CHAPTER_UID, chapter_uid),
                        uint(id::CHAPTER_TIME_START, 0),
                        master(
                            id::CHAPTER_DISPLAY,
                            &[
                                string(id::CHAP_STRING, name),
                                string(id::CHAP_LANGUAGE, "eng"),
                            ],
                        ),
                    ],
                ),
            ],
        )],
    )
}

/// The children of a segment: a `SeekHead` that points at the first child of
/// each ID in `targets`, then `children`, with every `Cues` among them
/// pointing at the clusters in their order. `cue_times` gives the time of
/// each cluster's cue point; a `Cues` child is replaced by a real one.
pub fn segment_children(children: &[Vec<u8>], targets: &[u32], cue_times: &[u64]) -> Vec<Vec<u8>> {
    let head_len = if targets.is_empty() {
        0
    } else {
        seek_head(&targets.iter().map(|t| (*t, 0)).collect::<Vec<_>>()).len()
    };
    let cluster_id = id_bytes(id::CLUSTER);
    let cues_id = id_bytes(id::CUES);
    // The positions of the clusters, which do not depend on the size of the
    // cues: every cue position is 8 bytes wide.
    let mut at = head_len;
    let mut cluster_positions = Vec::new();
    for child in children {
        if child.starts_with(&cluster_id) {
            cluster_positions.push(at as u64);
        }
        at += child.len();
    }
    let points: Vec<(u64, u64)> = cluster_positions
        .iter()
        .enumerate()
        .map(|(i, position)| {
            (
                cue_times.get(i).copied().unwrap_or(i as u64 * 1000),
                *position,
            )
        })
        .collect();
    let children: Vec<Vec<u8>> = children
        .iter()
        .map(|child| {
            if child.starts_with(&cues_id) {
                let real = cues(&points);
                assert_eq!(real.len(), child.len(), "put cues(&[..]) of the same count");
                real
            } else {
                child.clone()
            }
        })
        .collect();
    if targets.is_empty() {
        return children;
    }
    let entries: Vec<(u32, u64)> = targets
        .iter()
        .map(|target| {
            let wanted = id_bytes(*target);
            let mut at = head_len;
            for child in &children {
                if child.starts_with(&wanted) {
                    return (*target, at as u64);
                }
                at += child.len();
            }
            panic!("no child {target:#x} to point at");
        })
        .collect();
    let mut all = vec![seek_head(&entries)];
    all.extend(children);
    all
}

/// [`mka`] with the segment size written in exactly `len` bytes.
pub fn mka_with_segment_size_len(children: &[Vec<u8>], len: usize) -> Vec<u8> {
    let body = children.concat();
    let mut out = ebml_header();
    out.extend(el_with_size(
        id::SEGMENT,
        &size_vint_of_len(body.len() as u64, len),
        &body,
    ));
    out
}

// ---------------------------------------------------------------------------
// Reading the structure back, to check what a write did (#1024)
// ---------------------------------------------------------------------------

/// The master elements the structure reader goes into.
pub const MASTERS: &[u32] = &[
    id::EBML,
    id::SEGMENT,
    id::SEEK_HEAD,
    id::SEEK,
    id::INFO,
    id::TRACKS,
    id::TRACK_ENTRY,
    id::AUDIO,
    id::CLUSTER,
    id::CUES,
    id::CUE_POINT,
    id::CUE_TRACK_POSITIONS,
    id::CHAPTERS,
    id::EDITION_ENTRY,
    id::CHAPTER_ATOM,
    id::CHAPTER_DISPLAY,
    id::TAGS,
    id::TAG,
    id::TARGETS,
    id::SIMPLE_TAG,
    id::ATTACHMENTS,
    id::ATTACHED_FILE,
];

/// One element of a file, as RFC 8794 lays it out: where it starts, where
/// its data starts and where it ends.
#[derive(Debug, Clone)]
pub struct Node {
    pub id: u32,
    pub start: usize,
    pub data: usize,
    pub end: usize,
    pub unknown_size: bool,
    pub children: Vec<Node>,
}

impl Node {
    /// The whole element: ID, size and data.
    pub fn bytes<'a>(&self, file: &'a [u8]) -> &'a [u8] {
        &file[self.start..self.end]
    }

    pub fn body<'a>(&self, file: &'a [u8]) -> &'a [u8] {
        &file[self.data..self.end]
    }

    /// The bytes of the size field.
    pub fn size_field<'a>(&self, file: &'a [u8]) -> &'a [u8] {
        &file[self.start + id_bytes(self.id).len()..self.data]
    }

    pub fn all(&self, id: u32) -> Vec<&Node> {
        self.children.iter().filter(|c| c.id == id).collect()
    }

    pub fn first(&self, id: u32) -> Option<&Node> {
        self.children.iter().find(|c| c.id == id)
    }

    pub fn uint(&self, file: &[u8]) -> u64 {
        self.body(file)
            .iter()
            .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte))
    }

    /// A string value, without the NUL padding RFC 8794 allows at its end.
    pub fn text(&self, file: &[u8]) -> String {
        let body = self.body(file);
        let len = body.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1);
        String::from_utf8(body[..len].to_vec()).expect("a string element is UTF-8")
    }
}

/// The elements of `file`, strictly: an ID or a size that is not valid, or an
/// element that runs past its parent or the end of the file, is an error.
/// Only a `Segment` and a `Cluster` may have an unknown size. A `Segment`
/// then runs to the end of its parent; a `Cluster` ends where an element that
/// is a child of a `Segment` starts (RFC 9559, section 6.2), or at the end of
/// its parent.
pub fn parse_ebml(file: &[u8]) -> Result<Vec<Node>, String> {
    parse_level(file, 0, file.len(), 0, MASTERS)
}

/// [`parse_ebml`] without going into clusters, for a file with very many
/// blocks.
pub fn parse_ebml_shallow(file: &[u8]) -> Result<Vec<Node>, String> {
    let masters: Vec<u32> = MASTERS
        .iter()
        .copied()
        .filter(|id| *id != id::CLUSTER)
        .collect();
    parse_level(file, 0, file.len(), 0, &masters)
}

/// The children of a `Segment`, which end a `Cluster` of unknown size.
const SEGMENT_LEVEL: [u32; 8] = [
    id::SEEK_HEAD,
    id::INFO,
    id::TRACKS,
    id::CLUSTER,
    id::CUES,
    id::CHAPTERS,
    id::TAGS,
    id::ATTACHMENTS,
];

/// Where a `Cluster` of unknown size whose data starts at `pos` ends.
fn unknown_cluster_end(file: &[u8], mut pos: usize, end: usize) -> Result<usize, String> {
    while pos < end {
        let id_len = file[pos].leading_zeros() as usize + 1;
        if id_len > 4 || pos + id_len >= end {
            return Err(format!("invalid ID at {pos}"));
        }
        let id = file[pos..pos + id_len]
            .iter()
            .fold(0u32, |acc, b| (acc << 8) | u32::from(*b));
        if SEGMENT_LEVEL.contains(&id) {
            return Ok(pos);
        }
        let size_at = pos + id_len;
        let size_len = file[size_at].leading_zeros() as usize + 1;
        if size_len > 8 || size_at + size_len > end {
            return Err(format!("invalid size for {id:#x} at {pos}"));
        }
        let mut value = u64::from(file[size_at]) & ((1u64 << (8 - size_len)) - 1);
        for byte in &file[size_at + 1..size_at + size_len] {
            value = (value << 8) | u64::from(*byte);
        }
        pos = (size_at + size_len)
            .checked_add(usize::try_from(value).map_err(|_| "size too big".to_string())?)
            .filter(|next| *next <= end)
            .ok_or_else(|| format!("{id:#x} at {pos} runs past {end}"))?;
    }
    Ok(end)
}

fn parse_level(
    file: &[u8],
    mut pos: usize,
    end: usize,
    depth: usize,
    masters: &[u32],
) -> Result<Vec<Node>, String> {
    if depth > 32 {
        return Err("nested too deep".to_string());
    }
    let mut out = Vec::new();
    while pos < end {
        let first = file[pos];
        let id_len = first.leading_zeros() as usize + 1;
        if id_len > 4 || pos + id_len > end {
            return Err(format!("invalid ID at {pos}"));
        }
        let id = file[pos..pos + id_len]
            .iter()
            .fold(0u32, |acc, b| (acc << 8) | u32::from(*b));
        let size_at = pos + id_len;
        let Some(&size_first) = file.get(size_at).filter(|_| size_at < end) else {
            return Err(format!("no size for {id:#x} at {pos}"));
        };
        let size_len = size_first.leading_zeros() as usize + 1;
        if size_len > 8 || size_at + size_len > end {
            return Err(format!("invalid size for {id:#x} at {pos}"));
        }
        let mut value = u64::from(size_first) & ((1u64 << (8 - size_len)) - 1);
        for byte in &file[size_at + 1..size_at + size_len] {
            value = (value << 8) | u64::from(*byte);
        }
        let unknown = value == (1u64 << (7 * size_len)) - 1;
        let data = size_at + size_len;
        let element_end = if unknown {
            match id {
                id::SEGMENT => end,
                id::CLUSTER => unknown_cluster_end(file, data, end)?,
                _ => return Err(format!("unknown size of {id:#x} at {pos}")),
            }
        } else {
            let element_end = data
                .checked_add(usize::try_from(value).map_err(|_| "size too big".to_string())?)
                .ok_or_else(|| "size too big".to_string())?;
            if element_end > end {
                return Err(format!(
                    "{id:#x} at {pos} runs to {element_end}, past {end}"
                ));
            }
            element_end
        };
        let children = if masters.contains(&id) {
            parse_level(file, data, element_end, depth + 1, masters)?
        } else {
            Vec::new()
        };
        out.push(Node {
            id,
            start: pos,
            data,
            end: element_end,
            unknown_size: unknown,
            children,
        });
        pos = element_end;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Files with everything a write must keep (#1024)
// ---------------------------------------------------------------------------

pub const EDITION_UID_1: u64 = 0x0ED1_0000_0000_0001;
pub const CHAPTER_UID_1: u64 = 0x0C4A_7000_0000_0001;
pub const COVER_UID: u64 = 0xA77A_C000_0000_0001;
pub const NOTES_UID: u64 = 0xA77A_C000_0000_0002;

/// `Info` with a `CRC-32`, as the common muxer writes it. 185 s long.
pub fn info_with_crc(title: Option<&str>) -> Vec<u8> {
    let mut children = vec![uint(id::TIMESTAMP_SCALE, 1_000_000)];
    if let Some(title) = title {
        children.push(string(id::TITLE, title));
    }
    children.push(string(id::MUXING_APP, "tagrex-test-mux"));
    children.push(string(id::WRITING_APP, "tagrex-test-app"));
    children.push(float64(id::DURATION, 185_000.0));
    master_with_crc(id::INFO, &children)
}

pub fn tracks_with_crc() -> Vec<u8> {
    master_with_crc(id::TRACKS, &[audio_track(1, AUDIO_UID, 44_100.0, 2)])
}

/// A cover and a text file, the cover tagged by a `Tag` limited to its UID.
pub fn attachments_with_crc() -> Vec<u8> {
    master_with_crc(
        id::ATTACHMENTS,
        &[
            attached_file("cover.jpg", "image/jpeg", COVER_UID, &jpeg_bytes(5)),
            attached_file("notes.txt", "text/plain", NOTES_UID, b"liner notes"),
        ],
    )
}

/// Two clusters with different audio.
pub fn two_clusters() -> Vec<Vec<u8>> {
    vec![
        cluster_with(1, 0, &audio_bytes(1, 300)),
        cluster_with(1, 1000, &audio_bytes(2, 300)),
    ]
}

/// A stand-in for the `Cues` of [`two_clusters`], for [`segment_children`].
pub fn cues_of_two() -> Vec<u8> {
    cues(&[(0, 0), (1000, 0)])
}

/// The cue times of [`two_clusters`].
pub const CUE_TIMES: [u64; 2] = [0, 1000];

/// The `Tag` a muxer writes for the audio track: statistics only.
pub fn statistics_tag() -> Vec<u8> {
    tag(
        targets_uid(id::TAG_TRACK_UID, AUDIO_UID),
        &[
            simple("BPS", "1411200"),
            simple("DURATION", "00:03:05.000000000"),
            simple("_STATISTICS_WRITING_APP", "tagrex-test-mux"),
            simple("_STATISTICS_TAGS", "BPS DURATION"),
        ],
    )
}

pub fn chapter_tag() -> Vec<u8> {
    tag(
        targets_uid(id::TAG_CHAPTER_UID, CHAPTER_UID_1),
        &[simple("TITLE", "Chapter Name")],
    )
}

pub fn attachment_tag() -> Vec<u8> {
    tag(
        targets_uid(id::TAG_ATTACHMENT_UID, COVER_UID),
        &[simple("DESCRIPTION", "Front of the sleeve")],
    )
}

/// A file and the `SimpleTag`s in it that a write of the fields it names
/// must keep, in their order.
pub struct Rich {
    pub bytes: Vec<u8>,
    pub kept_simples: Vec<Vec<u8>>,
}

/// A file in the standard layout with every kind of element: a `SeekHead`
/// with a `Void` after it that leaves room for its entries to change,
/// `Info`, `Tracks`, `Chapters`, `Attachments`, `Tags` with levels 50 and
/// 30, a title in another language, a nested and a binary `SimpleTag`, tags
/// limited to UIDs, two clusters and `Cues`. A write of the title, artist,
/// album, genre, comment or year keeps `kept_simples`.
pub fn rich_standard(unknown_size: bool) -> Rich {
    let german = simple_lang("TITLE", "ger", "Der Titel");
    let composer = simple_nested(
        "COMPOSER",
        "Track Composer",
        &[simple("SORT_WITH", "Composer, Track")],
    );
    let icon = simple_binary("ICON", &png_bytes(7));
    let mood = simple("MOOD", "Calm");
    let tags_element = master_with_crc(
        id::TAGS,
        &[
            statistics_tag(),
            tag(
                targets_level_named(50, "ALBUM"),
                &[
                    simple("TITLE", "The Album"),
                    simple("ARTIST", "Album Artist"),
                    simple("TOTAL_PARTS", "12"),
                    simple("DATE_RELEASED", "2019-05-03"),
                    simple("LABEL", "Label One"),
                ],
            ),
            tag(
                targets_level_named(30, "TRACK"),
                &[
                    simple("TITLE", "Track Title"),
                    german.clone(),
                    simple("ARTIST", "Track Artist"),
                    simple("PART_NUMBER", "3"),
                    composer.clone(),
                    icon.clone(),
                    mood.clone(),
                ],
            ),
            chapter_tag(),
            attachment_tag(),
        ],
    );
    let mut children = vec![
        void_of_total_len(64),
        info_with_crc(Some("Info Title Of A Standard File")),
        tracks_with_crc(),
        chapters(EDITION_UID_1, CHAPTER_UID_1, "Intro"),
        attachments_with_crc(),
        tags_element,
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let children = segment_children(
        &children,
        &[
            id::INFO,
            id::TRACKS,
            id::CHAPTERS,
            id::ATTACHMENTS,
            id::TAGS,
            id::CUES,
        ],
        &CUE_TIMES,
    );
    Rich {
        bytes: if unknown_size {
            mka_unknown_segment_size(&children)
        } else {
            mka(&children)
        },
        kept_simples: vec![german, composer, icon, mood],
    }
}

/// A file in the common encoder layout, the way `ffmpeg -metadata` lays one
/// out: a `SeekHead` and a `Void` it reserves, the title in `Info`, one tag
/// with empty `Targets` and one for the audio track, then clusters and
/// `Cues`. It also has an album in another language, a binary `SimpleTag`, a
/// chapter, attachments and tags limited to their UIDs. A write of the
/// title, artist, album, genre, comment or year keeps `kept_simples`.
pub fn rich_common(unknown_size: bool) -> Rich {
    let japanese = simple_lang("ALBUM", "jpn", "アルバム");
    let icon = simple_binary("ICON", &png_bytes(9));
    let encoder = simple("ENCODER", "Lavf61.7.100");
    let tags_element = master_with_crc(
        id::TAGS,
        &[
            tag(
                targets_empty(),
                &[
                    simple("ARTIST", "Artist A"),
                    simple("ALBUM", "Album X"),
                    japanese.clone(),
                    simple("PART_NUMBER", "3/12"),
                    simple("DISC", "1/2"),
                    simple("DATE", "2019"),
                    icon.clone(),
                    encoder.clone(),
                ],
            ),
            tag(
                targets_uid(id::TAG_TRACK_UID, AUDIO_UID),
                &[
                    simple("ENCODER", "Lavc61.19.100 pcm_s16le"),
                    simple("DURATION", "00:03:05.000000000"),
                ],
            ),
            chapter_tag(),
            attachment_tag(),
        ],
    );
    let mut children = vec![
        void_of_total_len(64),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        chapters(EDITION_UID_1, CHAPTER_UID_1, "Intro"),
        attachments_with_crc(),
        tags_element,
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let children = segment_children(
        &children,
        &[
            id::INFO,
            id::TRACKS,
            id::CHAPTERS,
            id::ATTACHMENTS,
            id::TAGS,
            id::CUES,
        ],
        &CUE_TIMES,
    );
    Rich {
        bytes: if unknown_size {
            mka_unknown_segment_size(&children)
        } else {
            mka(&children)
        },
        kept_simples: vec![japanese, icon, encoder],
    }
}

// ---------------------------------------------------------------------------
// What a write must keep (#1024, "What stays")
// ---------------------------------------------------------------------------

/// The EBML header and the one `Segment` of a parsed file. Panics, naming
/// `label`, when the file does not parse strictly or has anything else at
/// its top level.
pub fn header_and_segment(file: &[u8], label: &str) -> (Node, Node) {
    header_and_segment_then(file, label, |_| false)
}

/// [`header_and_segment`] with elements after the `Segment` allowed when
/// `allowed` says so of their ID.
pub fn header_and_segment_then(
    file: &[u8],
    label: &str,
    allowed: impl Fn(u32) -> bool,
) -> (Node, Node) {
    let top = parse_ebml(file).unwrap_or_else(|error| panic!("{label}: {error}"));
    let ids: Vec<u32> = top.iter().map(|node| node.id).collect();
    assert!(
        ids.len() >= 2
            && ids[0] == id::EBML
            && ids[1] == id::SEGMENT
            && ids[2..].iter().all(|id| allowed(*id)),
        "{label}: the file is not one EBML header and one Segment: {ids:x?}"
    );
    (top[0].clone(), top[1].clone())
}

/// The bytes of every child of `segment` with `id`, in order.
pub fn segment_elements(file: &[u8], segment: &Node, element: u32) -> Vec<Vec<u8>> {
    segment
        .all(element)
        .iter()
        .map(|node| node.bytes(file).to_vec())
        .collect()
}

/// Every `CRC-32` in the file is the first child of its parent and holds
/// the CRC of the rest of the parent's data (RFC 8794, section 11.3.1).
pub fn assert_crcs(file: &[u8], node: &Node, label: &str) {
    for (index, child) in node.children.iter().enumerate() {
        if child.id == id::CRC32 {
            assert_eq!(index, 0, "{label}: a CRC-32 that is not the first child");
            let stored = child.body(file);
            assert_eq!(
                stored.len(),
                4,
                "{label}: a CRC-32 of {} bytes",
                stored.len()
            );
            let stored = u32::from_le_bytes([stored[0], stored[1], stored[2], stored[3]]);
            let actual = crc32(&file[child.end..node.end]);
            assert_eq!(
                stored, actual,
                "{label}: the CRC-32 of element {:#x} at {} is wrong",
                node.id, node.start
            );
        }
        assert_crcs(file, child, label);
    }
}

/// Every `Seek` of every `SeekHead` points at the start of an element of the
/// segment with the ID it names.
pub fn assert_seeks(file: &[u8], segment: &Node, label: &str) {
    for head in segment.all(id::SEEK_HEAD) {
        for seek in head.all(id::SEEK) {
            let target = seek
                .first(id::SEEK_ID)
                .map(|n| n.uint(file) as u32)
                .unwrap_or_else(|| panic!("{label}: a Seek without a SeekID"));
            let position = seek
                .first(id::SEEK_POSITION)
                .map(|n| n.uint(file))
                .unwrap_or_else(|| panic!("{label}: a Seek without a SeekPosition"));
            let at = segment.data as u64 + position;
            let found = segment.children.iter().find(|c| c.start as u64 == at);
            assert_eq!(
                found.map(|c| c.id),
                Some(target),
                "{label}: the SeekHead entry for {target:#x} points at {at}, \
                 where that element is not"
            );
        }
    }
}

/// The children of `Info` that a write keeps: all but `Title`, `CRC-32` and
/// `Void`.
pub fn info_kept(file: &[u8], segment: &Node) -> Vec<Vec<u8>> {
    segment
        .all(id::INFO)
        .iter()
        .flat_map(|info| info.children.iter())
        .filter(|c| !matches!(c.id, id::TITLE | id::CRC32 | id::VOID))
        .map(|c| c.bytes(file).to_vec())
        .collect()
}

/// The `Info` `Title`, if any.
pub fn info_title_of(file: &[u8], segment: &Node) -> Option<String> {
    segment
        .all(id::INFO)
        .iter()
        .flat_map(|info| info.all(id::TITLE))
        .map(|title| title.text(file))
        .next()
}

/// For each `CuePoint`, its time and the index of the cluster it points at
/// (`None` when it points at no cluster start).
pub fn cue_targets(file: &[u8], segment: &Node) -> Vec<(u64, Option<usize>)> {
    let clusters: Vec<u64> = segment
        .all(id::CLUSTER)
        .iter()
        .map(|c| (c.start - segment.data) as u64)
        .collect();
    let mut out = Vec::new();
    for cues in segment.all(id::CUES) {
        for point in cues.all(id::CUE_POINT) {
            let time = point.first(id::CUE_TIME).map_or(0, |n| n.uint(file));
            for positions in point.all(id::CUE_TRACK_POSITIONS) {
                let position = positions
                    .first(id::CUE_CLUSTER_POSITION)
                    .map_or(u64::MAX, |n| n.uint(file));
                out.push((time, clusters.iter().position(|c| *c == position)));
            }
        }
    }
    out
}

/// The `Tag`s limited to a UID, as bytes, in order.
pub fn uid_tags(file: &[u8], segment: &Node) -> Vec<Vec<u8>> {
    let uid_ids = [
        id::TAG_TRACK_UID,
        id::TAG_EDITION_UID,
        id::TAG_CHAPTER_UID,
        id::TAG_ATTACHMENT_UID,
    ];
    segment
        .all(id::TAGS)
        .iter()
        .flat_map(|tags| tags.all(id::TAG))
        .filter(|tag| {
            tag.first(id::TARGETS)
                .is_some_and(|t| t.children.iter().any(|c| uid_ids.contains(&c.id)))
        })
        .map(|tag| tag.bytes(file).to_vec())
        .collect()
}

/// Every `SimpleTag` that is a child of a `Tag`, as bytes, in file order.
pub fn simple_tag_bytes(file: &[u8], segment: &Node) -> Vec<Vec<u8>> {
    segment
        .all(id::TAGS)
        .iter()
        .flat_map(|tags| tags.all(id::TAG))
        .flat_map(|tag| tag.all(id::SIMPLE_TAG))
        .map(|simple| simple.bytes(file).to_vec())
        .collect()
}

/// `wanted` appears in `all`, each one whole, in the same order.
pub fn assert_in_order(all: &[Vec<u8>], wanted: &[Vec<u8>], label: &str) {
    let mut rest = all.iter();
    for (n, item) in wanted.iter().enumerate() {
        assert!(
            rest.any(|candidate| candidate == item),
            "{label}: kept element {n} is gone, changed or out of order"
        );
    }
}

/// Everything "What stays" in #1024 names, except the `SimpleTag`s and
/// `Tag`s, which depend on the write:
/// - the EBML header;
/// - one `Segment`, whose size is right, and an unknown size stays unknown;
/// - every `CRC-32` right, every `SeekHead` entry pointing at its element;
/// - `Info` except `Title`, `Tracks`, `Chapters`, `Attachments` and every
///   `Cluster` byte for byte, in their order;
/// - `Cues` pointing at the same clusters as before, byte for byte when no
///   cluster moved.
pub fn assert_structure_kept(before: &[u8], after: &[u8], label: &str) {
    structure_kept(before, after, label, false);
}

/// [`assert_structure_kept`] for a file that had elements after its
/// `Segment` before the write, as an interrupted write leaves: after the
/// write only `Void` may follow the `Segment`.
pub fn assert_structure_kept_after_trailing(before: &[u8], after: &[u8], label: &str) {
    structure_kept(before, after, label, true);
}

/// [`assert_structure_kept`] for a cover write (#1025), which changes the
/// `Attachments`: everything else it names, and `Tags` byte for byte too.
pub fn assert_structure_kept_but_attachments(before: &[u8], after: &[u8], label: &str) {
    structure_kept_but_attachments(before, after, label, false);
}

/// [`assert_structure_kept_but_attachments`] for a file that had elements
/// after its `Segment` before the write: after the write only `Void` may
/// follow the `Segment`.
pub fn assert_structure_kept_but_attachments_after_trailing(
    before: &[u8],
    after: &[u8],
    label: &str,
) {
    structure_kept_but_attachments(before, after, label, true);
}

fn structure_kept_but_attachments(before: &[u8], after: &[u8], label: &str, trailing: bool) {
    structure_kept_with(before, after, label, trailing, false);
    let (_, segment_before) = header_and_segment_then(before, label, |_| trailing);
    let (_, segment_after) = header_and_segment_then(after, label, |id| trailing && id == id::VOID);
    assert!(
        segment_elements(before, &segment_before, id::TAGS)
            == segment_elements(after, &segment_after, id::TAGS),
        "{label}: Tags changed"
    );
    assert!(
        info_title_of(before, &segment_before) == info_title_of(after, &segment_after),
        "{label}: the Info Title changed"
    );
}

fn structure_kept(before: &[u8], after: &[u8], label: &str, trailing: bool) {
    structure_kept_with(before, after, label, trailing, true);
}

fn structure_kept_with(
    before: &[u8],
    after: &[u8],
    label: &str,
    trailing: bool,
    attachments: bool,
) {
    let (header_before, segment_before) =
        header_and_segment_then(before, &format!("{label} (before)"), |_| trailing);
    let (header_after, segment_after) =
        header_and_segment_then(after, label, |id| trailing && id == id::VOID);
    assert!(
        header_before.bytes(before) == header_after.bytes(after),
        "{label}: the EBML header changed"
    );
    assert_eq!(
        segment_before.unknown_size, segment_after.unknown_size,
        "{label}: the segment size changed between known and unknown"
    );
    // An unknown size is the all-ones value, which the parser reports as such.
    if !segment_after.unknown_size && !trailing {
        assert_eq!(
            segment_after.end,
            after.len(),
            "{label}: the segment size does not reach the end of the file"
        );
    }
    assert_crcs(after, &segment_after, label);
    assert_seeks(after, &segment_after, label);
    assert_eq!(
        segment_after.all(id::INFO).len(),
        1,
        "{label}: not one Info"
    );
    assert!(
        info_kept(before, &segment_before) == info_kept(after, &segment_after),
        "{label}: Info changed in more than its Title"
    );
    for (element, name) in [
        (id::TRACKS, "Tracks"),
        (id::CHAPTERS, "Chapters"),
        (id::ATTACHMENTS, "Attachments"),
        (id::CLUSTER, "a Cluster"),
    ] {
        if element == id::ATTACHMENTS && !attachments {
            continue;
        }
        assert!(
            segment_elements(before, &segment_before, element)
                == segment_elements(after, &segment_after, element),
            "{label}: {name} changed"
        );
    }
    let targets_before = cue_targets(before, &segment_before);
    let targets_after = cue_targets(after, &segment_after);
    assert_eq!(
        targets_before, targets_after,
        "{label}: the Cues no longer point at the same clusters"
    );
    let cluster_offsets = |segment: &Node| -> Vec<usize> {
        segment
            .all(id::CLUSTER)
            .iter()
            .map(|c| c.start - segment.data)
            .collect()
    };
    if cluster_offsets(&segment_before) == cluster_offsets(&segment_after) {
        assert!(
            segment_elements(before, &segment_before, id::CUES)
                == segment_elements(after, &segment_after, id::CUES),
            "{label}: the Cues changed though no cluster moved"
        );
    }
}

// ---------------------------------------------------------------------------
// The attachments of a written file, read strictly (#1025)
// ---------------------------------------------------------------------------

/// One `AttachedFile` as the strict reader sees it: each child that RFC 9559
/// names for it, and how many of each the element has.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentView {
    pub name: Option<String>,
    pub media_type: Option<String>,
    pub description: Option<String>,
    pub data: Option<Vec<u8>>,
    pub uid: Option<u64>,
    /// How many `FileName`, `FileMediaType`, `FileData` and `FileUID`
    /// children it has, in that order. RFC 9559 wants exactly one of each.
    pub counts: [usize; 4],
    /// How many `FileDescription` children it has (at most one).
    pub descriptions: usize,
    /// The whole element, as bytes.
    pub bytes: Vec<u8>,
}

impl AttachmentView {
    /// Whether the app reads it as a cover (#1023): a JPEG or PNG image.
    pub fn is_image(&self) -> bool {
        matches!(
            self.media_type.as_deref(),
            Some("image/jpeg" | "image/png" | "image/jpg")
        )
    }
}

/// Every `AttachedFile` of every `Attachments` element of the segment, in
/// file order. Elements after the segment are not read.
pub fn attachment_views(file: &[u8]) -> Vec<AttachmentView> {
    let (_, segment) = header_and_segment_then(file, "attachment views", |_| true);
    let mut out = Vec::new();
    for attachments in segment.all(id::ATTACHMENTS) {
        for attached in attachments.all(id::ATTACHED_FILE) {
            let text = |element: u32| attached.first(element).map(|n| n.text(file));
            out.push(AttachmentView {
                name: text(id::FILE_NAME),
                media_type: text(id::FILE_MEDIA_TYPE),
                description: text(id::FILE_DESCRIPTION),
                data: attached.first(id::FILE_DATA).map(|n| n.body(file).to_vec()),
                uid: attached.first(id::FILE_UID).map(|n| n.uint(file)),
                counts: [
                    attached.all(id::FILE_NAME).len(),
                    attached.all(id::FILE_MEDIA_TYPE).len(),
                    attached.all(id::FILE_DATA).len(),
                    attached.all(id::FILE_UID).len(),
                ],
                descriptions: attached.all(id::FILE_DESCRIPTION).len(),
                bytes: attached.bytes(file).to_vec(),
            });
        }
    }
    out
}

/// How many `Attachments` elements the segment has, and how many of them
/// hold no `AttachedFile`.
pub fn attachments_elements(file: &[u8]) -> (usize, usize) {
    let (_, segment) = header_and_segment_then(file, "attachments elements", |_| true);
    let all = segment.all(id::ATTACHMENTS);
    let empty = all
        .iter()
        .filter(|a| a.all(id::ATTACHED_FILE).is_empty())
        .count();
    (all.len(), empty)
}
