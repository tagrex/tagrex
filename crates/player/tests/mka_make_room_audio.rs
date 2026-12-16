//! #1028 as a player sees the file: after a tag or cover write that had no
//! room, the decoded audio is the same as before (criterion 2), a reader that
//! stops at the first cluster and follows the `SeekHead` finds the tags
//! (criterion 4), and seeking through the `Cues` lands on the same audio
//! (criterion 3: "Seeking works").
//!
//! The decoded audio comes through the player's own decoder
//! (`audio_digest`, #821). The reader is the Matroska reader the player uses
//! (#1026): it reads the elements up to the first cluster, then the ones the
//! `SeekHead` names, and seeks by the `CueClusterPosition`s of the `Cues`.
//! The files are built by the fixture writers of the core MKA tests.

#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
#[path = "../../core/tests/mka_room_fixture/mod.rs"]
mod mka_room_fixture;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mka_fixture::*;
use mka_room_fixture::*;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::Value;
use symphonia_format_mkv::MkvReader;
use tagrex_core::model::{AudioFormat, CoverArt, CoverKind, TagEngine, TagField, TrackFile};
use tagrex_player::digest::audio_digest;

/// A temp file that is removed when the test ends, failed or not.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str, bytes: &[u8]) -> Self {
        Self(write_temp("mka-make-room-audio", name, bytes))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

fn digest(path: &Path, label: &str) -> [u8; 32] {
    audio_digest(path, None, &AtomicBool::new(false))
        .unwrap_or_else(|error| panic!("{label}: the audio does not decode: {error:?}"))
}

fn reader(path: &Path, label: &str) -> MkvReader {
    let stream = MediaSourceStream::new(Box::new(File::open(path).unwrap()), Default::default());
    MkvReader::try_new(stream, &FormatOptions::default())
        .unwrap_or_else(|error| panic!("{label}: the Matroska reader does not open it: {error}"))
}

/// Every `SimpleTag` with a string that the reader found, by name.
fn reader_tags(path: &Path, label: &str) -> Vec<(String, String)> {
    let mut reader = reader(path, label);
    let mut metadata = reader.metadata();
    let mut out = Vec::new();
    loop {
        if let Some(revision) = metadata.current() {
            for tag in revision.tags() {
                if let Value::String(value) = &tag.value {
                    out.push((tag.key.clone(), value.clone()));
                }
            }
        }
        if metadata.pop().is_none() {
            break;
        }
    }
    out
}

/// The audio of the block of the cluster at `time` (ms), read after a seek
/// to it. The clusters are sought from the last to the first, so the reader
/// must go back each time, which it does through the `Cues` only. The reader
/// finds the `Cues` through the `SeekHead`, so a file without one cannot be
/// checked this way.
fn sought_blocks(path: &Path, label: &str) -> Vec<Vec<u8>> {
    let mut reader = reader(path, label);
    let track = reader.tracks()[0].id;
    let mut out = Vec::new();
    for n in (0..CLUSTERS).rev() {
        reader
            .seek(
                SeekMode::Accurate,
                SeekTo::TimeStamp {
                    ts: n as u64 * 1000,
                    track_id: track,
                },
            )
            .unwrap_or_else(|error| panic!("{label}: the seek to cluster {n} failed: {error}"));
        let packet = reader
            .next_packet()
            .unwrap_or_else(|error| panic!("{label}: no packet after the seek to {n}: {error}"));
        out.push(packet.buf().to_vec());
    }
    out.reverse();
    out
}

fn grow_and_write(path: &Path, label: &str) {
    let mut tags = TagEngine::read(path).unwrap().tags;
    tags.insert(TagField::Comment, "grown ".repeat(4000));
    tags.insert(TagField::Album, "A New Album".to_string());
    TagEngine::write(&TrackFile {
        path: path.to_path_buf(),
        format: AudioFormat::Matroska,
        tags,
    })
    .unwrap_or_else(|error| panic!("{label}: the tag write failed: {error}"));
}

fn big_set() -> Vec<CoverArt> {
    vec![CoverArt {
        mime: "image/jpeg".to_string(),
        data: jpeg_of_len(60, 30_000),
        kind: CoverKind::Front,
        description: String::new(),
    }]
}

/// The files with room first: on them the write needs no room, so they show
/// that the fixture plays, seeks and is read. Without the files of unknown
/// segment size: the player refuses a segment whose unknown size is written
/// in 8 bytes before any write (found while writing these tests; RFC 8794
/// makes it an unknown size of any length).
fn shapes() -> Vec<(&'static str, Shape)> {
    let mut all = room_shapes();
    all.extend(no_room_shapes());
    all.retain(|(_, shape)| !shape.unknown_size);
    all
}

/// The audio of each cluster of [`positions_file`], as its block holds it.
fn cluster_audio(n: usize) -> Vec<u8> {
    audio_bytes(10 + n as u8, 400)
}

/// Criteria 2, 3 and 4 after a tag write: the decoded audio is the same,
/// the reader finds the new tags, and a seek to each cluster gives its own
/// audio.
#[test]
fn after_a_tag_write_without_room_the_audio_plays_the_same_and_seeks() {
    for (label, shape) in shapes() {
        let file = Temp::new("tags.mka", &positions_file(shape));
        let before = digest(file.path(), label);
        let wanted: Vec<Vec<u8>> = (0..CLUSTERS).map(cluster_audio).collect();
        if shape.seek_head {
            assert_eq!(
                sought_blocks(file.path(), label),
                wanted,
                "{label}: the fixture"
            );
        }

        grow_and_write(file.path(), label);
        assert_eq!(
            digest(file.path(), label),
            before,
            "{label}: the decoded audio changed"
        );
        let tags = reader_tags(file.path(), label);
        assert!(
            tags.contains(&("ALBUM".to_string(), "A New Album".to_string())),
            "{label}: the reader does not find the new tags: {tags:?}"
        );
        assert!(
            tags.iter()
                .any(|(name, value)| name == "COMMENT" && value.len() == 24_000),
            "{label}: the reader does not find the comment"
        );
        if shape.seek_head {
            assert_eq!(
                sought_blocks(file.path(), label),
                wanted,
                "{label}: a seek lands on other audio"
            );
        }
    }
}

/// Criteria 2 and 3 after a cover write: the decoded audio is the same, and
/// a seek to each cluster gives its own audio. The reader still finds the
/// tags.
#[test]
fn after_a_cover_write_without_room_the_audio_plays_the_same_and_seeks() {
    for (label, shape) in shapes() {
        let file = Temp::new("covers.mka", &positions_file(shape));
        let before = digest(file.path(), label);
        let wanted: Vec<Vec<u8>> = (0..CLUSTERS).map(cluster_audio).collect();

        TagEngine::write_covers(file.path(), &big_set())
            .unwrap_or_else(|error| panic!("{label}: the cover write failed: {error}"));
        assert_eq!(
            digest(file.path(), label),
            before,
            "{label}: the decoded audio changed"
        );
        let tags = reader_tags(file.path(), label);
        assert!(
            tags.contains(&("ARTIST".to_string(), "Artist A".to_string())),
            "{label}: the reader no longer finds the tags: {tags:?}"
        );
        if shape.seek_head {
            assert_eq!(
                sought_blocks(file.path(), label),
                wanted,
                "{label}: a seek lands on other audio"
            );
        }
    }
}
