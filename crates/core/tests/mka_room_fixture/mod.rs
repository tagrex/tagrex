//! A file with every kind of segment position, in the shapes of the no-room
//! cases of #1028 and of files with room, for the tests of #1028. Built on
//! `mka_fixture`, from RFC 9559 (Matroska) and RFC 8794 (EBML).
//!
//! Shared by the #1028 tests of `tagrex-core`, `tagrex-commands` and
//! `tagrex-player`. Each test binary uses a different part of it.
#![allow(dead_code)]

use super::mka_fixture::*;

/// Element IDs that the shared fixture does not name, as RFC 9559 gives them.
pub mod more_id {
    /// `Position` of a `Cluster`: its segment position.
    pub const CLUSTER_POSITION: u32 = 0xA7;
    /// `PrevSize` of a `Cluster`: the size of the cluster before it.
    pub const CLUSTER_PREV_SIZE: u32 = 0xAB;
    pub const CUE_RELATIVE_POSITION: u32 = 0xF0;
    /// `CueCodecState`: a segment position.
    pub const CUE_CODEC_STATE: u32 = 0xEA;
    pub const CUE_REFERENCE: u32 = 0xDB;
    pub const CUE_REF_TIME: u32 = 0x96;
    /// `CueRefCluster`: the segment position of a cluster.
    pub const CUE_REF_CLUSTER: u32 = 0x97;
}

/// The shape of a file of [`positions_file`].
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// A `SeekHead` first in the segment, naming `Info`, `Tracks`, `Cues`
    /// and `Chapters`.
    pub seek_head: bool,
    /// The `SeekHead` names `Tags` and `Attachments` too.
    pub entries: bool,
    /// The size of a `Void` right after the `SeekHead` (0: none).
    pub seek_room: usize,
    /// The size of a `Void` right before the first cluster (0: none).
    pub room: usize,
    /// Every segment position in 8 bytes; else in the fewest bytes, as the
    /// common muxers write them.
    pub wide: bool,
    pub unknown_size: bool,
    /// The length of the segment size field.
    pub size_len: usize,
}

/// No `SeekHead`, the tags and attachments right before the first cluster:
/// the tags or covers must move past the clusters and nothing can point at
/// them there (#1028, case 1).
pub const NO_SEEK_HEAD: Shape = Shape {
    seek_head: false,
    entries: false,
    seek_room: 0,
    room: 0,
    wide: true,
    unknown_size: false,
    size_len: 8,
};

/// A `SeekHead` without entries for `Tags` and `Attachments` and no `Void`
/// after it: there is no room for a new entry (#1028, case 2).
pub const FULL_SEEK_HEAD: Shape = Shape {
    seek_head: true,
    ..NO_SEEK_HEAD
};

/// A `SeekHead` with entries for everything and room after it, but a
/// segment size in two bytes, which states 16382 bytes at most (RFC 8794):
/// the segment outgrows its size field (#1028, case 3).
pub const SHORT_SIZE_FIELD: Shape = Shape {
    seek_head: true,
    entries: true,
    seek_room: 96,
    size_len: 2,
    ..NO_SEEK_HEAD
};

/// The three no-room cases, each also with every position in the fewest
/// bytes, and the first two also with an unknown segment size.
pub fn no_room_shapes() -> Vec<(&'static str, Shape)> {
    vec![
        ("no seek head", NO_SEEK_HEAD),
        (
            "no seek head, unknown size",
            Shape {
                unknown_size: true,
                ..NO_SEEK_HEAD
            },
        ),
        (
            "no seek head, a small void before the clusters",
            Shape {
                room: 64,
                ..NO_SEEK_HEAD
            },
        ),
        ("full seek head", FULL_SEEK_HEAD),
        (
            "full seek head, short positions",
            Shape {
                wide: false,
                ..FULL_SEEK_HEAD
            },
        ),
        (
            "full seek head, unknown size",
            Shape {
                unknown_size: true,
                ..FULL_SEEK_HEAD
            },
        ),
        ("short size field", SHORT_SIZE_FIELD),
        (
            "short size field, short positions",
            Shape {
                wide: false,
                ..SHORT_SIZE_FIELD
            },
        ),
    ]
}

/// Files with room for the growth of [`grow`] and [`big_set`]: a big `Void`
/// before the clusters, or a `SeekHead` with entries for everything and room
/// after it (the tags and covers can go to the end).
pub fn room_shapes() -> Vec<(&'static str, Shape)> {
    vec![
        (
            "a big void before the clusters",
            Shape {
                room: 65_536,
                ..NO_SEEK_HEAD
            },
        ),
        (
            "a big void before the clusters, full seek head",
            Shape {
                room: 65_536,
                ..FULL_SEEK_HEAD
            },
        ),
        (
            "a seek head with every entry and room",
            Shape {
                size_len: 8,
                ..SHORT_SIZE_FIELD
            },
        ),
        (
            "a seek head with every entry and room, unknown size",
            Shape {
                size_len: 8,
                unknown_size: true,
                ..SHORT_SIZE_FIELD
            },
        ),
        (
            "a seek head with every entry and room, short positions",
            Shape {
                size_len: 8,
                wide: false,
                ..SHORT_SIZE_FIELD
            },
        ),
    ]
}

/// The parts of a [`positions_file`], in order.
#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    SeekHead,
    Void(usize),
    Info,
    Tracks,
    Attachments,
    Tags,
    Cluster(usize),
    Cues,
    Chapters,
}

pub const CLUSTERS: usize = 4;

/// The segment children `make` builds from where the children of its
/// previous round start, once they no longer move. The first round gets no
/// positions.
pub fn settle(make: impl Fn(&[usize]) -> Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut starts: Vec<usize> = Vec::new();
    for _ in 0..16 {
        let children = make(&starts);
        let mut at = 0;
        let now: Vec<usize> = children
            .iter()
            .map(|child| {
                let start = at;
                at += child.len();
                start
            })
            .collect();
        if now == starts {
            return children;
        }
        starts = now;
    }
    panic!("the fixture does not settle");
}

/// A cluster of [`positions_file`]: a `CRC-32`, its `Position` in 8 bytes,
/// the size of the cluster before it, its timestamp and one block of audio
/// that differs from cluster to cluster.
pub fn positioned_cluster(n: usize, position: u64, prev_size: Option<u64>) -> Vec<u8> {
    let mut block = vec![0x81, 0x00, 0x00, 0x80];
    block.extend(audio_bytes(10 + n as u8, 400));
    let mut children = vec![uint_wide(more_id::CLUSTER_POSITION, position, 8)];
    if let Some(size) = prev_size {
        children.push(uint_wide(more_id::CLUSTER_PREV_SIZE, size, 8));
    }
    children.push(uint(id::TIMESTAMP, n as u64 * 1000));
    children.push(el(id::SIMPLE_BLOCK, &block));
    master_with_crc(id::CLUSTER, &children)
}

/// Where the block of a cluster starts, counted from the start of the
/// cluster's data (`CueRelativePosition`, RFC 9559).
pub fn block_offset(cluster: &[u8]) -> u64 {
    let top = parse_ebml(cluster).unwrap();
    let block = top[0]
        .first(id::SIMPLE_BLOCK)
        .expect("a cluster with a block");
    (block.start - top[0].data) as u64
}

/// The tags of [`positions_file`], in the common encoder layout.
pub fn positions_tags() -> Vec<u8> {
    master_with_crc(
        id::TAGS,
        &[tag(
            targets_empty(),
            &[simple("ARTIST", "Artist A"), simple("ALBUM", "Album X")],
        )],
    )
}

/// The attachments of [`positions_file`]: a cover and a text file.
pub fn positions_attachments() -> Vec<u8> {
    master_with_crc(
        id::ATTACHMENTS,
        &[
            attached_file("cover.jpg", "image/jpeg", COVER_UID, &jpeg_of_len(3, 1500)),
            attached_file("notes.txt", "text/plain", NOTES_UID, b"liner notes"),
        ],
    )
}

/// A file with every kind of segment position RFC 9559 has: `SeekHead`
/// entries (`shape` says which), clusters with their `Position` and
/// `PrevSize`, and `Cues` whose points have a `CueClusterPosition`, a
/// `CueRelativePosition`, a `CueCodecState` (the position of the first
/// cluster) and, from the second point on, a `CueReference` to the cluster
/// before with its `CueRefCluster`. `Info`, `Tracks`, the attachments and the
/// tags come before the clusters, `Cues` and `Chapters` after them.
pub fn positions_file(shape: Shape) -> Vec<u8> {
    let mut parts = Vec::new();
    if shape.seek_head {
        parts.push(Part::SeekHead);
    }
    if shape.seek_room > 0 {
        parts.push(Part::Void(shape.seek_room));
    }
    parts.extend([Part::Info, Part::Tracks, Part::Attachments, Part::Tags]);
    if shape.room > 0 {
        parts.push(Part::Void(shape.room));
    }
    parts.extend((0..CLUSTERS).map(Part::Cluster));
    parts.extend([Part::Cues, Part::Chapters]);

    let position = |element: u32, value: u64| {
        if shape.wide {
            uint_wide(element, value, 8)
        } else {
            uint(element, value)
        }
    };
    let children = settle(|starts: &[usize]| {
        let start_of = |part: Part| -> u64 {
            parts
                .iter()
                .position(|p| *p == part)
                .and_then(|index| starts.get(index))
                .map_or(0, |at| *at as u64)
        };
        let size_of = |part: Part| -> Option<u64> {
            let index = parts.iter().position(|p| *p == part)?;
            Some((starts.get(index + 1)? - starts.get(index)?) as u64)
        };
        parts
            .iter()
            .map(|part| match *part {
                Part::SeekHead => {
                    let mut named = vec![id::INFO, id::TRACKS, id::CUES, id::CHAPTERS];
                    if shape.entries {
                        named.extend([id::TAGS, id::ATTACHMENTS]);
                    }
                    let seeks: Vec<Vec<u8>> = named
                        .iter()
                        .map(|element| {
                            let part = match *element {
                                id::INFO => Part::Info,
                                id::TRACKS => Part::Tracks,
                                id::CUES => Part::Cues,
                                id::CHAPTERS => Part::Chapters,
                                id::TAGS => Part::Tags,
                                _ => Part::Attachments,
                            };
                            master(
                                id::SEEK,
                                &[
                                    el(id::SEEK_ID, &id_bytes(*element)),
                                    position(id::SEEK_POSITION, start_of(part)),
                                ],
                            )
                        })
                        .collect();
                    master(id::SEEK_HEAD, &seeks)
                }
                Part::Void(size) => void_of_total_len(size),
                Part::Info => info_with_crc(Some("Song Title")),
                Part::Tracks => tracks_with_crc(),
                Part::Attachments => positions_attachments(),
                Part::Tags => positions_tags(),
                Part::Cluster(n) => {
                    let prev = if n == 0 {
                        None
                    } else {
                        Some(size_of(Part::Cluster(n - 1)).unwrap_or(0))
                    };
                    positioned_cluster(n, start_of(Part::Cluster(n)), prev)
                }
                Part::Cues => {
                    let points: Vec<Vec<u8>> = (0..CLUSTERS)
                        .map(|n| {
                            let cluster = positioned_cluster(n, 0, (n > 0).then_some(0));
                            let mut track_positions = vec![
                                uint(id::CUE_TRACK, 1),
                                position(id::CUE_CLUSTER_POSITION, start_of(Part::Cluster(n))),
                                uint(more_id::CUE_RELATIVE_POSITION, block_offset(&cluster)),
                                position(more_id::CUE_CODEC_STATE, start_of(Part::Cluster(0))),
                            ];
                            if n > 0 {
                                track_positions.push(master(
                                    more_id::CUE_REFERENCE,
                                    &[
                                        uint(more_id::CUE_REF_TIME, (n as u64 - 1) * 1000),
                                        position(
                                            more_id::CUE_REF_CLUSTER,
                                            start_of(Part::Cluster(n - 1)),
                                        ),
                                    ],
                                ));
                            }
                            master(
                                id::CUE_POINT,
                                &[
                                    uint(id::CUE_TIME, n as u64 * 1000),
                                    master(id::CUE_TRACK_POSITIONS, &track_positions),
                                ],
                            )
                        })
                        .collect();
                    master_with_crc(id::CUES, &points)
                }
                Part::Chapters => chapters(EDITION_UID_1, CHAPTER_UID_1, "Intro"),
            })
            .collect()
    });
    let file = if shape.unknown_size {
        mka_unknown_segment_size(&children)
    } else {
        mka_with_segment_size_len(&children, shape.size_len)
    };
    // The fixture itself: strict, every position where it should be.
    let (_, segment) = header_and_segment(&file, "fixture");
    assert_seeks(&file, &segment, "fixture");
    assert_crcs(&file, &segment, "fixture");
    let targets = cue_targets(&file, &segment);
    assert_eq!(targets.len(), CLUSTERS, "fixture");
    for (n, (_, cluster)) in targets.iter().enumerate() {
        assert_eq!(*cluster, Some(n), "fixture: cue {n}");
    }
    file
}

/// `bytes` (a file of `mka_fixture`) without its `SeekHead` and `Void`s: the
/// tags and attachments right before the clusters, behind a new `SeekHead`
/// that names `targets` (none when empty) and has no room after it.
pub fn tight(bytes: &[u8], targets: &[u32], unknown_size: bool) -> Vec<u8> {
    let (_, segment) = header_and_segment(bytes, "tight");
    let children: Vec<Vec<u8>> = segment
        .children
        .iter()
        .filter(|child| !matches!(child.id, id::VOID | id::SEEK_HEAD))
        .map(|child| child.bytes(bytes).to_vec())
        .collect();
    let children = segment_children(&children, targets, &CUE_TIMES);
    if unknown_size {
        mka_unknown_segment_size(&children)
    } else {
        mka(&children)
    }
}
